---
name: rust-release-packaging
description: Package and release a Rust desktop app (egui/eframe or any GUI + CLI binary pair) for Windows, macOS and Linux with GitHub Actions - WiX MSI and portable zip, universal macOS .app in a DMG with ad-hoc signing, AppImage, .deb via cargo-deb and tar.gz, SHA256SUMS.txt and a GitHub Release from a pushed vX.Y.Z tag. Use it when setting up CI or release workflows, installers, app bundles, icons (.ico/.icns/hicolor), static CRT, exe VERSIONINFO, glibc baselines or self-update asset naming for a Rust app. Contains the action and tool versions current in Dec 2026 (with SHAs and checksums), the decisions and why, exact commands, a verified WiX .wxs, package scripts, workflow templates and the pitfalls hit while verifying them.
---

# Rust desktop release packaging (Dec 2026)

**Checked 2026-12-28:** CI and releases build with Rust 1.101.0; every action pin below is still the newest; WiX stays on 5.0.2
(6 and 7 need the maintenance-fee agreement). When no macOS runner is free, `gh run rerun <id> --failed` finishes a release;
`gh release download` can hang for ever, `curl -C - --speed-limit 1000 --speed-time 15` does not.

Templates in `templates/` (written for SuperImage Studio: binaries `superimage` + `superimage-cli`, app id `io.github.zcarecrow.superimage`; rename those strings, regenerate the WiX GUIDs, keep the structure). `scripts/png2ico.py` packs PNGs into a multi-size `.ico` with the Python standard library.

```text
.github/workflows/ci.yml        cargo xtask ci on ubuntu-24.04, windows-latest, macos-latest
.github/workflows/release.yml   tag v* -> version check -> windows | macos | linux x2 -> SHA256SUMS + gh release
.cargo/config.toml              +crt-static for *-pc-windows-msvc
apps/*/build.rs                 winresource: icon + VERSIONINFO
apps/*/Cargo.toml.additions     winresource build-dep, [package.metadata.deb]
packaging/windows/              superimage.wxs, package.ps1
packaging/macos/                Info.plist.in, package.sh
packaging/linux/                package.sh, AppRun, .desktop, .metainfo.xml
packaging/README.md             how to cut a release, what is signed, icon inputs
```

## Current versions (checked 2026-12-01 with `gh api repos/X/releases/latest`)

| Tool | Pin | Notes |
|---|---|---|
| actions/checkout | v7.0.1 (`3d3c42e5aac5ba805825da76410c181273ba90b1`) | node24 |
| actions/upload-artifact | v7.0.2 (`cf430e030ddbb5b0abf93d22962f4752f3646cd9`) | node24; v7 added `archive: false` for single files |
| actions/download-artifact | v8.0.2 (`9000827ccba6bdab643e8b6fd33ac0654aef8333`) | v8: digest mismatch is an error by default; non-zip artifacts are not unzipped |
| actions/cache | v6.1.0 (`55cc8345863c7cc4c66a329aec7e433d2d1c52a9`) | not needed when using rust-cache |
| Swatinem/rust-cache | v2.9.3 (`d1527c8f67ef9af357290475d4af4b0fab8f12e0`) | node24; caches `~/.cargo/bin` too |
| softprops/action-gh-release | v3.0.5 (`88b783939ccdbabad21b9a37510aed7fad5f2e60`) | node24; templates use `gh release create` instead |
| dtolnay/rust-toolchain | not used | rustup is on every hosted image; a branch-ref action is awkward to SHA-pin |
| Rust | 1.100.1 pinned via `RUST_TOOLCHAIN` | runner images ship 1.98.1; pinning keeps new clippy lints out of surprise CI failures |
| WiX Toolset | **7.0.1** (dotnet tool `wix`) | v7 needs an OSMF EULA gesture (below); 5.0.2 is the last MS-RL-only release |
| appimagetool | 1.9.1 (x86_64 `sha256:ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0`, aarch64 `sha256:f0837e7448a0c1e4e650a93bb3e85802546e60654ef287576f46c71c126a9158`) | `continuous` also exists (2026-11-06) but moves |
| AppImage type2 runtime | 20251108 (x86_64 `sha256:2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d`, aarch64 `sha256:00cbdfcf917cc6c0ff6d3347d59e0ca1f7f45a6df1a428a0d6d8a78664d87444`) | pass with `--runtime-file`, else appimagetool downloads `continuous` |
| cargo-deb | 3.8.0 | `cargo install cargo-deb --version 3.8.0 --locked` |
| winresource | 0.1.34 | `[build-dependencies] winresource = "0.1"` |
| actionlint | 1.7.12 | release zip for Windows works; shellcheck integration only if shellcheck is on PATH |

