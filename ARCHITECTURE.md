# Tug Community architecture

Tug has a TypeScript desktop interface and a native Rust application. The
interface handles Discover, conversations, model choices and Library. Tauri
passes typed commands to the native application, which owns the local
profile, file dialogs, catalog access, download checks and execution.

- [Renderer and UI](apps/desktop/src) contains the user-facing flows.
- [Tauri configuration](apps/desktop/src-tauri/tauri.conf.json) and
  [capabilities](apps/desktop/src-tauri/capabilities) describe the desktop
  shell and permissions. The [native command layer](apps/desktop/src-tauri/src/commands.rs)
  is the boundary for filesystem, runtime and network actions.
- [Catalog access](apps/desktop/src-tauri/src/catalog.rs) queries the
  configured compatible catalog. [Download verification](apps/desktop/src-tauri/src/verify.rs)
  checks expected content before use.
- The [inference runtime](apps/desktop/src-tauri/src/engine/mod.rs) loads
  compatible models. [File chat](apps/desktop/src-tauri/src/file_chat/mod.rs)
  prepares local context and source citations. The [profile store](apps/desktop/src-tauri/src/store.rs)
  holds saved records on the device.

Use the [platform prerequisites and pinned toolchains](README.md#build) for
a reproducible build. The public history starts with the Community export.
Release notes identify how the tagged Community source and any separately
built product installers relate. See [release maintenance](docs/MAINTAINING.md)
and [privacy](PRIVACY.md).

## Open source and hosted services

The Apache 2.0 Community source covers local model inference, local
conversations and file chat, public catalog access and download
verification. These paths are available without a paid account. A model
can have its own license and download terms.

Hosted services have their own access terms. Paid sync, hosted inference
and remote compute, team governance and bulk catalog services belong to
the hosted product scope. Check the current service terms and availability
before relying on a hosted feature. The [privacy notice](PRIVACY.md) describes
which Community actions contact an external service.
