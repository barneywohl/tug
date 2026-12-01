"""HB private stdio protocol v1. No installer, listener, conversion or remote code.

Cancellation is owned by the native supervisor: kill + reap this process, including
during MLX's synchronous load/prefill. Completion persistence belongs to the host.
"""
import hashlib
import importlib.metadata
import json
import os
from pathlib import Path
import platform
import re
import sys
import time

from stops import StopBuffer, derive_stop_sequences, derive_stop_token_ids

FRAME = 65536
MAX_SNAPSHOT = 4_000_000_000
MAX_FILES = 128
CONTEXT = 4096
PINS = {"mlx-lm": "0.32.0", "mlx": "0.32.2", "mlx-metal": "0.32.2"}
SAMPLING = {"temp": 0.7, "top_k": 40, "top_p": 0.9}


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def read_frame(stream):
    raw = stream.readline(FRAME + 1)
    if not raw:
        return None
    require(len(raw) <= FRAME and raw.endswith(b"\n"), "frame_limit")
    value = json.loads(raw)
    require(isinstance(value, dict), "invalid_frame")
    return value


def send(kind, **fields):
    raw = json.dumps({"v": 1, "type": kind, **fields}, separators=(",", ":")).encode() + b"\n"
    require(len(raw) <= FRAME, "frame_limit")
    sys.stdout.buffer.write(raw)
    sys.stdout.buffer.flush()


def digest(path):
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def json_file(path):
    require(path.stat().st_size <= 8 * 1024 * 1024, "metadata_limit")
    value = json.loads(path.read_bytes())
    require(isinstance(value, dict), "invalid_metadata")
    return value


def check_host(system, machine, version, abi):
    require(system == "Darwin" and machine == "arm64", "unsupported_platform")
    require(tuple(map(int, version.split(".")[:2])) >= (14, 0), "unsupported_os")
    require(abi == (3, 11), "unsupported_abi")


def disable_network():
    def audit(event, _args):
        if event in ("socket.connect", "socket.bind", "socket.getaddrinfo", "subprocess.Popen", "os.system"):
            raise PermissionError("network_and_children_disabled")
    sys.addaudithook(audit)