Asset digests come from the API: `gh api repos/AppImage/appimagetool/releases/tags/1.9.1 --jq '.assets[] | .name + " " + .digest'`. Commit SHA of a tag: `gh api repos/OWNER/REPO/commits/TAG --jq .sha`. All `actions/*` majors above run on node24; Node 20 was removed from hosted runners in Sept 2026, so older majors fail.

### Runners (actions/runner-images README, Dec 2026)

- `ubuntu-latest` = 26.04 (since Nov 2026). `ubuntu-24.04`, `ubuntu-24.04-arm`, `ubuntu-26.04-arm` exist; arm64 Linux runners are free for public repos.
- `ubuntu-22.04` / `ubuntu-22.04-arm`: **deprecated 2026-09-17, retired 2027-04-17**, brownouts (jobs fail) on 2027-03-23/30 and 04-06/13. Do not put them in new workflows; get the old glibc from a container instead.
- `macos-latest` = macOS 26 **arm64**. Intel: `macos-26-intel`, `macos-15-intel` (and `-large`). `macos-13`/`macos-14` are gone. A universal binary is cross-compiled on the arm64 runner; no Intel runner needed.
- `windows-latest` = Server 2025 with Visual Studio 2027 (VS 2026 labels deprecated from 2026-12-01). Has rustup, MSVC, the Windows SDK (`rc.exe`), .NET SDKs, pwsh, `gh`.

## Decisions

- **One version source**: `[workspace.package] version`. The release workflow reads it with `python3 -c 'import tomllib…'` and fails if the tag is not `v<version>`. Pre-release = hyphen in the version → `gh release create --prerelease --latest=false`, so `releases/latest` (what a self-updater reads) skips it.
- **`gh release create` over softprops/action-gh-release**: the only job with `contents: write` then runs no third-party code. Everything else has `contents: read`.
- **Static CRT in `.cargo/config.toml`**, not `RUSTFLAGS`: `RUSTFLAGS` *replaces* `target.<triple>.rustflags`, and rust-cache keys on `RUST*` env vars, so one config file keeps local, CI and release builds identical.
- **Per-user MSI** (`Scope="perUser"`, `%LOCALAPPDATA%\Programs\<App>`): no UAC, so the app can run the next MSI itself. PATH entry goes to HKCU. Per-machine is the alternative (`Scope="perMachine"`, `ProgramFiles64Folder`, `System="yes"` on `Environment`, file KeyPaths, no HKCU tricks), at the cost of a UAC prompt per update.
- **WixUI_Minimal's single page, with a desktop-shortcut checkbox.** The template defines its own `<UI>` (WixUI_Minimal of v5 copied) whose first page is WelcomeEulaDlg plus a "Create a desktop shortcut" checkbox bound to the public property `DESKTOPSHORTCUT`; the shortcut is its own component in `DesktopFolder` with `Condition="DESKTOPSHORTCUT = 1"`. Ticked on a first install, remembered on upgrades (see the WiX notes). The licence comes as RTF generated from `LICENSE` by `package.ps1`, paragraphs reflowed (a GPL text hard-wrapped at 70 columns breaks mid-line in the 226-unit box), in Segoe UI 8 pt.
- **Linux release built in `container: ubuntu:22.04`** on `ubuntu-24.04` / `ubuntu-24.04-arm`: glibc 2.35 baseline (Ubuntu 22.04+, Debian 12+) independent of runner retirements. Needs rustup installed in the container (`curl … sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain $V`, then `$HOME/.cargo/bin` into `$GITHUB_PATH`).
- **cargo-deb** for the .deb (control file, md5sums, `$auto` deps), **appimagetool** directly for the AppImage (linuxdeploy adds nothing when every native lib is dlopened from the host).
- **macOS app hand-built**: lipo, `.app` tree, `iconutil`, ad-hoc `codesign`, `hdiutil create`. No cargo-bundle. `hdiutil makehybrid` is for ISO/hybrid images; a UDZO DMG is what users expect.
- **Ship the CLI inside the `.app`** (`Contents/MacOS/<cli>`) as well as in its own zip: one update replaces both, and MCP clients can point at a stable path.

