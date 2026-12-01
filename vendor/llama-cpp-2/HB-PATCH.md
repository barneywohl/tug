Upstream llama-cpp-2 0.1.157 (MIT/Apache-2.0), vendored for HB-SEC-007.
Source is the published crates.io 0.1.157 crate. Only src/model.rs is changed: expose llama.cpp file-pointer loading through the existing model ownership wrapper. The sys dependency is pinned to =0.1.157 so the audited native implementation remains reproducible. No pathname fallback. Split models are unsupported by the upstream FILE* API.
Upstream trailing whitespace in README.md and grammar/json.gbnf was normalized for repository checks.
