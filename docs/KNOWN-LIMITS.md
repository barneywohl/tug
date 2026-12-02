# Tug Community known limits

- Published packages target macOS arm64, Windows x64 and Linux x86-64. The
  [release notes](https://github.com/barneywohl/tug/releases) list the
  available installers. The default x86-64 build requires AVX2, FMA and F16C.
- Open a Linux AppImage in a desktop session. If FUSE is unavailable, run the
  executable AppImage with `--appimage-extract-and-run`. On Debian or Ubuntu
  the DEB provides another installation option.
- Models download separately and carry their own licenses. Start with a
  compatible GGUF that fits your computer. Small models can lose details in
  a long conversation or a large document. Use a larger compatible model if
  you need more detail, and check citations against the original file.
- Automatic update checks are off by default in a Community source build.
  Read each release's asset provenance before installing. The Community
  source tree and separately signed product builds can have different
  identities and features.

If a current release differs from this page, open a
[bug report](https://github.com/barneywohl/tug/issues/new?template=bug.yml)
with the version, operating system and steps. Use a redacted sample or a
small synthetic file for a file-related report.