## Linux system packages: determine them, do not copy egui's list

egui's README lists `libxkbcommon-dev libgtk-3-dev libssl-dev …`; most is stale for current crates. Resolve the real graph for the target and look for native-linking crates:

```sh
cargo metadata --format-version 1 --filter-platform x86_64-unknown-linux-gnu > meta.json
# then list packages with a `links` key or a -sys name that are reachable as normal/build deps
```

Result for eframe 0.37 (`glow, wayland, x11, clipboard, accesskit`), rfd 0.17 (default `xdg-portal`), arboard 3.7, keyring 4.2 (default `v1` = zbus Secret Service), notify-rust 4.19 (default `z` = zbus), ureq 3.5 (default rustls + ring), rusqlite 0.43 `bundled`, image 0.25, resvg 0.50: only `cc` (SQLite, ring) and `wayland-sys` with **`dlopen`**. x11rb uses `dl-libxcb`, glutin uses libloading, xkbcommon-dl dlopens. So:

- **Build**: a C compiler (`build-essential`; preinstalled on hosted runners) and nothing else. No GTK, no libdbus-dev, no libssl-dev, no libxkbcommon-dev.
- Add `libgtk-3-dev` only for rfd's `gtk3` feature; `libdbus-1-dev` only for keyring's `dbus-secret-service-keyring-store` or notify-rust's `d` feature.
- **Runtime** (dlopened, so `dpkg-shlibdeps`/cargo-deb `$auto` cannot see them; list them in `depends`): `libgl1, libegl1, libx11-6, libx11-xcb1, libxcb1, libxcursor1, libxi6, libxrandr2, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, libwayland-cursor0, libwayland-egl1, libdbus-1-3`. Recommends `xdg-desktop-portal, zenity` (rfd portal + fallback), suggests `gnome-keyring | kwalletmanager`.

## Commands

Windows (from repo root, after `cargo build --release --locked -p app -p app-cli`):

```powershell
dotnet tool install --global wix --version 7.0.1   # CI; locally: --tool-path <dir>
wix eula accept wix7                               # ONLY if the owner accepts the OSMF EULA
pwsh packaging/windows/package.ps1 -Version 1.2.3  # zip, License.rtf, extension add, build, ICE validate
```

Inside `package.ps1`: `wix extension add WixToolset.UI.wixext/<same version as wix>` (no `-g`: cached in `.wix\extensions` of the current dir, so it runs from `target\packaging\windows`), then
`wix build -arch x64 -ext WixToolset.UI.wixext -d Version=1.2.3 -d BinDir=… -d IconFile=… -d LicenseRtf=… -pdbtype none -o x.msi superimage.wxs` and `wix msi validate x.msi`.

.wxs essentials (namespace `http://wixtoolset.org/schemas/v4/wxs` for v4–v7, UI `http://wixtoolset.org/schemas/v4/wxs/ui` only for `ui:WixUI`): `<Package Scope="perUser" UpgradeCode="fixed GUID" Version="$(var.Version)">`, `<MajorUpgrade AllowSameVersionUpgrades="yes" DowngradeErrorMessage="…">`, `<MediaTemplate EmbedCab="yes"/>`, `<Icon>` + `ARPPRODUCTICON`, `<StandardDirectory Id="LocalAppDataFolder"><Directory Name="Programs"><Directory Id="INSTALLFOLDER">`, per component an HKCU `RegistryValue KeyPath="yes"` + `RemoveFolder`, `<Environment Name="PATH" Value="[INSTALLFOLDER]" Action="set" Part="last" System="no"/>`, `<Shortcut Directory="ProgramMenuFolder" Target="[#FileId]">` with `<ShortcutProperty Key="System.AppUserModel.ID" Value="<app id>"/>` (toasts), an own `<UI>` copied from WixUI_Minimal with the shortcut page + `<UIRef Id="WixUI_Common"/>` (plain `<ui:WixUI Id="WixUI_Minimal"/>` + `<WixVariable Id="WixUILicenseRtf" Value="…"/>` when no control is added), and the optional desktop shortcut component.

