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

Contributions are made under the [Apache License 2.0](LICENSE). Preserve
applicable copyright and attribution notices.

Use `git commit -s` to sign off your own contribution under the
[Developer Certificate of Origin 1.1](https://developercertificate.org/).

See [maintainer operations](docs/MAINTAINING.md) for issue triage and
the release checklist. Start with the [known limits](docs/KNOWN-LIMITS.md)
when checking a platform report.
