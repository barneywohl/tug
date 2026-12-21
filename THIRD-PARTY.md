# Third-party attribution

The renderer uses React, Tauri, highlight.js, DOMPurify, KaTeX and Mermaid with their transitive npm packages. The native application uses Tauri, WebKit or WebView2 supplied by the host, SQLite, Rust libraries and llama.cpp. The lockfiles identify the exact package releases.

The vendored llama-cpp-2 wrapper includes its upstream MIT and Apache-2.0 license texts in `vendor/llama-cpp-2`. Its patches are described in the same directory. Verify the underlying llama.cpp notice from the locked llama-cpp-sys-2 archive before distributing compiled artifacts.

The vendored Tauri 2.11.6 crate includes upstream MIT and Apache-2.0 license texts in `vendor/tauri-2.11.6` and a small path initialization patch for subframes.

The vendored Tauri updater 2.12.0 includes upstream MIT and Apache-2.0 license texts in `vendor/tauri-plugin-updater-2.12.0`. The macOS patch stages the update on the same volume and uses an atomic replacement. If replacement is unavailable, the app directs you to the installer.

Downloaded models and optional runtimes have their own license terms. The desktop package carries no model weights or preinstalled MLX distribution.