def verify_snapshot(root, manifest_path, expected_digest, revision, task, artifact_id, progress=lambda *_: None):
    root = Path(root)
    manifest_path = Path(manifest_path)
    require(root.is_absolute() and root.is_dir() and not root.is_symlink(), "snapshot_missing")
    require("partials" not in root.parts, "snapshot_incomplete")
    require(task == "text-generation", "unsupported_task")
    require(re.fullmatch(r"[0-9a-f]{40}", revision or ""), "revision_required")
    require(manifest_path.is_file() and not manifest_path.is_symlink(), "manifest_missing")
    require(manifest_path.stat().st_size <= 1024 * 1024, "manifest_limit")
    require(digest(manifest_path) == expected_digest, "manifest_digest_mismatch")
    manifest = json_file(manifest_path)
    require(manifest.get("schemaVersion") == "hugging-bay.model-manifest.v1", "manifest_schema")
    require(manifest.get("runtimeId") == "mlx-lm", "runtime_mismatch")
    require(manifest.get("revision") == revision, "revision_mismatch")
    require(isinstance(artifact_id, str) and 0 < len(artifact_id) <= 256 and manifest.get("artifactId") == artifact_id, "artifact_mismatch")
    rows = manifest.get("files")
    require(isinstance(rows, list) and 0 < len(rows) <= MAX_FILES, "file_limit")
    names = set()
    total = 0
    for row in rows:
        name = row.get("relativePath", "")
        require(isinstance(name, str) and re.fullmatch(r"[A-Za-z0-9_.-]{1,160}", name)
                and name not in (".", "..") and name not in names, "unsafe_path")
        require(name.endswith((".json", ".safetensors", ".txt", ".md", ".model")) or name == "LICENSE", "unsupported_dependency")
        names.add(name)
        size = row.get("sizeBytes")
        require(type(size) is int and size > 0, "invalid_size")
        total += size
        require(total <= MAX_SNAPSHOT, "snapshot_limit")
        require(re.fullmatch(r"[0-9a-f]{64}", row.get("sha256", "")), "invalid_hash")
    require({"config.json", "tokenizer.json", "tokenizer_config.json", "README.md"} <= names, "missing_dependency")
    # A private, leased materialization must contain exactly the committed closure.
    actual = set()
    for entry in root.iterdir():
        actual.add(entry.name)
        require(len(actual) <= MAX_FILES, "file_limit")
    require(actual == names, "unlisted_dependency")
    done = 0
    for row in rows:
        path = root / row["relativePath"]
        require(path.is_file() and not path.is_symlink(), "missing_dependency")
        require(path.stat().st_size == row["sizeBytes"] and digest(path) == row["sha256"], "file_digest_mismatch")
        done += row["sizeBytes"]
        progress(done, total)
    config = json_file(root / "config.json")
    tokenizer = json_file(root / "tokenizer_config.json")
    card = root / "README.md"
    require(card.stat().st_size <= 1024 * 1024, "metadata_limit")
    require(re.search(r"(?m)^license: (apache-2\.0|mit|llama3\.2|gemma)\s*$", card.read_text()), "license_metadata_required")
    for value in (config, tokenizer):
        # Phi's official conversion retains Transformers routing metadata. The
        # pinned MLX phi3 implementation ignores it; never download/import it.
        phi_map = value is config and config.get("model_type") == "phi3" and value.get("auto_map") == {
            "AutoConfig": "configuration_phi3.Phi3Config", "AutoModelForCausalLM": "modeling_phi3.Phi3ForCausalLM",
            "AutoTokenizer": "Xenova/gpt-4o"}
        require((not value.get("auto_map") or phi_map) and not value.get("trust_remote_code")
                and not value.get("model_file") and not value.get("chat_template_type"), "remote_code_refused")
    architectures = {"qwen2": "Qwen2ForCausalLM", "qwen3": "Qwen3ForCausalLM", "llama": "LlamaForCausalLM",
                     "gemma3_text": "Gemma3ForCausalLM", "gemma3": "Gemma3ForConditionalGeneration", "phi3": "Phi3ForCausalLM"}
    model_type = config.get("model_type")
    architecture = architectures.get(model_type) if isinstance(model_type, str) else None
    require(architecture is not None and config.get("architectures") == [architecture], "unsupported_architecture")
    quant = config.get("quantization", {})
    require(quant.get("bits") == 4 and quant.get("group_size") == 64
            and quant.get("mode", "affine") == "affine"
            and set(quant) <= {"bits", "group_size", "mode"}, "unsupported_quantization")
    # Some official MLX snapshots repeat the same affine quantization under the
    # Transformers alias. Accept identical metadata only; conflicting formats
    # or extra options remain unsupported.
    # MLX-LM's built-in gemma3 adapter strips vision/projector weights. Only
    # text messages are accepted here; this is never a vision capability.
    require((not config.get("vision_config") or model_type == "gemma3") and not config.get("quantize_activations")
            and (config.get("quantization_config") is None or config["quantization_config"] == quant), "unsupported_configuration")
    template = tokenizer.get("chat_template")
    if template is None and "chat_template.json" in names:
        template = json_file(root / "chat_template.json").get("chat_template")
    require(isinstance(template, str) and 0 < len(template) <= 32768, "missing_chat_template")
    require(tokenizer.get("tokenizer_class") in ("Qwen2Tokenizer", "Qwen2TokenizerFast", "TokenizersBackend",
            "PreTrainedTokenizerFast", "LlamaTokenizer", "LlamaTokenizerFast", "GemmaTokenizer", "GemmaTokenizerFast",
            "GPT2Tokenizer", "GPT2TokenizerFast"), "unsupported_tokenizer")
    weights = {n for n in names if n.endswith(".safetensors")}
    if "model.safetensors.index.json" in names:
        index = json_file(root / "model.safetensors.index.json").get("weight_map")
        require(isinstance(index, dict) and index and all(isinstance(v, str) for v in index.values()), "invalid_index")
        if weights == {"model.safetensors"}:
            # Some conversions repack BF16 shards into one quantized file but
            # retain the old index (Gemma 3 4B). MLX-LM reads model*.safetensors
            # directly and strictly checks tensors; it never follows that index.
            # Real sharded closures still require every indexed shard below.
            require(all(re.fullmatch(r"model[A-Za-z0-9_.-]*\.safetensors", name) for name in index.values()), "invalid_index")
        else:
            require(set(index.values()) == weights, "missing_shard")
    else:
        require(weights == {"model.safetensors"}, "missing_shard_index")
    require(weights and all(n.startswith("model") for n in weights), "missing_weights")
    return root


def chat_prompt(tokenizer, messages):
    # Qwen3 defaults to thinking even when /no_think appears in a system
    # message. Bind the actual template option, including on follow-up turns.
    return tokenizer.apply_chat_template(messages, add_generation_prompt=True, tokenize=True, enable_thinking=False)


def fit_chat_prompt(tokenizer, messages, reserve):
    rows = list(messages)
    prompt = chat_prompt(tokenizer, rows)
    while len(prompt) + reserve > CONTEXT and len(rows) > 1:
        rows = rows[1:]
        prompt = chat_prompt(tokenizer, rows)
    require(len(prompt) + reserve <= CONTEXT, "context_limit")
    return prompt, len(rows) == len(messages)


