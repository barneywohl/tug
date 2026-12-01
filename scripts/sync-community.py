#!/usr/bin/env python3
"""Port a shipped desktop delta to an isolated Tug Community checkout."""

import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile

PUBLIC_URL = "https://github.com/barneywohl/tug.git"
MANIFEST = "apps/desktop/package.json"
SCOPES = ("apps/desktop/", "packages/mlx-runtime/", "vendor/")


def git(cwd, *args):
    return subprocess.check_output(["git", "-C", str(cwd), *args])


def tree(repo, revision):
    paths = {}
    for entry in git(repo, "ls-tree", "-rz", revision).split(b"\0"):
        if entry:
            metadata, path = entry.split(b"\t", 1)
            mode, kind, oid = metadata.decode().split()
            paths[os.fsdecode(path)] = (mode, kind, oid)
    return paths


def version(repo, revision):
    return json.loads(git(repo, "show", f"{revision}:{MANIFEST}"))["version"]


def public_tip(repo):
    return git(repo, "ls-remote", "--exit-code", PUBLIC_URL, "refs/heads/main").split()[0].decode()


def prepare(repo, upstream, previous, shipped, allowlist):
    if git(repo, "status", "--porcelain") or git(repo, "rev-parse", "HEAD").decode().strip() != public_tip(repo):
        raise SystemExit("Use a clean checkout at public main.")
    if not all(re.fullmatch(r"[0-9a-f]{40}", sha) for sha in (previous, shipped)):
        raise SystemExit("Provide full, locally verified shipped commit IDs.")
    old_version = version(upstream, previous)
    new_version = version(upstream, shipped)
    if not all(re.fullmatch(r"\d+\.\d+\.\d+", number) for number in (old_version, new_version)):
        raise SystemExit("Expected stable desktop release versions.")
    if version(repo, "HEAD") != old_version or tuple(map(int, new_version.split("."))) <= tuple(map(int, old_version.split("."))):
        raise SystemExit("The upstream versions must span the public base and a newer shipped release.")

    before = tree(upstream, previous)
    after = tree(upstream, shipped)
    retained = tree(repo, "HEAD")
    changed = {path for path in before.keys() | after.keys() if path.startswith(SCOPES) and before.get(path) != after.get(path)}
    additions = set(allowlist.read_text().splitlines()) if allowlist else set()
    if not additions <= (changed & after.keys()) - retained.keys() - before.keys():
        raise SystemExit("Allowlist entries must be exact, newly added upstream file paths.")

    review = False
    with tempfile.TemporaryDirectory() as temp:
        variants = [Path(temp) / name for name in ("community", "previous", "shipped")]
        for path in sorted(changed):
            if path not in retained and path not in additions:
                print(f"EXCLUDED {path}")
                continue
            target = repo / path
            if target.is_symlink() or not target.resolve().is_relative_to(repo):
                raise SystemExit("Unsupported export path.")
            if path not in after or any(
                entry[path][0] not in {"100644", "100755"}
                for entry in (before, after, retained)
                if path in entry
            ):
                print(f"REVIEW deletion or file mode {path}")
                review = True
                continue
            incoming = git(upstream, "cat-file", "blob", after[path][2])
            if path in retained:
                if path not in before:
                    print(f"REVIEW Community path collision {path}")
                    review = True
                    continue
                current = target.read_bytes()
                base = git(upstream, "cat-file", "blob", before[path][2])
                if current != base:
                    for variant, content in zip(variants, (current, base, incoming)):
                        variant.write_bytes(content)
                    merge = subprocess.run(
                        ["git", "merge-file", "-p", *map(str, variants)], capture_output=True
                    )
                    if merge.returncode:
                        print(f"REVIEW Community merge {path}")
                        review = True
                        continue
                    incoming = merge.stdout
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(incoming)
            if path in additions or before[path][0] != after[path][0]:
                target.chmod(0o755 if after[path][0] == "100755" else 0o644)
            print(f"PORTED {path}")
    if review:
        raise SystemExit("Resolve the listed paths in the export before staging.")


def scan(repo):
    if git(repo, "status", "--porcelain"):
        raise SystemExit("Commit the reviewed export and start with a clean checkout.")
    head = git(repo, "rev-parse", "HEAD").decode().strip()
    with tempfile.TemporaryDirectory() as temp:
        scratch = Path(temp)
        checkout = scratch / "tracked"
        checkout.mkdir()
        git(repo, "checkout-index", "--all", f"--prefix={checkout}/")
        config = scratch / "rules.toml"
        config.write_text("[extend]\nuseDefault = true\n")
        ignore = scratch / ".gitleaksignore"
        ignore.touch()
        scans = (("dir", str(checkout)), ("git", str(repo), f"--log-opts={head}"))
        for mode, target, *options in scans:
            result = subprocess.run(
                ["gitleaks", mode, target, *options, "--config", str(config),
                 "--gitleaks-ignore-path", str(ignore), "--ignore-gitleaks-allow",
                 "--redact=100", "--no-banner", "--exit-code", "42"],
                capture_output=True,
            )
            if result.returncode:
                reason = "findings detected" if result.returncode == 42 else "scanner error"
                raise SystemExit(f"Publication gate failed ({mode}: {reason}).")
            print(f"Gitleaks {mode}: zero findings")
    return head


def publish(repo, reviewed_tree):
    if git(repo, "rev-parse", "HEAD^{tree}").decode().strip() != reviewed_tree:
        raise SystemExit("The committed tree must match the manually reviewed tree.")
    head = scan(repo)
    parentage = git(repo, "rev-list", "--parents", "-n", "1", head).decode().split()
    if parentage != [head, public_tip(repo)]:
        raise SystemExit("Publish exactly one commit on the current public main.")
    # Use the literal destination and avoid inheriting remote-specific push refspecs.
    git(repo, "-c", "push.followTags=false", "push", PUBLIC_URL, f"{head}:refs/heads/main")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--repo", type=Path, default=Path.cwd())
    commands = parser.add_subparsers(dest="command", required=True)
    port = commands.add_parser("prepare")
    port.add_argument("upstream", type=Path)
    port.add_argument("previous")
    port.add_argument("shipped")
    port.add_argument("--allowlist", type=Path)
    commands.add_parser("scan")
    push = commands.add_parser("publish")
    push.add_argument("--reviewed-tree", required=True, help="Tree with zero unresolved manual findings")
    args = parser.parse_args()
    repo = args.repo.resolve()
    if args.command == "prepare":
        prepare(repo, args.upstream.resolve(), args.previous, args.shipped, args.allowlist)
    elif args.command == "scan":
        scan(repo)
    else:
        publish(repo, args.reviewed_tree)


if __name__ == "__main__":
    main()
