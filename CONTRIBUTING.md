# Contributing to Tug

Use [GitHub issues](https://github.com/barneywohl/tug/issues) for bug
reports and feature proposals. For bugs, include your Tug version, operating
system, reproduction steps and what you expected to happen. Report security
vulnerabilities privately using [SECURITY.md](SECURITY.md).

Keep pull requests focused. Describe the change and the checks you ran, and
link any related issue. Include tests for behavior changes when practical.
Install the [build prerequisites](README.md#build) and run these checks from
the repository root:

```sh
cd apps/desktop
npm ci
npm run build
npm test
```

For changes to native behavior or packaging, also run `npm run tauri:build` on
the affected platform when possible. Label any platform checks you could not
run in your pull request.

### Offline PDF citation check

1. Use a Tug Community source build with the Qwen3 1.7B GGUF already
   downloaded locally, as in the [offline PDF demo](README.md#offline-pdf-demo).
2. Create a one-page PDF with selectable text containing a unique word, such
   as `Harborfern`. Disconnect from the network and attach the synthetic PDF.
3. Ask Tug for the unique word. Confirm the answer gives the word, then open
   its citation and confirm that it identifies page 1 of the PDF.
4. Record the operating system and its version, Tug build version or commit,
   model filename and result in your report. Omit private file paths.

On December 3, 2026 (UTC), the published Tug v0.2.125 Linux x86-64 AppImage
passed this check through **Library → Chat** on Omarchy 4.0.1 with
`qwen2.5-0.5b-instruct-q4_k_m.gguf`. With outside network access blocked, it
returned the made-up word `Thalvexorium` from a one-page PDF. Clicking the
citation opened the matching passage on page 1.

The signed Tug Product 0.2.126 release fixes page citations in its main chat.
The Linux release candidate opened the same passage on page 1, including after
a restart.

Contributions are made under the [Apache License 2.0](LICENSE). Preserve
applicable copyright and attribution notices.

Use `git commit -s` to sign off your own contribution under the
[Developer Certificate of Origin 1.1](https://developercertificate.org/).

See [maintainer operations](docs/MAINTAINING.md) for issue triage and
the release checklist. Start with the [known limits](docs/KNOWN-LIMITS.md)
when checking a platform report.