def run():
    # Defence in depth: the backend cannot silently contact Hub or bind a socket.
    os.environ.update(HF_HUB_OFFLINE="1", TRANSFORMERS_OFFLINE="1", HF_HUB_DISABLE_TELEMETRY="1")
    disable_network()
    check_host(platform.system(), platform.machine(), platform.mac_ver()[0], sys.version_info[:2])
    require(all(importlib.metadata.version(k) == v for k, v in PINS.items()), "runtime_version_mismatch")
    req = read_frame(sys.stdin.buffer)
    require(req and req.get("v") == 1 and req.get("type") == "load", "expected_load")
    send("loadPhase", phase="verifying")
    path = verify_snapshot(req["path"], req["manifest"], req["manifestSha256"], req["revision"], req["task"], req["artifactId"],
                           lambda done, total: send("loadProgress", bytes=done, total=total))
    send("loadPhase", phase="loading")
    # Import only the pinned installed implementation, never anything in the snapshot.
    import mlx.core as mx
    from mlx_lm import load, stream_generate
    from mlx_lm.sample_utils import make_sampler
    require(mx.metal.is_available(), "metal_unavailable")
    mx.set_memory_limit(5 * 1024 ** 3)
    mx.set_cache_limit(128 * 1024 ** 2)
    model, tokenizer = load(str(path), lazy=False, trust_remote_code=False,
                            tokenizer_config={"trust_remote_code": False, "local_files_only": True})
    stop_sequences = derive_stop_sequences(tokenizer)
    stop_token_ids = derive_stop_token_ids(tokenizer, stop_sequences)
    send("ready", device="gpu", runtime="mlx-lm", version=PINS["mlx-lm"],
         python=platform.python_version(), packages={p: importlib.metadata.version(p) for p in (*PINS, "transformers")},
         templateSha256=hashlib.sha256(tokenizer.chat_template.encode()).hexdigest(),
         sampling={"temperature":SAMPLING["temp"],"topK":SAMPLING["top_k"],"topP":SAMPLING["top_p"]}, enableThinking=False,
         loadPeakMetalBytes=mx.get_peak_memory())
    while (req := read_frame(sys.stdin.buffer)) is not None:
        require(req.get("v") == 1 and req.get("type") == "generate", "expected_generate")
        messages = req.get("messages")
        require(isinstance(messages, list) and 0 < len(messages) <= 128, "messages_limit")
        require(all(isinstance(m, dict) and set(m) == {"role", "content"} and m["role"] in ("system", "user", "assistant")
                    and isinstance(m["content"], str) for m in messages), "invalid_messages")
        maximum = req.get("maxTokens")
        require(type(maximum) is int and 1 <= maximum <= CONTEXT, "tokens_limit")
        prompt, history_complete = fit_chat_prompt(tokenizer, messages, min(maximum, 256, CONTEXT // 4))
        maximum = min(maximum, CONTEXT - len(prompt))
        require(maximum > 0, "context_limit")
        mx.reset_peak_memory()
        started = time.perf_counter()
        first = None
        tokens, output_bytes = 0, 0
        # Match the desktop GGUF profile. A greedy MLX / sampled GGUF timing
        # would conflate the runtime with a different generation policy.
        buffer = StopBuffer(stop_sequences)
        ended = False
        for result in stream_generate(model, tokenizer, prompt, max_tokens=maximum,
                                      sampler=make_sampler(**SAMPLING)):
            token = getattr(result, "token", None)
            if token in stop_token_ids:
                ended = True
                break
            tokens = result.generation_tokens
            text = buffer.push(result.text or "")
            output_bytes += len(text.encode())
            require(output_bytes <= 1024 * 1024 and tokens <= maximum, "output_limit")
            if text:
                if first is None:
                    first = time.perf_counter() - started
                send("token", text=text)
            if buffer.stopped:
                ended = True
                break
        require(first is not None, "empty_reply")
        send("done", tokens=tokens, historyComplete=history_complete, finishReason="length" if not ended and tokens >= maximum else "stop", contextFillPct=min(100, (len(prompt) + tokens) * 100 // CONTEXT),
             firstTokenSeconds=first, generationSeconds=time.perf_counter() - started,
             tokensPerSecond=result.generation_tps, peakMetalBytes=mx.get_peak_memory())


if __name__ == "__main__":
    try:
        run()
    except Exception as exc:
        # Never leak paths, credentials or prompts from library exception messages.
        reason = str(exc) if type(exc) is ValueError and re.fullmatch(r"[a-z_]{1,80}", str(exc)) else "sidecar_failed"
        send("error", reason=reason)
        sys.exit(1)
