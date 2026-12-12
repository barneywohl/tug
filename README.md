# Tug Community

[![Tug Community desktop CI](https://github.com/barneywohl/tug/actions/workflows/desktop-community.yml/badge.svg?branch=main)](https://github.com/barneywohl/tug/actions/workflows/desktop-community.yml?query=branch%3Amain)

Find a model that fits your computer, verify its download, and chat with it on your desktop. Tug Community brings local AI to macOS, Windows, and Linux. Use Discover to find a model or import a compatible GGUF from your own files.

[Get Tug from Releases](https://github.com/barneywohl/tug/releases) · [Build from source](#build) · [Contribute](CONTRIBUTING.md) · [Known limits](docs/KNOWN-LIMITS.md)

If Tug helps you, star the repo.

## Offline PDF demo

![Tug Community opens a PDF, answers from it offline, and cites page 1](docs/offline-pdf-desktop.gif)

*Recorded from Tug Community on Linux with Qwen3 1.7B already downloaded. The app answered from a fictional PDF while disconnected.* [Watch the MP4](docs/offline-pdf-desktop.mp4)

**Privacy.** Chats and attachments stay on your computer during local inference. [Privacy details](PRIVACY.md) · [Architecture and hosted services](ARCHITECTURE.md)

## Install

Find the signed Tug product installers and Community source tags in [Releases](https://github.com/barneywohl/tug/releases). Open the DMG on macOS, run the installer on Windows, or install the DEB on Debian and Ubuntu. See each release for the exact source and supported architectures. To run a Community build, follow the source instructions below.

The current signed product release is 0.2.139 for macOS, Windows, and Linux.

For macOS (Apple silicon), download [Tug 0.2.139 DMG](https://github.com/barneywohl/tug/releases/download/v0.2.139/TheHuggingBay-0.2.139-arm64.dmg). Its published SHA-256 is `26463d9dc8aaf1fd7105906ebce7f538110adefdbdf2ad57b1e86f27079dc1cf`.

For Windows x64, download [Tug 0.2.139 installer](https://github.com/barneywohl/tug/releases/download/v0.2.139/The.Hugging.Bay_0.2.139_x64-setup.exe). Its published SHA-256 is `ccdd6f302e38ef5c2a0045bcff613f8847c0e4b424add8816b6411a014c6719e`.

For Linux x64, install the pinned Tug product AppImage. The command verifies its published SHA-256 before installing. Start it afterward with `~/.local/bin/tug`.

<!-- linux-appimage-install:start -->
```sh
(
  set -e
  bin_dir="$HOME/.local/bin"
  mkdir -p "$bin_dir"
  stage=$(mktemp "$bin_dir/.tug-install.XXXXXX")
  trap 'rm -f -- "$stage"' EXIT
  curl --proto '=https' --proto-redir '=https' -fsSL -o "$stage" \
    'https://github.com/barneywohl/tug/releases/download/v0.2.139/The.Hugging.Bay_0.2.139_amd64.AppImage'
  printf '%s  %s\n' '057ac07119886f5471134e6f66e39841e6f0ab1fdce57357f210ac653698756a' "$stage" | sha256sum -c -
  chmod 755 "$stage"
  mv -f -- "$stage" "$bin_dir/tug"
)
```
<!-- linux-appimage-install:end -->

If FUSE is unavailable, see the [Linux AppImage extraction and DEB fallback](docs/KNOWN-LIMITS.md#linux-appimage-and-deb-fallback).

Open Discover to choose a compatible model, or import a GGUF through Library. Models download separately and carry their own terms.

## Build

Install the Node.js version in [apps/desktop/.node-version](apps/desktop/.node-version), rustup, CMake, and the [Tauri 2 prerequisites](https://v2.tauri.app/start/prerequisites/) for your platform. Use a native toolchain for the machine you are building on. The default x86-64 build requires AVX2, FMA, and F16C.

- **macOS.** Run `xcode-select --install` and install CMake. The packaged builds target macOS 11 or later.
- **Windows.** Install Visual Studio Build Tools with the Desktop development with C++ workload, the MSVC Rust toolchain, and WebView2. Run the commands in a Developer PowerShell. `npm run tauri:build -- --bundles nsis -- --locked` builds the NSIS installer.
- **Linux.** On Debian or Ubuntu, install the native dependencies shown below. `npm run tauri:build -- --bundles deb -- --locked` builds a DEB.

```sh
sudo apt-get update
sudo apt-get install build-essential clang cmake pkg-config libssl-dev libgtk-3-dev libwebkit2gtk-4.1-dev libayatana-appindicator3-dev libxdo-dev librsvg2-dev patchelf file
```

From a clean checkout, run these commands on any supported platform.

```sh
git clone https://github.com/barneywohl/tug.git
cd tug/apps/desktop
npm ci
npm run typecheck
npm test -- --coverage
npm run build
npm run tauri:build -- --locked
```

Rustup reads [rust-toolchain.toml](rust-toolchain.toml) to select the Rust version. The [Tug Community workflow](https://github.com/barneywohl/tug/actions/workflows/desktop-community.yml) targets macOS, Ubuntu, and Windows and uses both lockfiles.

Tauri writes packages under `src-tauri/target/release/bundle/`. To build only the native executable and renderer, run `npm run tauri:build -- --no-bundle -- --locked`.

Discover defaults to the Hugging Bay public catalog. Set `TUG_CATALOG_ORIGIN` in the build environment for another compatible HTTPS origin. For local development it also accepts HTTP on loopback. The Community build has automatic update checks off by default. To enable optional on-demand MLX runtime downloads, set `TUG_MLX_RUNTIME_URL` at build time. Direct Google Cloud Storage URLs also require the exact bucket name in `TUG_MLX_RUNTIME_GCS_BUCKET`. The runtime installer checks the configured origin and the pinned archive and manifest hashes.

[Apache License 2.0](LICENSE) · [Third-party notices](THIRD-PARTY.md) · [Security reporting](SECURITY.md)