Exe resources, `build.rs` (needs `rc.exe`; MinGW `windres` when cross-compiling):

```rust
fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=../../assets/app-icon/app.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") { return Ok(()); } // not cfg!(windows): that is the host
    let mut res = winresource::WindowsResource::new();
    res.set_icon("../../assets/app-icon/app.ico").set("ProductName", "App").set("FileDescription", "App");
    res.compile()?; // FileVersion/ProductVersion default to CARGO_PKG_VERSION
    Ok(())
}
```

`.cargo/config.toml`: `[target.x86_64-pc-windows-msvc] rustflags = ["-C", "target-feature=+crt-static"]` (same for aarch64). Check with `dumpbin /dependents app.exe`: no `VCRUNTIME140.dll`, no `api-ms-win-crt-*`.

macOS (on the arm64 runner):

```sh
export MACOSX_DEPLOYMENT_TARGET=11.0       # = LSMinimumSystemVersion; x86_64 would default to 10.12
rustup toolchain install "$V" --profile minimal --target aarch64-apple-darwin,x86_64-apple-darwin
for t in aarch64-apple-darwin x86_64-apple-darwin; do cargo build --release --locked --target $t -p app -p app-cli; done
lipo -create -output u/app target/{aarch64,x86_64}-apple-darwin/release/app && lipo u/app -verify_arch arm64 x86_64
# iconset names: icon_{16,32,128,256,512}x{same}.png and @2x = the 2N px PNG (needs 16..1024)
iconutil -c icns -o app.icns app.iconset
codesign --force --timestamp=none --sign - "App.app/Contents/MacOS/app-cli"   # nested code first
codesign --force --timestamp=none --sign - "App.app"                          # then the bundle, no --deep
codesign --verify --strict --verbose=2 "App.app"
ln -s /Applications dmg/Applications
hdiutil create -volname "App" -srcfolder dmg -fs HFS+ -format UDZO -ov app.dmg   # retry: "Resource busy" on CI
ditto -c -k --keepParent app-cli-dir app-cli.zip
```

Info.plist keys: `CFBundleExecutable, CFBundleIdentifier, CFBundleName, CFBundleDisplayName, CFBundlePackageType=APPL, CFBundleShortVersionString, CFBundleVersion` (digits and dots only: strip `-rc.1`), `CFBundleIconFile, LSMinimumSystemVersion=11.0, NSHighResolutionCapable=true, NSRequiresAquaSystemAppearance=false` (follow dark mode), `NSSupportsAutomaticGraphicsSwitching=true` (an OpenGL/glow app otherwise forces the discrete GPU on dual-GPU Intel Macs), `LSApplicationCategoryType`. Lint with `plutil -lint`.

Linux (in the ubuntu:22.04 container):

```sh
apt-get install -y --no-install-recommends build-essential pkg-config ca-certificates curl git file xz-utils dpkg-dev desktop-file-utils appstream
curl -fsSLo appimagetool.AppImage https://github.com/AppImage/appimagetool/releases/download/1.9.1/appimagetool-x86_64.AppImage
curl -fsSLo runtime https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64
echo "<sha>  appimagetool.AppImage" | sha256sum -c -
./appimagetool.AppImage --appimage-extract      # no FUSE in containers; use squashfs-root/AppRun
ARCH=x86_64 squashfs-root/AppRun --no-appstream --runtime-file runtime AppDir out.AppImage
cargo deb -p app --no-build --output dist/app_1.2.3_amd64.deb
out.AppImage --appimage-extract-and-run --version   # smoke test without FUSE
```

