# Packaging and releases

## Cutting a release

1. Set `[workspace.package] version` in the root `Cargo.toml` (the only place the version lives), run `cargo xtask ci`, commit.
2. Tag that commit and push the tag:

   ```sh
   git tag v1.2.3
   git push origin v1.2.3
   ```

3. `.github/workflows/release.yml` checks that the tag equals `v` + the Cargo.toml version, builds every package, writes `SHA256SUMS.txt` and publishes a GitHub release with all of it. A tag with a hyphen (`v1.3.0-rc.1`) becomes a pre-release, which GitHub's "latest" release, and so the in-app updater, skips.

Running the workflow by hand (Actions, Release, Run workflow) is a dry run: it builds every package from the chosen branch and keeps them as workflow artifacts, and publishes nothing.

Before the first release:

- Put the GPL text in `LICENSE` at the repository root and set `license = "GPL-3.0-or-later"` in `[workspace.package]` (see `Cargo.toml.changes` in the draft).
- WiX: `release.yml` installs WiX 7, which stops with error WIX7015 until its Open Source Maintenance Fee EULA is accepted. Read the [OSMF EULA](https://github.com/wixtoolset/wix/blob/v7.0.0/OSMFEULA.txt) (no fee below US$10,000 a year of revenue from projects that use WiX). If you accept it, set `WIX_EULA: "wix7"` in the Windows job. If you do not, set `WIX_VERSION: "5.0.2"` (MS-RL, no EULA step); the same `.wxs` builds with both.

## What a release contains

| File | Platform | What |
|---|---|---|
| `superimage-<v>-windows-x64.msi` | Windows 10/11 x64 | Per-user installer: `%LOCALAPPDATA%\Programs\SuperImage Studio`, Start Menu entry, folder added to the user's `PATH` for `superimage-cli`. The first page offers a desktop shortcut (ticked on a first install, as chosen before on an upgrade; `msiexec /i … DESKTOPSHORTCUT=0` or `=1` without the UI). No admin rights needed. |
| `superimage-<v>-windows-x64-portable.zip` | Windows x64 | Both exes and the licence in one folder. |
| `superimage-<v>-macos-universal.dmg` | macOS 11+, Apple Silicon and Intel | `SuperImage Studio.app` (the CLI is inside too: `Contents/MacOS/superimage-cli`). |
| `superimage-cli-<v>-macos-universal.zip` | macOS 11+ | The CLI on its own. |
| `superimage-<v>-linux-<arch>.AppImage` | Linux x86_64 / aarch64, glibc 2.35+ | One file. `--cli` as the first argument, or a link named `superimage-cli`, runs the CLI. |
| `superimage_<v>_<amd64\|arm64>.deb` | Debian 12+, Ubuntu 22.04+ | Installs to `/usr/bin`, with desktop entry, icons and AppStream data. |
| `superimage-<v>-linux-<arch>.tar.gz` | Linux | `bin/` and `share/`: `tar -xzf … -C ~/.local --strip-components=1`. |
| `SHA256SUMS.txt` | all | `sha256sum -c --ignore-missing SHA256SUMS.txt` checks a download. |

The `.deb` keeps cargo-deb's `name_version_arch.deb` naming with the Debian revision switched off (`revision = ""`), so its version is the tag's. Inside the package, a pre-release version is written `1.3.0~rc.1` so that it sorts before `1.3.0`.

## Signing

Nothing is signed with a certificate.

- **Windows**: the MSI and the exes are unsigned. SmartScreen shows "Windows protected your PC" until the files build up reputation; users click *More info*, then *Run anyway*.
- **macOS**: the app and the CLI are ad-hoc signed (`codesign -s -`), which Apple Silicon requires for any code to run, but they are not notarised. A downloaded DMG is quarantined, and since macOS 15 the Control-click > Open bypass is gone: users open the app once, then allow it in *System Settings > Privacy & Security > Open Anyway*, or run `xattr -dr com.apple.quarantine "/Applications/SuperImage Studio.app"`. The same applies to the CLI from the zip (`xattr -d com.apple.quarantine superimage-cli`). Setting `MACOS_SIGN_IDENTITY` to a Developer ID certificate in the keychain switches `package.sh` to real signing; notarisation would be one more step.
- **Linux**: nothing is signed; `SHA256SUMS.txt` is the integrity check.

The in-app updater verifies every download against `SHA256SUMS.txt` from the same release. That protects against a corrupted download, not against someone who can publish releases.

## Icons

Inputs, all under `assets/app-icon/`:

| File | Used for |
|---|---|
| `superimage.svg` | The master, and the scalable Linux icon. |
| `superimage-<size>.png` for 16, 24, 32, 48, 64, 128, 256, 512, 1024 | macOS `.icns` (16, 32, 64, 128, 256, 512, 1024), Linux hicolor icons (16 to 512), the AppImage icon (256). Square, RGBA. |
| `superimage.ico` | Windows exe icon (embedded by `build.rs` through winresource) and the Add/Remove Programs icon. Should hold 16, 24, 32, 48, 64 and 256 px images. |

Any tool that writes a multi-size `.ico` will do, e.g. `magick superimage-{16,24,32,48,64,256}.png superimage.ico`.

## Files

| Path | What |
|---|---|
| `.github/workflows/ci.yml` | `cargo xtask ci` on Linux, Windows and macOS for pushes to main and pull requests. |
| `.github/workflows/release.yml` | Builds, checks and publishes a release. |
| `.cargo/config.toml` | Static C runtime on Windows, so no VC++ redistributable is needed. |
| `apps/*/build.rs` | Exe icon and version resource on Windows. |
| `packaging/windows/superimage.wxs` | The MSI definition (WiX v4+ schema). Never change its `UpgradeCode`. |
| `packaging/windows/package.ps1` | MSI and portable zip from `target\release`. `pwsh packaging/windows/package.ps1 -Version 1.2.3` |
| `packaging/macos/Info.plist.in` | The app bundle's Info.plist; `@VERSION@` is filled in. |
| `packaging/macos/package.sh` | Universal binaries, `.icns`, `.app`, ad-hoc signature, DMG and CLI zip. |
| `packaging/linux/package.sh` | AppImage, tarball and `.deb` (cargo-deb, metadata in `apps/superimage/Cargo.toml`). |
| `packaging/linux/AppRun` | AppImage entry point: starts the app, or the CLI. |
| `packaging/linux/io.github.zcarecrow.superimage.desktop`, `….metainfo.xml` | Desktop entry and AppStream data. The id equals the app id and the Wayland app id. |

Local builds: each `package.sh`/`package.ps1` expects the release binaries to be built already and writes to `dist/` (ignored by git); intermediate files go to `target/packaging/`.
