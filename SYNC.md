# Sync a Tug Community release

Use the product release receipt to pin the prior and current **shipped** desktop commits and versions. Keep a local record of the upstream-to-public commit mapping, the release receipts and the source review. The public tags refer to the Community export commits. The signed product installers are distributed separately from the Community source tree and include product features outside that tree.

## Prepare the source

Use a dedicated public checkout, a local upstream checkout with both shipped commits, Git, Python 3.9 or newer, and Gitleaks 8.30.1 or newer. Configure GitHub credentials for the public repository and use a public commit identity, such as your GitHub noreply address.

```sh
git clone https://github.com/barneywohl/tug.git tug-community-export
cd tug-community-export
python3 scripts/sync-community.py prepare "$UPSTREAM_CHECKOUT" "$PREVIOUS_SHIPPED_SHA" "$SHIPPED_SHA"
```

The script ports changes to existing exported paths in the desktop app, optional MLX runtime and vendored dependencies. When the versions introduce a new Community file, explicitly review its full contents and add its exact upstream path to a private newline-delimited allowlist. Run the same command from a fresh clone with `--allowlist "$REVIEWED_NEW_PATHS"`. Keep the path report private. Resolve conflicts, renames and deletions in the Community checkout. Keep the existing Community packaging, routes, installer identity, privacy changes and local-first defaults. Keep Team, Builder, hosted fallbacks, Teach, release infrastructure and the proprietary shell outside the export. Check for new dependencies on those paths in code that stayed in Community.

Verify the version in the desktop package manifest, npm lockfile, Cargo manifest and lockfile, and Tauri config. Build and test the Community changes and check the dependency notices. Stage the reviewed files.

## Review and publish

1. Review the full staged tree and the staged diff for credentials and signing material, private hosts and addresses, user or collaborator data, local paths, unpublished assets and release infrastructure. Inspect fixtures, archives and images, including metadata. Confirm file modes, paths and commit identity. Resolve every finding and review the resulting tree. Record `git write-tree` with the zero-findings review.
2. Commit on top of the current public `main` with a single release commit. Run both scans on the committed snapshot and its reachable history. Gitleaks uses default rules with full redaction and no repository-specific exceptions.
3. Publish the reviewed tree. The script verifies the tree ID, runs both scans again and requires the commit's only parent to be current public `main`. If the remote advances, reapply and review the resulting tree.

```sh
python3 scripts/sync-community.py scan
python3 scripts/sync-community.py publish --reviewed-tree "$REVIEWED_TREE"
```

## Publish the GitHub release

Read the versioned public updater feed and its companion checksum manifest. Verify their signatures with the published updater public key. Download the signed macOS, Windows and Linux installers from their public URLs and check the SHA-256 of each file against the manifest. Generate `SHA256SUMS` with the exact GitHub filenames. Generate third-party notices and platform SBOMs for the actual installers using [LICENSES.md](LICENSES.md). Identify the corresponding MPL sources and record obligations for separately bundled runtimes and libraries.

Create a draft GitHub release tagged at the published Community commit. Upload the original installers, `SHA256SUMS` and attribution. Verify the asset names, sizes and digests and the tag target before making the draft public. Check the public release, the desktop package version on `main` and the [public license](https://github.com/barneywohl/tug/blob/main/LICENSE).