AppDir: `AppRun` (script or symlink), `<id>.desktop` and `<id>.png` (the desktop file's `Icon=`) at the root, the FHS tree under `usr/`. Desktop file needs `Categories=`.

Release job: `actions/download-artifact` with `merge-multiple: true` into `dist/`, then `sha256sum -- * > "$RUNNER_TEMP/SHA256SUMS.txt"` (outside `dist`, then move in), then
`gh release create "$TAG" dist/* --repo "$GITHUB_REPOSITORY" --verify-tag --title … --notes … --generate-notes --latest` (or `--prerelease --latest=false`).

Lint workflows: `actionlint .github/workflows/*.yml` (install shellcheck too, or the `run:` scripts go unchecked).

## Pitfalls (all real, most hit while verifying)

Repository
- **Scripts committed from Windows lose the executable bit** (mode 100644), and the macOS and Linux jobs then stop with `packaging/…/package.sh: Permission denied` (exit 126). After adding the templates run `git ls-files -- "*.sh" | xargs git update-index --chmod=+x` (PowerShell: `git ls-files -- "*.sh" | % { git update-index --chmod=+x -- $_ }`) and check with `git ls-files -s -- "*.sh"` (100755). Hit in the first dry run of SuperImage Studio, 2026-12-01.

WiX / MSI
- **WiX v7 refuses every command, even `wix build --help` and `wix extension add`, with `WIX7015` until the OSMF EULA is accepted** (`wix eula accept wix7` per user+machine, or `-acceptEula wix7` per call; MSBuild `<AcceptEula>wix7</AcceptEula>`). The fee applies above US$10k/year revenue from projects using WiX. This is the project owner's decision: never accept it for them; the template leaves `WIX_EULA: ""` so the job stops with an explanation. `wix --version` works without it. WiX 5.0.2 builds the same .wxs with no EULA.
- `WIX0230`: a component with a file **and** a registry KeyPath cannot get an auto GUID. Per-user components need exactly that (ICE38: HKCU KeyPath), so give them fixed `Guid="…"` and keep each GUID as long as the component keeps its KeyPath.
- `WIX0091` duplicate `ARPNOMODIFY`: WixUI_Minimal already defines it.
- **Adding a control to a WixUI page**: built-in dialogs cannot be changed, and `<ui:WixUI Id="WixUI_Minimal"/>` always brings WelcomeEulaDlg. Copy the UI set's source from `wixtoolset/wix` at the tag you build with (`src/ext/UI/wixlib/WixUI_Minimal.wxs`, `WelcomeEulaDlg.wxs`) into your own `<UI Id="…">` plus `<UIRef Id="WixUI_Common"/>`, rename the dialog, drop `ui:WixUI` and `WixUILicenseRtf` (use `<Text SourceFile="$(var.LicenseRtf)"/>`). Keep the control name `LicenseText`: the Print button's `WixUIPrintEula_X64` action prints the control of that name. Keep `override` on the `WelcomeDlg` Show row.
- **An optional shortcut, remembered**: a checkbox sets its property to `CheckBoxValue` or deletes it, so the default must come from somewhere. `RegistrySearch` the old install's markers (`InstallDir`, and `DesktopShortcut` = the shortcut component's own HKCU KeyPath) into `PREVIOUS…` properties, then `<SetProperty Id="DESKTOPSHORTCUT" Value="1" After="AppSearch" Sequence="first" Condition="NOT DESKTOPSHORTCUT AND (NOT PREVIOUSINSTALLDIR OR PREVIOUSDESKTOPSHORTCUT)"/>`. AppSearch runs before `RemoveExistingProducts`, so the old values are still there. `Sequence="first"` makes it run once, in the UI sequence when there is one: an unticked box stays unticked in the execute sequence. Mark the property `Secure="yes"`.
- A shortcut in another component than its target file: `Target="[INSTALLFOLDER]app.exe"` (a path), not `[#FileId]`, avoids ICE69 and still takes the exe's icon.
- Expected warnings with this design: ICE61 (from `AllowSameVersionUpgrades`), ICE91 (per-user directory). ICE69 appears if the shortcut lives in another component than its target file: put the `Shortcut` (with `Directory="ProgramMenuFolder"`) in the exe's component. ICE64: `RemoveFolder` for every per-user directory you create.
- MSI ProductVersion is `major.minor.build` ≤ `255.255.65535`; only these three fields count for upgrades and a pre-release suffix cannot be expressed. Strip it, and allow same-version upgrades so `1.3.0-rc.1 → 1.3.0` replaces instead of installing twice.
- File-version rules: with `MajorUpgrade` scheduled `afterInstallValidate` (default) the old product is removed first, so a rebuilt exe with an equal or lower `FileVersion` is still replaced. With `afterInstallExecute` it would not be, and unversioned files (no VERSIONINFO) are compared by date/hash. winresource gives every exe a FileVersion from the crate version, which avoids the question.
- `UpgradeCode` never changes; `ProductCode` is generated per build (omit it).
- The UI extension version must equal the `wix` version (`WixToolset.UI.wixext/7.0.1`). `wix extension add -g` writes to the user profile; without `-g` it caches in `.wix/` of the current directory.
- **Driving the MSI UI in a test**: Windows Installer's controls are Win32 `Button`s that UI Automation lists as `Pane` with no Invoke/Toggle pattern. Find them through UIA by name, then use their `NativeWindowHandle`: `SendMessage(BM_GETCHECK)` reads a checkbox, `PostMessage(BM_CLICK)` clicks (posted: a click that opens the cancel prompt would block `SendMessage` until it closes). The cancel prompt is a second top-level window with the same title. `msiexec /i x.msi /l*v log` (UTF-16 log) shows each property change and component decision.
- `ShortcutProperty System.AppUserModel.ID` must equal the AUMID the app passes to its toast library, or Windows shows notifications under the wrong name or not at all.
- PowerShell: a wrapper function with `[Parameter()]` attributes is an advanced function and steals `-o` (`-OutVariable`) from `wix build`; use a plain function with `$args`. `"\u$code?"` reads a variable named `code?` in PowerShell 7: use `'\u{0}?' -f $code`.
- `windows_subsystem = "windows"` exes have no console: `app.exe --version` prints nothing in an interactive console and PowerShell does not wait for it. Smoke-test the CLI exe.
- Test an MSI by installing it on the throwaway runner (`msiexec /i … /qn /l*v log`, check files + `[Environment]::GetEnvironmentVariable('PATH','User')`, `msiexec /x … /qn`), never on a developer machine.

