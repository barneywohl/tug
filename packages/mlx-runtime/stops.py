"""Stop streaming when a tokenizer/chat-template end marker appears."""

FAMILY_TEMPLATE_MARKERS = {
    "gemma": "<end_of_turn>",
    "llama": "<|eot_id|>",
    "qwen": "<|" + "im_end|>",
    "phi": "<|end|>",
}


class StopBuffer:
    def __init__(self, sequences):
        seen = set()
        merged = []
        for value in list(sequences or []) + list(FAMILY_TEMPLATE_MARKERS.values()) + [
            "<|" + "im_end|>",
            "<|eot_id|>",
            "<|end|>",
            "</s>",
            "<end_of_turn>",
        ]:
            if isinstance(value, str) and value and value not in seen:
                seen.add(value)
                merged.append(value)
        merged.sort()
        self.sequences = merged
        self.pending = ""
        self.stopped = False

    def push(self, text):
        if self.stopped:
            return ""
        if not text:
            return ""
        self.pending += text
        found = [self.pending.find(marker) for marker in self.sequences if marker in self.pending]
        if found:
            at = min(found)
            self.stopped = True
            out = self.pending[:at]
            self.pending = ""
            return out
        held = len(self.pending)
        for at in range(len(self.pending)):
            if any(marker.startswith(self.pending[at:]) for marker in self.sequences):
                held = at
                break
        out = self.pending[:held]
        self.pending = self.pending[held:]
        return out


def derive_stop_sequences(tokenizer):
    sequences = []
    seen = set()

    def add(value):
        if isinstance(value, str) and value and value not in seen:
            seen.add(value)
            sequences.append(value)

    add(getattr(tokenizer, "eos_token", None))
    add(getattr(tokenizer, "eot_token", None))
    for token in getattr(tokenizer, "additional_special_tokens", None) or []:
        add(token)
    for token in getattr(tokenizer, "all_special_tokens", None) or []:
        if token in FAMILY_TEMPLATE_MARKERS.values() or token in ("</s>", "<eos>", "<|endoftext|>"):
            add(token)
    return sequences


def derive_stop_token_ids(tokenizer, sequences):
    ids = set()
    eos = getattr(tokenizer, "eos_token_id", None)
    if isinstance(eos, int) and eos >= 0:
        ids.add(eos)
    eot = getattr(tokenizer, "eot_token_id", None)
    if isinstance(eot, int) and eot >= 0:
        ids.add(eot)
    convert = getattr(tokenizer, "convert_tokens_to_ids", None)
    if callable(convert):
        for token in sequences:
            value = convert(token)
            if isinstance(value, int) and value >= 0:
                ids.add(value)
    return ids
