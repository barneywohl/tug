# Dependency license audit

Tug Community uses Apache License 2.0 for project-owned code. It includes a contributor patent grant and permits commercial redistribution under its terms. Third-party code, assets, and optionally downloaded components keep their own licenses. See the [Apache license text](LICENSE) and [third-party notices](THIRD-PARTY.md).

## Locked source dependencies

| Inventory | Scope | Result |
| --- | --- | --- |
| npm | 329 package-lock entries, including tooling and optional platform packages | 328 have a license in the lock. The installed khroma 2.1.0 archive includes an MIT license. |
| Cargo | 625 packages in locked Cargo metadata across targets, including Tug itself | All declare a license. Five declare MPL-2.0. |
| Vendored and optional | llama-cpp-2 wrapper, Tauri 2.11.6, bundled tokenizer fixture, KaTeX fonts, optional MLX runtime | Keep upstream terms. Model weights and MLX wheels are downloaded separately. |

npm primarily uses MIT, ISC, and Apache-2.0 or MIT, with BSD, MIT-0 and Unlicense entries. DOMPurify offers Apache-2.0 as an option. The build-tool data dependency caniuse-lite uses CC-BY-4.0. Retain its attribution if distributing that data.

MPL-2.0 packages in the Cargo resolution are cssparser, cssparser-macros, dtoa-short, option-ext, and selectors. Their licenses apply to the covered files. When distributing a binary containing them, identify the exact corresponding source and tell recipients how to obtain it, including any changes. Cargo also includes Unicode-3.0, CDLA-Permissive-2.0, BSD, ISC and Zlib terms. The r-efi crates offer MIT or Apache-2.0 as alternatives to LGPL. These declared terms do not require changing Tug's project license.

## Before publishing installers

Generate the notice inventory and CycloneDX SBOM from the exact package on each platform. Include applicable upstream license texts and attribution for the bundled JavaScript, KaTeX fonts, Rust libraries, SQLite, llama.cpp and vocab assets. Keep the vendored wrapper's MIT and Apache license files. Record the exact MPL sources and any relevant system-library or separately bundled runtime terms. Audit the actual wheels and model terms if a release later redistributes those bytes.

To reproduce the source inventory, run `npm ci` in `apps/desktop`, inspect `package-lock.json` and missing license fields in installed packages, then run `cargo metadata --manifest-path src-tauri/Cargo.toml --locked --format-version 1`. Package contents determine the notice set.