macOS
- Unsigned arm64 code does not run at all ("damaged"): ad-hoc sign every Mach-O, nested code first, bundle last. `--deep` is deprecated for signing.
- Ad-hoc signed, not notarised: a browser download is quarantined; macOS 15+ removed the Control-click > Open bypass, users go to *System Settings > Privacy & Security > Open Anyway* or run `xattr -dr com.apple.quarantine "/Applications/App.app"`. Same for a CLI from a zip. Files the app downloads itself (ureq) carry no quarantine.
- A quarantined app started from the DMG or ~/Downloads runs translocated (random read-only path): a self-updater must not try to replace itself there.
- Without `MACOSX_DEPLOYMENT_TARGET` the x86_64 slice targets 10.12 and arm64 11.0; set 11.0 to match `LSMinimumSystemVersion`. `x86_64-apple-darwin` is Tier 2 now; cross-compiling it on the arm64 runner works with plain rustup.
- `hdiutil create` intermittently fails with "Resource busy" on hosted runners: retry with a delay.

Linux
- The glibc baseline is the build machine's. Build in `ubuntu:22.04` (2.35); building on `ubuntu-latest` (26.04) would produce binaries that fail on 22.04/24.04 with `GLIBC_2.xx not found`.
- AppImages need FUSE to mount; containers have none. Unpack tools with `--appimage-extract`, run results with `--appimage-extract-and-run`. Type2 static-runtime AppImages need only `fusermount`/`fusermount3` on user systems, not libfuse2.
- appimagetool 1.9.1: dies without `file` and `desktop-file-validate`; needs `ARCH` when the AppDir has no `.so` files; only recognises AppStream data named `usr/share/metainfo/<id>.appdata.xml` (the modern `.metainfo.xml` is ignored, so validate it yourself with `appstreamcli validate --no-net` and pass `--no-appstream`); downloads the latest runtime unless `--runtime-file` is given.
- cargo-deb: asset sources starting exactly with `target/release/` are mapped to the real target dir (cross, profiles, `CARGO_TARGET_DIR`); every other path is relative to the **package's** `Cargo.toml`, so workspace files are `../../…`. Default file name `name_version-1_arch.deb`; `revision = ""` drops the `-1`. A semver pre-release `1.3.0-rc.1` becomes Debian `1.3.0~rc.1`. `--no-build` when the workspace is already built (binaries of other packages are fine as assets). `$auto` sees only ELF `NEEDED` libs.
- AppStream XML: comments may not contain `--`, so no CLI flags in comments.
- A .deb install must not self-update (dpkg owns `/usr/bin`); an AppImage replaces the file in `$APPIMAGE`; a tarball install replaces its own binaries.

