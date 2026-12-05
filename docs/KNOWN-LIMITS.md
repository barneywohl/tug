# Tug Community known limits

## Builds and hardware

The [latest release](https://github.com/barneywohl/tug/releases/latest)
lists signed Tug product installers for macOS arm64, Windows x64 and Linux
x86-64. Check the asset provenance in each release before installing. The
Community tag contains separate source. To run a Community build, follow the
[build instructions](../README.md#build) from your Community checkout.
Automatic update checks are off by default in a Community source build.
The default x86-64 build requires AVX2, FMA and F16C.

## Community source scope

The Tug Community source export does not include the builder, Stage, or
Workshop. Building from this repository gives you the Community desktop
features, including Discover, local model import, and chat.

## Linux AppImage and DEB fallback

Open the AppImage in a Linux desktop session. If FUSE is unavailable, use
the extraction mode. If you installed Tug using the
[README command](../README.md#install), run the following command.

```sh
~/.local/bin/tug --appimage-extract-and-run
```

If you kept the executable AppImage elsewhere, pass the same flag to that
file. On Debian or Ubuntu, you can also install the DEB from the
[Releases page](https://github.com/barneywohl/tug/releases).

## Models and citations

Models download separately and carry their own licenses. Start with a
compatible GGUF that fits your computer. If a small model misses an
important detail in a long conversation or a large document, try a larger
compatible model that fits and check citations against the original file.

For a new problem, open a separate
[bug report](https://github.com/barneywohl/tug/issues/new?template=bug.yml)
with the Tug version, operating system and steps to reproduce it. Use a
small synthetic file for a file-related report.
