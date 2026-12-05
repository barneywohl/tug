# Offline PDF citation test log, December 3, 2026

Follow the [offline PDF citation check](../CONTRIBUTING.md#offline-pdf-citation-check)
to repeat this test.

On December 3, 2026 (UTC), the published Tug v0.2.125 Linux x86-64 AppImage
passed this check through **Library → Chat** on Omarchy 4.0.1 with
`qwen2.5-0.5b-instruct-q4_k_m.gguf`. With outside network access blocked, it
returned the made-up word `Thalvexorium` from a one-page PDF. Clicking the
citation opened the matching passage on page 1.

The signed Tug Product 0.2.126 release fixes page citations in its main chat.
The Linux release candidate opened the same passage on page 1, including after
a restart.