Workflows
- `RUSTFLAGS` anywhere silently drops `.cargo/config.toml` target rustflags (crt-static).
- Write `shell: bash` (or `defaults.run.shell: bash`) explicitly: only then does GitHub run `bash -eo pipefail`; the implicit default is `bash -e` without pipefail (or `sh -e` where bash is missing), so `curl … | sh` failures can pass.
- Container jobs: `HOME` is `/github/home`, rustup is absent, and without `git` in the image checkout falls back to a REST API tarball.
- `upload-artifact` with `if-no-files-found: error`, so a packaging step that silently made nothing fails the run.
- `--locked` on every release build: adding a build-dependency (winresource) changes `Cargo.lock`; commit it.
- GitHub release asset names: stick to `[A-Za-z0-9._-]`; other characters get rewritten and an updater matching by name breaks.

## Verified on

Windows 11 (10.0.26300), Rust 1.100.1, .NET SDK 10.0.404, 2026-12-01:
- WiX 7.0.1 installed as a dotnet tool into a scratch `--tool-path`; confirmed that every command except `--version`/`--help` stops with WIX7015 without the EULA (the EULA was **not** accepted). The `.wxs` and `package.ps1` were built end to end with **WiX 5.0.2** (same v4 schema): MSI built and passed `wix msi validate` with only ICE61/ICE91 warnings; decompiled tables checked (perUser, WordCount 10 = no elevation, HKCU KeyPaths, PATH `Environment` row, Start Menu shortcut with AUMID, Template `x64;1033`). Later (same day) the MSI with the desktop-shortcut page was installed through its UI on Windows 11 Pro and checked: page layout (screenshot), checkbox ticked by default, files, Start Menu and desktop shortcuts with the AUMID, HKCU markers, PATH entry; a cancelled run left nothing (exit 1602).
- Dummy workspace with the two-binary layout + clap derive + rusqlite `bundled` + ureq/ring, built with the `.cargo/config.toml` crt-static flag and the winresource `build.rs`: `dumpbin /dependents` shows only system DLLs (no VCRUNTIME/UCRT), VERSIONINFO and icon present, GUI subsystem 2; `cargo fmt --check` (max_width 150) and `cargo clippy -D warnings` clean.
- `cargo metadata --filter-platform` for x86_64/aarch64 Linux, aarch64 macOS and x86_64 Windows: the native-dependency findings above.
- actionlint 1.7.12: both workflows clean (without shellcheck). `bash -n` on all shell scripts; Linux `package.sh` dry-run in Git Bash with stub tools (AppDir and tarball layout, argument passing); plist parsed with `plistlib`, metainfo and .desktop parsed with Python.
- `png2ico.py` produced an .ico that rc.exe embedded and Windows extracted.

Only CI can prove: WiX 7 builds (after the owner accepts the EULA) and the MSI install/uninstall smoke test; everything macOS (lipo, iconutil, codesign, hdiutil, Gatekeeper behaviour); everything that runs on Linux (container build, cargo-deb output and `$auto` deps, appimagetool 1.9.1 with the pinned runtime, `appstreamcli` verdict on Ubuntu 22.04's AppStream 0.15, AppImage `--cli` dispatch); `gh release create`; container jobs on `ubuntu-24.04-arm`.
