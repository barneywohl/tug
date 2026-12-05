# Tug Community maintenance

## Issue triage

Assign one maintainer to the queue each weekday. The assigned maintainer
reads new issues, links duplicates to the original, and checks confirmed
installation, update and data-loss reports first. Ask for platform, app
version and a short reproduction. Keep credentials, customer files and
private logs out of issues. Follow the [security reporting process](../SECURITY.md)
for security-sensitive reports.

Use `needs-repro` for reports missing a reproduction, `confirmed` after a
clean-profile reproduction and `release-blocker` for confirmed installation,
update or data-safety failures. Use GitHub's `good first issue` label for
small work with a named file and a runnable check. Before the end of the day,
leave a fix link, focused test or specific next step on each issue worked.

## Changelog and release

Keep a short note for each user-visible fix in the relevant pull request.
Link the issue and say what changed for the user. At release time, collect
the notes into GitHub Releases, group them by Added and Fixed, and list the
qualified platforms and any known limits.

Record the immutable source tag and commit, qualified platform installers
and SHA-256 checksums. Include package inventories or SBOMs, required
attribution, and available signed provenance. For an installer built from
a different source commit, record its actual commit and signer separately
from the Community tag. Verify the attached bytes and source references
from the public release after publishing. Keep tags immutable and use a
new patch release to correct a published package.

After a new stable release becomes GitHub Latest, run
`python3 scripts/sync-readme-install.py` from the repository root and review
the README diff. Use `python3 scripts/sync-readme-install.py --check` to check
that the pinned Linux URL and checksum still match Latest without editing.

### Packaging and permissions

Use the [pinned tools and prerequisites](../README.md#build). Start from the
exact tagged checkout and record the source and artifact hashes. Verify
the expected app identifier, version, Tauri capability files and installer
identity against that checkout. The Community desktop identifier is
`xyz.huggingbay.tug-community`. Use a disposable profile to test launch,
local save and any permission-sensitive change.

For a signed macOS package, check the actual app signature and entitlements
against the tagged build configuration. The Community configuration enables
the hardened runtime. Keep the authorization for any entitlement change
with the change review. For Windows and Linux, check the platform-specific
Tauri configuration, package contents and a fresh launch.

Automatic update checks are off by default for Community builds. A builder
can set `TUG_UPDATE_FEED` to a clean HTTPS URL ending in `/latest.json`.
Use the matching update verification key for that distribution and keep
signing credentials outside the repository and public build logs. Exercise
the deployed feed with a clean test install before announcing updates.
Review [third-party licensing](../LICENSES.md) before publishing installers.

## Weekly adoption

Once a week, record the date, latest public tag and public GitHub star count
in the release planning log. Use the repository total, without collecting
accounts or adding app analytics.
