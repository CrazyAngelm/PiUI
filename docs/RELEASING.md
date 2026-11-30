# Releasing Nano Desktop

This guide is for the repository owner. Releases are built on the release
computer and published to GitHub with `scripts/publish-update.mjs` (see
[Cutting a release](#cutting-a-release)), which creates the tag `vX.Y.Z`, a
GitHub **pre-release** and the update feed installed copies read. The
[Release workflow](../.github/workflows/release.yml), which builds every
platform in CI, runs only on request (`gh workflow run release.yml --ref vX.Y.Z`).
Code signing and signed automatic updates are optional: they switch on only
when their keys exist. Without them the build is unsigned and never checks for
updates.

Windows is the primary, verified platform. Linux packages (Ubuntu 22.04 and
newer) contain native agents in the bridge's own process group: the host ends
the group when a session stops, and the bridge ends it when the host is gone.
A tool process that starts its own session (`setsid`) leaves that group;
Windows job objects have no such gap. macOS is
experimental (ad-hoc signed, not notarized). Releases stay pre-releases until
the Windows build is code-signed.

## What a release produces

| Job | Runner | Produces |
| --- | --- | --- |
| `verify` | Ubuntu | Fails unless the tag equals every declared version (`scripts/check-version.mjs --tag`) and `CHANGELOG.md` has a section for it. |
| `windows` | Windows | All quality gates (repo audit, spec, `pnpm check`, tests, contract tests, rustfmt, clippy, `cargo test --workspace`), then `NanoDesktop_X.Y.Z_x64-setup.exe` (NSIS, per-user install) and `NanoDesktop_X.Y.Z_windows_x86_64.exe` (portable). Authenticode-signed when a certificate is configured; `…-setup.exe.sig` when update signing is configured. |
| `linux` | Ubuntu 22.04 | `NanoDesktop_X.Y.Z_amd64.deb` and `NanoDesktop_X.Y.Z_amd64.AppImage`, plus `.sig` files when update signing is configured. |
| `macos` | macOS | Experimental `NanoDesktop_X.Y.Z_universal.dmg` (Apple Silicon and Intel), plus `NanoDesktop_X.Y.Z_universal.app.tar.gz` and its `.sig` when update signing is configured. A failure here never blocks the release. |
| `publish` | Ubuntu | Verifies each job's checksums, writes one `SHA256SUMS.txt` for all files, writes `latest.json` when update signatures exist, and creates the pre-release with generated notes (`scripts/release-feed.mjs`). With `latest.json` it also refreshes the rolling update-channel release (tag `updater` by default). |

Names (ADR-046): `productName` is "Nano Desktop" and `mainBinaryName` is
`nano-desktop`, so the Windows executable is `nano-desktop.exe`. Tauri names its
bundles after the product (`Nano Desktop_X.Y.Z_x64-setup.exe`); the release
scripts drop the space (`NanoDesktop_X.Y.Z_x64-setup.exe`) because GitHub
rewrites spaces in asset names and the checksum lines would stop matching. The
bundle identifier `dev.piui.desktop`, crate and package names stay, so existing
data and settings keep working.

Each build job also uploads its files as a workflow artifact
(`NanoDesktop-vX.Y.Z-<platform>`), so a failed publish can be inspected or retried.

## One-time setup

Add secrets and variables under **Settings → Secrets and variables → Actions**.
Secrets stay encrypted; variables are plain text and must not hold secrets.
Never commit keys, certificates or passwords; `.gitignore` already excludes
`*.key`, `*.pem`, `*.pfx` and `*.p12`, and `pnpm repo:check` rejects private keys.

The Windows Release job uses `NANO_HARNESS_READ_TOKEN` to check out the pinned
commit of `NanoAgents/NanoHarness`. Give that token read access to the contents
of this repository only. The checkout discards its credentials before the
engine build runs.

### Signed automatic updates

Do this **before** tagging the first release that should update itself: a build
can only verify updates with the public key it was built with. A build released
without the key never checks for updates, and its users update manually once.

1. Generate the updater key pair on a trusted machine (choose a strong password
   when asked):

   ```bash
   pnpm tauri signer generate -w ~/.tauri/piui-updater.key
   ```

   This writes the private key `~/.tauri/piui-updater.key` and the public key
   `~/.tauri/piui-updater.key.pub`. Back up the private key and its password
   offline, in two places. If it is lost, installed builds can no longer be
   updated and every user must reinstall manually.
2. Add the secrets:
   - `TAURI_SIGNING_PRIVATE_KEY`: the contents of `piui-updater.key`;
   - `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`: its password.
3. Add the variable `PIUI_UPDATER_PUBKEY`: the contents of
   `piui-updater.key.pub` (one base64 line). Optional variables:
   - `PIUI_UPDATER_ENDPOINT`, only to read the feed from somewhere else. The
     default is
     `https://github.com/CrazyAngelm/PiUI/releases/download/updater/latest.json`
     (GitHub's `releases/latest/download/…` skips pre-releases, so releases
     keep `latest.json` on a rolling release instead);
   - `PIUI_UPDATER_CHANNEL_TAG` if that rolling release should use a tag other
     than `updater` (then set the endpoint to match).

When the key pair exists, the release builds contain the updater
(`plugins.updater` with the public key and endpoint) and the bundler signs the
update artifacts. If only half of it exists, the build log says what is missing
and the release is built without updates; malformed values fail the build.

#### Publishing a locally built release

Releases built on your own computer (`node scripts/release-build.mjs windows`)
update installed copies the same way once the feed is published. When the shell
sets no key variable, the build uses the key pair at
`~/.tauri/piui-updater.key` and `.key.pub` (or the file named by
`PIUI_UPDATER_KEY_FILE`), passing the private key to the bundler by path. The
release computer has that pair (no password) and a copy on another drive.
Losing it does not break
anything already installed, but those copies then need one manual install of a
build signed with a new key.

```powershell
node scripts/release-build.mjs windows     # "Updates: on" in its first lines
node scripts/publish-update.mjs            # checks artifacts/, writes latest.json, prints the plan
node scripts/publish-update.mjs --publish  # uploads vX.Y.Z and refreshes the updater release (gh)
```

Push the commit first: a new release is tagged at this checkout's commit, and
re-publishing an existing version is refused unless its tag points at the same
commit. The feed lists only the files that run uploads, after they are checked
against `SHA256SUMS.txt`. A feed on the channel that also serves Linux or macOS
is not replaced by a Windows-only one unless you pass `--drop-platforms`.

The first build with the key is still installed by hand once; every build after
it is offered in Settings → About.

What users get: Settings → About shows the version, **Check for updates**,
release notes and **Download and restart** behind a confirmation. **Check for
updates automatically** is off by default; when turned on, Nano Desktop checks well after
start and once a day, and only shows a notice. Every download is verified
against the built-in public key before anything runs; Nano Desktop stops running chats
and pipeline steps as it does on quit, installs and restarts.

### Windows code signing (Authenticode)

SmartScreen's "Unknown publisher" goes away only with an Authenticode
signature, and its warning fades as a signed publisher gains reputation. Since
June 2023 a new certificate's private key must live on a hardware token or a
cloud signing service, so a `.pfx` file is available only for older
certificates. In practice:

- **Azure Artifact Signing** (method B below): the cheapest, built for CI, but
  open only to organizations and individuals in the countries Microsoft lists.
- **An OV certificate on a USB token or in a cloud service that installs it
  into the Windows certificate store** (for example Certum SimplySign): sign
  local builds with `PIUI_WINDOWS_CERTIFICATE_THUMBPRINT=<SHA-1 thumbprint>`
  while the token or the cloud client is connected; `release-build.mjs` passes
  it to the bundler.

Pick **one** method.

**A. Certificate file (`.pfx`)** — an OV or exportable certificate:

1. Encode it: `[Convert]::ToBase64String([IO.File]::ReadAllBytes("piui-signing.pfx")) | Set-Clipboard`
2. Secrets: `WINDOWS_CERTIFICATE` (that base64 text) and
   `WINDOWS_CERTIFICATE_PASSWORD`.
3. Optional variable `PIUI_WINDOWS_TIMESTAMP_URL` (RFC 3161; default
   `http://timestamp.digicert.com`).

The workflow imports the certificate into the runner's user store for the build
only and deletes the decoded file at once. Certificates on hardware tokens (most
EV certificates) cannot be exported; use method B or sign locally.

**B. Azure Artifact Signing** (formerly Trusted Signing):

1. Variables: `PIUI_AZURE_SIGNING_ENDPOINT` (for example
   `https://weu.codesigning.azure.net/`), `PIUI_AZURE_SIGNING_ACCOUNT`,
   `PIUI_AZURE_SIGNING_PROFILE` (certificate profile).
2. Secrets for an app registration that has the signer role on that profile:
   `AZURE_CLIENT_ID`, `AZURE_CLIENT_SECRET`, `AZURE_TENANT_ID`.

The workflow installs `artifact-signing-cli` 0.11.0 and Tauri calls it for the
executable, the installer and the uninstaller. When the certificate is valid the
Windows job records `signed`, the release notes say so, and
`prepare-windows-release.ps1 -RequireSignature` fails the build if any shipped
executable lacks a valid signature. Once Windows builds are signed, releases can
stop being pre-releases: remove `--prerelease` from the publish step.

### macOS (experimental)

The app is ad-hoc signed (`tauri.macos.conf.json`) and not notarized, so users
open it with right-click → **Open** the first time. Developer ID signing and
notarization are not wired into the workflow yet.

## Cutting a release

1. Set the new version everywhere it is declared: `package.json`,
   `apps/desktop/package.json`, `apps/desktop/src-tauri/tauri.conf.json`,
   `[workspace.package]` in `Cargo.toml` (then run `cargo check` so `Cargo.lock`
   follows) and the client versions in `crates/piui-runtime/bridge/codex.mjs`,
   `hermes.mjs` and `acp.mjs`. Contract and protocol versions are separate; do not bump
   them for a release.
2. Add `## [X.Y.Z] - YYYY-MM-DD` to `CHANGELOG.md` (the release notes and the
   in-app notes come from this section) and update the compare links.
3. Run `pnpm repo:check`; it names every declaration that disagrees.
4. Commit, push to `master` and wait for CI to pass.
5. On the release computer, from that commit: `node scripts/release-build.mjs windows`,
   then `node scripts/publish-update.mjs --publish`. It tags the commit, creates
   the pre-release with the files and notes, and refreshes
   `…/releases/download/updater/latest.json`; installed copies then offer the
   update in Settings → About.
6. To build Linux and macOS as well, run the **Release** workflow on the tag
   (`gh workflow run release.yml --ref vX.Y.Z`); it needs the updater key as the
   `TAURI_SIGNING_PRIVATE_KEY` secret to keep their updates on.

## Building a release locally

For Windows, first build the engine from a clean Nano Harness checkout at the
commit in `scripts/nano-runtime/nano-harness/source.json`. In that checkout run
`npm ci --ignore-scripts`, then `npm run pack:packages -- --out <absolute-artifact-directory>`.
This command rebuilds the engine before packaging it. For an already hydrated
checkout, `--offline-model-data` selects the checked local model data. Set
`PIUI_NANO_FORK_ARTIFACTS` to the absolute path of the resulting `manifest.json`
before invoking either Windows build below. The build verifies the commit and
the digest of every engine archive.

```bash
pnpm release:windows   # on Windows: NSIS installer + portable executable
pnpm release:linux     # on Linux: .deb + AppImage (needs the Tauri system packages)
pnpm release:macos     # on macOS: universal .app update archive + .dmg
pnpm build:portable     # on Windows: the portable executable only, no installer
node scripts/release-build.mjs windows --dry-run   # show what is enabled, build nothing
```

On a Windows machine with WSL and Docker Desktop, build the Linux packages of
the current commit with:

```bash
wsl -d Ubuntu -- bash tools/linux-build/build.sh
```

It builds in an Ubuntu 22.04 container (`tools/linux-build/Dockerfile`, the
release job's base and glibc floor) from a separate Linux checkout on the WSL
disk (`~/build/piui-linux`, which keeps the Linux `node_modules` and `target/`
cache). It builds `HEAD` plus uncommitted changes to tracked files; untracked
files are left out. In a tree shared with other work in progress,
`PIUI_LINUX_COMMITTED_ONLY=1` builds exactly the commit and ignores the changes. The `.deb`, the AppImage and an
updated `SHA256SUMS.txt` land in `artifacts/` next to the Windows files.

What keeps it fast, and what a slow Linux build means:

- The slow part is the builder image (about 300 Ubuntu packages, 10-30 minutes
  on a 1 MB/s link, and the Docker build network drops DNS now and then, so the
  Dockerfile retries apt and the downloads). It is built once per Dockerfile
  change and tagged with the Dockerfile hash; `build.sh` skips the build when
  the tag exists. Docker Desktop or a clean-up can still delete an image, so
  run a build once with `PIUI_LINUX_SAVE_IMAGE=1` (add `PIUI_LINUX_FORCE=1`
  when nothing changed, since the skip below comes first): the image is also
  saved as a gzip archive of about 0.6 GB in `~/build/piui-linux-cache/image/`
  and a missing image is then loaded from it (about a minute) instead of built
  again. Delete the archive to get the old behaviour back.
- The cargo registry and git folders, the pnpm store and the bundler's tools
  (`~/.cache/tauri`: linuxdeploy and its plugins, otherwise downloaded on every
  build) live in plain folders under `~/build/piui-linux-cache` (`PIUI_LINUX_CACHE`
  moves it), not in Docker volumes.
- `target/` in the Linux checkout keeps the compiled dependencies. A build
  right after a long gap, or after `Cargo.lock` changed, recompiles them.
- Asking again for the same state is free: when the commit, the uncommitted
  changes to tracked files, the Dockerfile and the signing configuration are the
  ones of the last build, and the checksums of the packages in `artifacts/` still
  match, `build.sh` prints them and exits in seconds. `PIUI_LINUX_FORCE=1` builds
  anyway.
- Every phase prints its duration and every container line its elapsed time,
  so the next slow build shows where the time went. Measured on a quiet machine
  with everything cached: about 4 minutes (frontend 30 s, cargo 170 s of which
  `piui-desktop` and its thin LTO link are the long pole, bundles 35 s). Timings
  swing by 30% when the machine is busy.
- Tried and rejected: optimizing build scripts and proc macros
  (`CARGO_PROFILE_RELEASE_BUILD_OVERRIDE_OPT_LEVEL=3`). It rebuilds the whole
  dependency tree once, the gain stayed inside the noise, and the executable was
  not byte-identical to the default build's.

Updates on Linux. The app shows its update controls (Settings → About) only when
the build carries the updater, which needs the updater key pair; without it the
app reports updates as not configured and the controls are absent. `build.sh`
therefore uses the pair that signs the Windows releases (`~/.tauri/piui-updater.key`
of the Windows user, or the file named by `PIUI_UPDATER_KEY_FILE`, or the
`PIUI_UPDATER_PUBKEY` / `TAURI_SIGNING_PRIVATE_KEY` variables). The container gets
the key files read-only and only for the release step, not for `pnpm install`.
The build ends with `Updates: on` (the AppImage and `.deb` then have `.sig` files)
or `Updates: OFF`. An installation from an unsigned Linux build needs one manual
upgrade to a signed package before it can offer updates. To publish: build Windows,
then Linux (`build.sh` adds its files
to `artifacts/`), then `node scripts/publish-update.mjs --publish`; the script
uploads every `NanoDesktop_X.Y.Z_*` file and refuses a feed that would drop the
Linux platforms the live feed already serves.

`pnpm build:portable` is the quick local update: it skips the installer and
replaces `artifacts/` with the new executable and its checksum. A copy that is
still running is moved aside (`*.old`) and keeps working until it is restarted.
It is unsigned and has no updater, so it refuses to run with the signing or
updater variables set.

Both Windows x64 release commands build an executable with a private Nano
runtime. The build host uses a Node.js distribution that includes npm.
The build verifies the pinned Windows utilities and installs the engine from
the fork artifact set. Third-party dependencies come from the lock with npm
lifecycle scripts disabled. At first Nano
launch, the host extracts the embedded package under the application data
directory and verifies it against the embedded manifest. Nano sessions use
that Node.js and Pi. The ordinary Pi harness still uses the user's installation.

Local release commands check the declared versions before staging. Windows
builds reuse the archive and file manifest from a completed staging run under
`target/nano-runtime-win32-x64-<digest>/`. The key covers the staging script
(including pinned binary hashes), package manifest, lockfile, npm package
metadata and the verified engine artifact digests. Each reuse checks both file
digests. The release smoke tests still
exercise the embedded runtime before Tauri builds the application.

The same environment variables as in CI turn on signing locally:
`TAURI_SIGNING_PRIVATE_KEY` (or `TAURI_SIGNING_PRIVATE_KEY_PATH`),
`TAURI_SIGNING_PRIVATE_KEY_PASSWORD`, `PIUI_UPDATER_PUBKEY` and
`PIUI_UPDATER_ENDPOINT` for updates; `PIUI_WINDOWS_CERTIFICATE_THUMBPRINT` (a
certificate already in your Windows store, including a hardware token) or the
`PIUI_AZURE_SIGNING_*` and `AZURE_*` values for Authenticode.
`scripts/release-config.mjs` writes the resulting Tauri config fragment to
`target/release-config/` and passes it to `tauri build --config`; it prints
which features are on and never prints secret values. Output goes to
`artifacts/` with `SHA256SUMS.txt`.

`target/` stays after the build as the compile cache, so the next build
recompiles only what changed. Every build ends with
`node scripts/build-cache.mjs prune`, which removes installer staging and drops
whole profile trees only over the size budget; `pnpm build:cache status` shows
the sizes and `pnpm build:cache clean` removes the cache. The storage rules are
in [AGENTS.md](../AGENTS.md).

## Verifying a release

- **Checksums.** Linux: `sha256sum --check --ignore-missing SHA256SUMS.txt`;
  macOS: `shasum -a 256 --check --ignore-missing SHA256SUMS.txt`; Windows:
  `Get-FileHash .\NanoDesktop_X.Y.Z_x64-setup.exe -Algorithm SHA256` and compare with
  the file's line.
- **Authenticode.** `Get-AuthenticodeSignature .\NanoDesktop_X.Y.Z_x64-setup.exe`
  must report `Valid` and your certificate's subject.
- **Update signatures.** A `.sig` file and `PIUI_UPDATER_PUBKEY` are base64
  wrappers around minisign files:

  ```bash
  base64 -d NanoDesktop_X.Y.Z_x64-setup.exe.sig > setup.minisig
  echo "$PIUI_UPDATER_PUBKEY" | base64 -d > piui-updater.pub
  minisign -V -p piui-updater.pub -m NanoDesktop_X.Y.Z_x64-setup.exe -x setup.minisig
  ```

- **In the app.** Install the previous release, open Settings → About, choose
  **Check for updates**, confirm **Download and restart**, and check that Nano Desktop
  restarts on the new version with chats, pipelines and settings intact.

## Rollback

- **Stop a bad update from spreading first.** Upload the previous release's
  `latest.json` to the update channel:
  `gh release upload updater latest.json --clobber` (or delete the asset, which
  makes checks fail harmlessly). Installed builds never downgrade on their own:
  the updater only installs newer versions, so fix forward with `X.Y.Z+1`.
- **Hide the release.** `gh release edit vX.Y.Z --draft` or delete its assets.
- **Manual downgrade.** Users can run the previous installer over the new
  version. A newer version may already have written data that an older one
  cannot read; say so in the notes and keep a copy of the app data folder when
  in doubt.
- **Lost or leaked updater key.** Installed builds trust only the public key
  they were built with. If the private key leaked, remove `latest.json` from the
  channel at once, generate a new key pair, publish a release that users install
  manually, and announce it. If the key is merely rotated while still safe, sign
  one release with the old key that already contains the new public key.
- **Leaked Authenticode certificate.** Revoke it with the issuer, replace the
  secrets and publish a new signed release.

## Known limits

- The update feed (`latest.json`) is served over HTTPS but is not signed; only
  the artifacts are. The Tauri CLI 2.11 does not record the signed version in
  update signatures, so the updater's `requireSignedVersion` check stays off: a
  tampered feed could offer an older validly signed build under a newer version
  number. Turn `requireSignedVersion` on once the Tauri CLI records the version
  and every offered release has been re-signed.
- The portable Windows executable updates by installing the NSIS build for the
  current user.
- Linux `.deb` updates use the system package installer, which may ask for a
  password; AppImage updates replace the AppImage file in place.
- macOS builds are not notarized, and macOS agent lifecycle containment is not
  yet verified. Linux containment is a process group (see above).
- On Linux and macOS, harnesses and Node.js are searched in the process `PATH`,
  then in the `PATH` of the user's login shell (`$SHELL -ilc`; bash, zsh and
  fish; one run of up to 5 s after start, repeated by **Check again**, never in
  safe mode), then in the usual install folders (`~/.local/bin`, nvm, fnm,
  volta, bun, pnpm, `~/.opencode/bin`, `~/.cargo/bin`, Homebrew). A desktop
  launcher does not give an application what `.bashrc` or `.zshrc` set, which
  is why the shell is asked. `PIUI_NODE`, `PIUI_PI_CLI`, `PIUI_CLAUDE_BIN` and
  `PIUI_HERMES_ROOT` stay overrides. A startup file can tell this run by
  `PIUI_RESOLVING_ENVIRONMENT=1`. Only `PATH` is taken: variables exported just
  in a shell profile (provider API keys) are still not passed to agents started
  from a desktop launcher, so sign in inside the agent or start Nano Desktop
  from a terminal (ADR-063).
- On Linux, Nano stores its refresh token in the desktop Secret Service when
  available. If the store is unavailable, sign-in lasts until the app exits.
  Nano uses the separately installed Pi.
