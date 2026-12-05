#!/usr/bin/env python3
"""Pin the README Linux install command to the latest stable Tug release."""

import argparse
import json
from pathlib import Path
import re
from urllib.request import Request, urlopen


LATEST = "https://api.github.com/repos/barneywohl/tug/releases/latest"
DOWNLOADS = "https://github.com/barneywohl/tug/releases/download"
README = Path(__file__).resolve().parents[1] / "README.md"
START = "<!-- linux-appimage-install:start -->"
END = "<!-- linux-appimage-install:end -->"


def fetch(url):
    request = Request(url, headers={"User-Agent": "Tug-README-install-sync"})
    with urlopen(request, timeout=30) as response:
        return response.read().decode("utf-8")


def latest_install_block():
    release = json.loads(fetch(LATEST))
    tag = release["tag_name"]
    if release["draft"] or release["prerelease"] or not re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+", tag):
        raise SystemExit("GitHub Latest must be a stable Tug release.")

    assets = [asset["name"] for asset in release["assets"]]
    appimage_pattern = rf"[A-Za-z0-9._-]+_{re.escape(tag[1:])}_amd64\.AppImage"
    appimages = [name for name in assets if re.fullmatch(appimage_pattern, name)]
    if len(appimages) != 1 or assets.count("SHA256SUMS") != 1:
        raise SystemExit("Latest must contain one Linux x64 AppImage and one SHA256SUMS.")

    asset = appimages[0]
    sums = fetch(f"{DOWNLOADS}/{tag}/SHA256SUMS")
    entry = rf"([0-9a-fA-F]{{64}}) [ *]{re.escape(asset)}"
    hashes = re.findall(rf"^{entry}$", sums, flags=re.MULTILINE)
    if len(hashes) != 1:
        raise SystemExit("SHA256SUMS must contain exactly one checksum for the AppImage.")

    return f"""\n```sh
(
  set -e
  bin_dir="$HOME/.local/bin"
  mkdir -p "$bin_dir"
  stage=$(mktemp "$bin_dir/.tug-install.XXXXXX")
  trap 'rm -f -- "$stage"' EXIT
  curl --proto '=https' --proto-redir '=https' -fsSL -o "$stage" \\
    '{DOWNLOADS}/{tag}/{asset}'
  printf '%s  %s\\n' '{hashes[0].lower()}' "$stage" | sha256sum -c -
  chmod 755 "$stage"
  mv -f -- "$stage" "$bin_dir/tug"
)
```\n"""


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="Check the pin without editing")
    args = parser.parse_args()

    readme = README.read_text(encoding="utf-8")
    before, start, rest = readme.partition(START)
    _, end, after = rest.partition(END)
    if not start or not end or readme.count(START) != 1 or readme.count(END) != 1:
        raise SystemExit("Expected exactly one ordered pair of README install markers.")

    updated = before + START + latest_install_block() + END + after
    if updated == readme:
        print("README Linux install pin matches GitHub Latest.")
    elif args.check:
        raise SystemExit("README Linux install pin needs updating.")
    else:
        README.write_text(updated, encoding="utf-8")
        print("Updated the README Linux install pin.")


if __name__ == "__main__":
    main()
