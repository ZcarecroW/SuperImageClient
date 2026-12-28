---
name: rust-desktop-integrations
description: Use when a Rust desktop app (egui/eframe 0.37 and 0.38, edition 2024, Windows + macOS + Linux X11/Wayland, GPL-compatible deps) must store an API key or other secret in the OS keychain (keyring 4.2 = keyring-core 1.x + one credential-store crate per OS, with Linux headless fallback and an in-memory mock for tests), show a desktop notification (notify-rust 4.19, Windows AppUserModelID), copy/paste text or RGBA images (arboard 3.7, Wayland data-control, egui copy_image/PasteImage), open native file dialogs (rfd 0.18, sync/async, threading rules, Linux portal vs GTK), rasterise Nucleo-style SVG icons to exact pixel sizes for egui textures (resvg/usvg 0.50 + tiny-skia 0.12, currentColor, CSS var() pitfall), open URLs/files/folders or reveal a file (open 5.4), get per-OS config/data/cache dirs (directories 6) or find an executable such as claude / claude.exe / claude.cmd (which 8). Contains verified Cargo.toml lines per target with reasons and licences, compiled code, measured timings, per-OS caveats and what changed since older versions of these crates.
---

# Rust desktop integrations (keyring 4 · notify-rust 4.19 · arboard 3.7 · rfd 0.18 · resvg 0.50 · open 5.4 · directories 6 · which 8)

**In use since 2026-12-28** (what changed against the text below):
- **resvg/usvg 0.51**: `usvg::Tree::from_str(&svg, &Options::default(), &Resolvers::default())` takes the resolvers apart.
- **jiff 1.1.1** instead of chrono (RUSTSEC-2026-0543, unmaintained).
- **zbus 6.9** (RUSTSEC-2026-0724) with `zbus-secret-service-keyring-store` 2.0; **drag 2.2**.
- **trash 5.4.2** is its last release (unmaintained, no known hole). The successor `trash2` was two days old on 2026-12-28:
  look again before the next release.

**Verified on 2026-12-01:** rustc/cargo 1.100.1, edition 2024, Windows 11 Pro 10.0.26300 x64 (`x86_64-pc-windows-msvc`):
every snippet below compiled, `cargo clippy --all-targets -- -D warnings` clean, unit tests pass, and the Windows
behaviour marked **[ran]** was executed on that machine. `cargo check` + `cargo clippy -D warnings` also pass for
`x86_64-unknown-linux-gnu` and `aarch64-apple-darwin` (macOS **without notify-rust**: its `mac-notification-sys`
build script needs Apple clang + SDK, absent on Windows). All ```rust blocks of this file were extracted verbatim
into a crate and pass clippy `-D warnings` on those targets (with egui 0.37; on 0.38 `ColorImage`'s fields are private, so §5 uses `pixels()`); the eframe 0.37 glue in §10 is clippy-clean for Windows
and `x86_64-unknown-linux-gnu` (eframe default features, no pkg-config needed). Linux and macOS *runtime* behaviour
is from reading the crates' source, not executed — marked **[source]**.

Your training data predates these versions. Do not "fix" code back to keyring 2/3, resvg ≤0.41, rfd ≤0.16 or
eframe `App::update` APIs.

---

## 1. Cargo.toml (copy as is)

```toml
[dependencies]
# Secrets: keyring 4 is only a v1-compat wrapper; the API lives in keyring-core, stores are separate crates.
keyring-core = "1.1"                     # MIT OR Apache-2.0. Entry API, Error, mock (in-memory) store - no feature needed
notify-rust = "4.19"                     # MIT OR Apache-2.0. default feature "z" = pure-Rust zbus 6 on Linux/BSD
arboard = { version = "3.7", features = ["wayland-data-control"] }  # MIT OR Apache-2.0. default "image-data"; feature = native Wayland clipboard
rfd = "0.18"                             # MIT. default ["xdg-portal", "wayland"]; MSRV 1.92
resvg = { version = "0.50", default-features = false }  # Apache-2.0 OR MIT. re-exports usvg + tiny_skia; no text/fonts/svgz/raster images needed for icons
open = { version = "5.4", features = ["shellexecute-on-windows"] }  # MIT. ShellExecuteExW instead of powershell.exe for that_detached on Windows
directories = "6"                        # MIT OR Apache-2.0 (pulls dirs-sys -> option-ext, MPL-2.0)
which = "8"                              # MIT. default feature "real-sys" provides the free functions
pollster = "1"                           # Apache-2.0/MIT. block_on for rfd::AsyncFileDialog on a worker thread (same major as rfd's)

[target.'cfg(windows)'.dependencies]
windows-native-keyring-store = "1.1"     # MIT OR Apache-2.0. Windows Credential Manager (generic credentials)

[target.'cfg(target_os = "macos")'.dependencies]
apple-native-keyring-store = { version = "1.0", features = ["keychain"] }  # MIT OR Apache-2.0. login keychain; "protected" = Data Protection keychain (needs provisioning profile)

[target.'cfg(target_os = "linux")'.dependencies]
zbus-secret-service-keyring-store = { version = "1.0", features = ["crypto-rust"] }  # MIT OR Apache-2.0. Secret Service over pure-Rust zbus 5, Rust crypto (no OpenSSL)
linux-keyutils-keyring-store = "1.0"     # MIT OR Apache-2.0. kernel keyring fallback for headless boxes (lost on reboot)
```

Only if you do **not** build through eframe/winit on Linux: rfd's default `wayland` feature makes
`wayland-sys` link `libwayland-client` via pkg-config (build needs `libwayland-dev pkg-config`, and cross
`cargo check` from Windows fails in `wayland-sys` build.rs). eframe 0.37's default features already enable
`wayland-sys/dlopen` (via winit `wayland-dlopen`), so inside the app nothing is needed. Stand-alone fix:

```toml
[target.'cfg(target_os = "linux")'.dependencies]
wayland-backend = { version = "0.3", features = ["dlopen"] }   # MIT
```

Simplest-possible alternative for secrets (no fallback control): `keyring = "4.2"` (default feature `v1`) — see §2.6.

### Licences (all GPL-3.0-or-later compatible)

| crate | licence |
|---|---|
| keyring 4.2.0, keyring-core 1.1.0, windows-native-keyring-store 1.1.0, apple-native-keyring-store 1.0.3, zbus-secret-service-keyring-store 1.0.1, linux-keyutils-keyring-store 1.0.0 | MIT OR Apache-2.0 |
| notify-rust 4.19.0, arboard 3.7.0, directories 6.0.0 | MIT OR Apache-2.0 |
| rfd 0.18.0, open 5.4.5, which 8.0.6 | MIT |
| resvg 0.50.0, usvg 0.50.0 | Apache-2.0 OR MIT |
| tiny-skia 0.12.0 | BSD-3-Clause |
| transitive, all three targets (cargo metadata) | MIT/Apache/Zlib/BSD/ISC/Unicode-3.0, BSL-1.0 (clipboard-win, Windows), MPL-2.0 (option-ext), self_cell "Apache-2.0 OR GPL-2.0-only" (take Apache) — no GPL-incompatible licence found |

Linux build note: notify-rust 4.19 uses **zbus 6**, zbus-secret-service-keyring-store uses **zbus 5** → both compile
on Linux (bigger build, no conflict).

---

## 2. Secrets in the OS keychain — keyring 4.2 / keyring-core 1.1

### 2.1 What v4 actually is [source]
- `keyring` 4.x has two features: `v1` (default: the old `Entry::new / set_password / get_password /
  delete_credential` API, store picked by the crate: Windows Credential Manager, macOS login keychain, Linux/BSD
  **zbus Secret Service only** — no keyutils fallback) and `cli` (sample code that links every store; don't use in apps).
- The real API is **`keyring-core`** (`Entry`, `Error`, `set_default_store`, `mock` store). Each backend is its own crate
  exposing `Store::new() -> keyring_core::Result<Arc<Store>>` (+ `new_with_configuration(&HashMap<&str,&str>)`).
  The keyring maintainer recommends apps depend on keyring-core + the stores they want — needed for a Linux fallback.
- Store choice is **runtime**: `keyring_core::set_default_store(store)` (global, call once at startup before
  `Entry::new`) or, better for tests, `Entry::new_in_store(&store, service, user)`.

### 2.2 Compiled facade with per-OS store and fallback [ran on Windows]

```rust
use std::sync::Arc;
use keyring_core::{CredentialStore, Entry, Error};

#[allow(dead_code)] // each OS constructs only its own variants
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretBackend { WindowsCredentialManager, MacKeychain, LinuxSecretService, LinuxKeyutils, InMemory }

impl SecretBackend {
    /// `true` if a stored secret survives an app restart and a reboot.
    pub fn is_persistent(self) -> bool { !matches!(self, Self::LinuxKeyutils | Self::InMemory) }
}

#[derive(Clone)]
pub struct SecretStore { store: Arc<CredentialStore>, backend: SecretBackend, service: String }

impl SecretStore {
    /// Native store; Linux without Secret Service -> keyutils; anything else failing -> in-memory.
    pub fn open_native(service: &str) -> Self {
        match native_store() {
            Ok((store, backend)) => Self { store, backend, service: service.to_owned() },
            Err(err) => {
                eprintln!("no OS credential store ({err}); secrets stay in memory only");
                Self::in_memory(service)
            }
        }
    }
    /// Process-local store (tests, or last-resort fallback). Entries with the same (service, user) share data.
    pub fn in_memory(service: &str) -> Self {
        let store: Arc<CredentialStore> = keyring_core::mock::Store::new().expect("mock store never fails");
        Self { store, backend: SecretBackend::InMemory, service: service.to_owned() }
    }
    pub fn backend(&self) -> SecretBackend { self.backend }
    fn entry(&self, user: &str) -> keyring_core::Result<Entry> { Entry::new_in_store(&self.store, &self.service, user) }

    /// `Ok(None)` if nothing is stored.
    pub fn get(&self, user: &str) -> keyring_core::Result<Option<String>> {
        match self.entry(user)?.get_password() {
            Ok(secret) => Ok(Some(secret)),
            Err(Error::NoEntry) => Ok(None),
            Err(err) => Err(err),
        }
    }
    /// Creates or overwrites.
    pub fn set(&self, user: &str, secret: &str) -> keyring_core::Result<()> { self.entry(user)?.set_password(secret) }
    /// `Ok(false)` if there was nothing to delete.
    pub fn delete(&self, user: &str) -> keyring_core::Result<bool> {
        match self.entry(user)?.delete_credential() {
            Ok(()) => Ok(true),
            Err(Error::NoEntry) => Ok(false),
            Err(err) => Err(err),
        }
    }
    /// Optional: make plain `keyring_core::Entry::new(service, user)` work process-wide.
    pub fn install_as_default(&self) { keyring_core::set_default_store(self.store.clone()); }
}

type NativeStore = (Arc<CredentialStore>, SecretBackend);

#[cfg(target_os = "windows")]
fn native_store() -> keyring_core::Result<NativeStore> {
    // Credential Manager generic credential, target name "{user}.{service}" (same as keyring 2/3).
    let store: Arc<CredentialStore> = windows_native_keyring_store::Store::new()?;
    Ok((store, SecretBackend::WindowsCredentialManager))
}

#[cfg(target_os = "macos")]
fn native_store() -> keyring_core::Result<NativeStore> {
    // Generic password in the login keychain: service attr = service, account attr = user.
    let store: Arc<CredentialStore> = apple_native_keyring_store::keychain::Store::new()?;
    Ok((store, SecretBackend::MacKeychain))
}

#[cfg(target_os = "linux")]
fn native_store() -> keyring_core::Result<NativeStore> {
    // Store::new() connects to org.freedesktop.secrets immediately: no session bus / no
    // gnome-keyring or KWallet fails HERE (Error::PlatformFailure), not on first use.
    match zbus_secret_service_keyring_store::Store::new() {
        Ok(store) => {
            let store: Arc<CredentialStore> = store;
            Ok((store, SecretBackend::LinuxSecretService))
        }
        Err(ss_err) => {
            eprintln!("Secret Service unavailable ({ss_err}); using kernel keyutils");
            let store: Arc<CredentialStore> = linux_keyutils_keyring_store::Store::new()?;
            Ok((store, SecretBackend::LinuxKeyutils))
        }
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
fn native_store() -> keyring_core::Result<NativeStore> {
    Err(Error::NotSupportedByStore("no native store wired up for this OS".into()))
}
```

Usage: `let secrets = SecretStore::open_native("superimage"); secrets.set("openai-api-key", &key)?;`
If `!secrets.backend().is_persistent()`, tell the user the key will not be remembered (or ask each session).

Measured on Windows [ran] with service `superimage-skill-test`, user `api-key`: get before set → `None`; set →
read back equal; overwrite OK; delete → `true`; delete again → `false`; get → `None`; `cmdkey /list` showed
`Target: LegacyGeneric:target=api-key.superimage-skill-test, Type: Generic, User: api-key` while stored and nothing
after deletion. `Entry::new(..)` before any default store → `Err(NoDefaultStore)`; after `install_as_default()` → works.

### 2.3 Errors (`keyring_core::Error`, `#[non_exhaustive]` — always add a `_` arm)

| variant | when |
|---|---|
| `NoEntry` | nothing stored (get/delete). Display: "No matching credential found" [ran] |
| `NoDefaultStore` | `Entry::new` / `Entry::search` before `set_default_store` [ran] |
| `NoStorageAccess(Box<dyn Error+Send+Sync>)` | store locked / access denied (Secret Service locked/prompt dismissed; macOS errSecAuthFailed etc.) |
| `PlatformFailure(..)` | OS API failure, e.g. no D-Bus/Secret Service on Linux |
| `BadEncoding(Vec<u8>)` | `get_password` on non-UTF-8 data (use `get_secret`) |
| `TooLong(attr, limit)` | Windows: secret blob > 2560 bytes; `set_password` stores **UTF-16**, so ≤ 1280 UTF-16 units |
| `Invalid(param, reason)` | bad service/user/modifier (macOS: service and user must be non-empty) |
| `Ambiguous(Vec<Entry>)` | several matching items (Secret Service items created by other apps) |
| `NotSupportedByStore(String)` | operation/config not supported (e.g. modifiers on the mock store) |
| `BadDataFormat`, `BadStoreFormat` | store-specific corruption |

Binary secrets: `set_secret(&[u8])` / `get_secret()`. KDE Wallet's Secret Service only stores UTF-8 — keep API keys as strings.

### 2.4 Per-OS behaviour [source unless marked]
- **Windows**: `windows_native_keyring_store::Store::new()` defaults: prefix "", divider ".", suffix "" →
  target `"{user}.{service}"` [ran]. Persistence `Enterprise` by default (roams with a domain roaming profile); per entry
  `Entry::new_in_store_with_modifiers(&store, svc, user, &HashMap::from([("persistence", "Local")]))`. The crate docs warn that
  touching the *same* entry from several threads concurrently is not reliably ordered — use one thread or a mutex.
- **macOS**: legacy login keychain item, visible in Keychain Access → Passwords. Unsigned/ad-hoc-signed dev builds
  may get an "allow access" prompt after each rebuild (the item ACL is bound to the binary's code signature).
  `protected` feature = Data Protection keychain, only for sandboxed apps with a provisioning profile.
- **Linux Secret Service** (GNOME Keyring, KWallet ≥ Plasma 5.97 / 6, KeePassXC): item in the default ("login")
  collection, label `keyring:{user}@{service}`, attributes `service`, `username`. Locked collection → unlock prompt;
  headless → `NoStorageAccess`. WSL has no default collection (needs a `target` modifier).
- **Linux without Secret Service** (headless CI, minimal WMs): `Store::new()` fails → fall back to
  `linux_keyutils_keyring_store` (kernel persistent keyring, description `keyring:{service}@{user}`; **gone after reboot**,
  expiry per `/proc/sys/kernel/keys/persistent_keyring_expiry`), or to the mock store.
  Real Secret Service in CI (from the store crate's docs): run tests under `dbus-run-session` and start
  `gnome-keyring-daemon --unlock` with a known password piped on stdin.

### 2.5 Tests: in-memory mock (no feature flag needed) [ran]

```rust
#[test]
fn in_memory_round_trip() {
    // Per-test store instance, no global default -> safe with parallel tests.
    let s = SecretStore::in_memory("superimage-test");
    assert_eq!(s.get("api-key").unwrap(), None);
    s.set("api-key", "abc").unwrap();
    assert_eq!(s.get("api-key").unwrap().as_deref(), Some("abc")); // new Entry, same credential
    assert!(s.delete("api-key").unwrap());
    assert!(!s.delete("api-key").unwrap());
}

#[test]
fn mock_can_inject_errors() {
    let s = SecretStore::in_memory("superimage-test");
    let entry = s.entry("api-key").unwrap();
    entry.set_password("abc").unwrap();
    let mock: &keyring_core::mock::Cred = entry.as_any().downcast_ref().unwrap();
    mock.set_error(Error::NoStorageAccess("locked".into()));
    assert!(matches!(entry.get_password(), Err(Error::NoStorageAccess(_))));
    assert_eq!(entry.get_password().unwrap(), "abc"); // injected error is consumed by the next call
}
```

`keyring_core::sample::Store` (feature `sample`) is an alternative in-memory store with optional RON-file persistence —
explicitly "not for production".

### 2.6 One-liner alternative: `keyring = "4.2"` (feature `v1`) [ran on Windows]

```rust
fn main() -> keyring::Result<()> {
    println!("store_status: {:?}", keyring::Entry::store_status()); // initialises the platform store
    let entry = keyring::Entry::new("superimage-skill-test", "api-key-v1")?;
    entry.set_password("sk-test-v1")?;
    assert_eq!(entry.get_password()?, "sk-test-v1");
    entry.delete_credential()?;
    match entry.get_password() {
        Err(keyring::Error::NoEntry) => println!("v1 round trip OK, deleted (NoEntry afterwards)"),
        other => println!("unexpected: {other:?}"),
    }
    Ok(())
}
```
On Linux without Secret Service, `Entry::new` returns `Err(NoDefaultStore)` and `Entry::store_status()` holds the real error; no fallback.

### 2.7 Changed since keyring 2/3
- Gone: `keyring::set_default_credential_builder(..)`, `keyring::mock::default_credential_builder()`, the v3 features
  `apple-native`, `windows-native`, `linux-native`, `sync-secret-service`, `async-secret-service`, `crypto-rust`,
  `linux-native-sync-persistent`, `vendored`, … Now: `keyring_core::set_default_store(Arc<..>)`, `keyring_core::mock::Store::new()?`, store crates.
- Windows target name `{user}.{service}` and macOS service/account mapping are the same as keyring 3 (checked in both
  sources), so secrets written by keyring 3 are found by v4 (not round-tripped across versions here).
- `Error` gained `NoDefaultStore`, `NotSupportedByStore`, `BadDataFormat`, `BadStoreFormat`.

---

## 3. Desktop notifications — notify-rust 4.19

```rust
use notify_rust::Notification;

/// Must match the AUMID your installer registers (see below).
pub const WINDOWS_AUMID: &str = "io.github.zcarecrow.superimage";

/// Fire-and-forget. Call from a worker thread if you want zero UI-thread cost.
pub fn notify(summary: &str, body: &str, with_sound: bool) -> Result<(), notify_rust::error::Error> {
    let mut n = Notification::new();
    n.summary(summary).body(body).appname("SuperImage Studio"); // appname: XDG only

    #[cfg(target_os = "windows")]
    {
        n.app_id(WINDOWS_AUMID);
        // "Default", "IM", "Mail", "Reminder", "SMS" or a loopable sound ("Alarm2", "Call3"...).
        // Not set or unknown name -> silent toast.
        if with_sound { n.sound_name("Default"); }
    }
    #[cfg(target_os = "macos")]
    {
        if with_sound { n.sound_name("Glass"); } // a name from /System/Library/Sounds
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        n.icon("image-x-generic");          // icon-theme name or absolute path
        if with_sound { n.sound_name("message-new-instant"); } // freedesktop sound-theme hint
    }

    // macOS (default backend): the notification is only SENT when this handle is dropped
    // (or on wait_for_action/wait_for_response) - never store the handle.
    let _handle = n.show()?;
    Ok(())
}
```

Measured on Windows [ran]: `show()` returned `Ok` after **30–50 ms**; it does not wait for the user.
`Notification::new().summary(..).body(..).show()` without `app_id` uses `Toast::POWERSHELL_APP_ID`
(toast attributed to "Windows PowerShell"). With the **unregistered** AUMID `io.github.zcarecrow.superimage` (no Start-menu
shortcut, no registry entry) the toast was still accepted: both test toasts appeared in the Windows notification database
(`wpndatabase.db`) — the custom one under a new handler of type `app:desktop`. Not visually checked; without a registered
DisplayName/icon Windows shows the raw AUMID as the app name and a generic icon.
**Register the AUMID** in the installer (Microsoft's documented way for unpackaged apps; not executed here):
`HKCU\Software\Classes\AppUserModelId\io.github.zcarecrow.superimage` with `DisplayName` (REG_SZ, "SuperImage Studio")
and `IconUri` (REG_SZ, absolute path to a .png/.ico); or set `System.AppUserModel.ID` on the Start-menu shortcut.

Per OS [source]:
- **Windows**: WinRT `ToastNotificationManager` via tauri-winrt-notification 0.8; `Timeout::Never` or ≥25 s → long
  duration; `Urgency::Critical` → "reminder" scenario (stays until dismissed). `handle.wait_for_action(|id| ..)` blocks
  until click/dismiss. `appname()` is ignored.
- **macOS** (default `NSUserNotificationCenter` via mac-notification-sys; deprecated by Apple but works from a plain
  binary): without `notify_rust::set_application(bundle_id)` the crate looks up a default bundle id and falls back to
  **`com.apple.Finder`** — notifications show as Finder. In the shipped .app call once at startup, before the first
  notification: `let _ = notify_rust::set_application("io.github.zcarecrow.superimage");` (fails with `CouldNotSet` if
  LaunchServices doesn't know that bundle id; second call → `AlreadySet`). `appname()`/`icon()` have no effect.
  `wait_for_action` needs the main run loop running. Feature `preview-macos-un` switches to
  `UNUserNotificationCenter` (requires running from an app bundle). Sending waits ≤2 s for delivery confirmation
  internally → call from a worker thread.
- **Linux/BSD**: `show()` opens a D-Bus session connection and calls `org.freedesktop.Notifications.Notify`
  synchronously (`block_on`) — fails if no notification daemon runs. Body may contain simple markup (server-dependent).
  Features: default `z` (zbus, pure Rust), `d` (libdbus via dbus-rs; needs libdbus-1-dev), `images` (pixel data via `image_data()`;
  `image_path()` needs no feature), `async` → `show_async()`.

Changed since older 4.x: 4.17 `update()` returns `Result` instead of panicking; 4.18 Windows `NotificationHandle`
with `wait_for_action/on_close`, `wait_for_response` on all OSes; 4.19 zbus 6, macOS inline reply (`.reply()`),
`NsNotificationExt`; MSRV 1.89.

---

## 4. Clipboard text + RGBA images — arboard 3.7

In an eframe app first use egui's own path (egui-winit 0.37 already contains arboard 3.7 with `image-data`, and its
`wayland` feature enables `arboard/wayland-data-control`; Wayland text goes through smithay-clipboard):
`ui.ctx().copy_text(s)`, `ui.ctx().copy_image(color_image)`, and pasted images arrive as
`egui::Event::PasteImage(Arc<ColorImage>)` (compiled, §9). Use arboard directly for reading an image on demand
(e.g. a "Paste image" button), background work, or Windows history exclusion:

```rust
use std::borrow::Cow;
use arboard::{Clipboard, ImageData};

/// Keep ONE long-lived Clipboard in app state.
pub struct AppClipboard { inner: Clipboard }

impl AppClipboard {
    pub fn new() -> Result<Self, arboard::Error> { Ok(Self { inner: Clipboard::new()? }) }
    pub fn set_text(&mut self, text: &str) -> Result<(), arboard::Error> { self.inner.set_text(text) }
    pub fn get_text(&mut self) -> Result<Option<String>, arboard::Error> {
        match self.inner.get_text() {
            Ok(t) => Ok(Some(t)),
            Err(arboard::Error::ContentNotAvailable) => Ok(None), // empty or not text
            Err(e) => Err(e),
        }
    }
    /// STRAIGHT (non-premultiplied) RGBA8, row-major, len = w*h*4.
    pub fn set_image_rgba(&mut self, width: usize, height: usize, rgba: &[u8]) -> Result<(), arboard::Error> {
        assert_eq!(rgba.len(), width * height * 4);
        self.inner.set_image(ImageData { width, height, bytes: Cow::Borrowed(rgba) })
    }
    pub fn get_image_rgba(&mut self) -> Result<Option<(usize, usize, Vec<u8>)>, arboard::Error> {
        match self.inner.get_image() {
            Ok(img) => Ok(Some((img.width, img.height, img.bytes.into_owned()))),
            Err(arboard::Error::ContentNotAvailable) => Ok(None),
            Err(e) => Err(e),
        }
    }
    /// Keep an API key out of clipboard history / cloud sync / clipboard managers.
    #[cfg(windows)]
    pub fn set_secret_text(&mut self, text: &str) -> Result<(), arboard::Error> {
        use arboard::SetExtWindows;
        self.inner.set().exclude_from_history().exclude_from_cloud().text(text)
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    pub fn set_secret_text(&mut self, text: &str) -> Result<(), arboard::Error> {
        use arboard::SetExtLinux; // adds x-kde-passwordManagerHint
        self.inner.set().exclude_from_history().text(text)
    }
    #[cfg(target_os = "macos")]
    pub fn set_secret_text(&mut self, text: &str) -> Result<(), arboard::Error> {
        use arboard::SetExtApple; // nspasteboard.org convention
        self.inner.set().exclude_from_history().text(text)
    }
}

/// egui Color32 is PREMULTIPLIED; arboard wants straight alpha.
pub fn color_image_to_arboard(img: &egui::ColorImage) -> ImageData<'static> {
    // egui 0.38: the fields are private; `pixels()` (0.37: the `pixels` field).
    let bytes: Vec<u8> = img.pixels().iter().flat_map(|c| c.to_srgba_unmultiplied()).collect();
    ImageData { width: img.width(), height: img.height(), bytes: bytes.into() }
}
pub fn arboard_to_color_image(img: &ImageData<'_>) -> egui::ColorImage {
    egui::ColorImage::from_rgba_unmultiplied([img.width, img.height], &img.bytes)
}
```

Measured on Windows (release) [ran]: text with umlauts/emoji round-trips; a 3×2 image with alpha 255/128/64/0
round-trips **bit-exact**; 1024×1024 opaque: `set_image` 14 ms, `get_image` 11.5 ms, bit-exact. Windows writes PNG
(preferred on read) + CF_DIBV5.

Threading [compiled + source]: `Clipboard` is `Send + Sync` (asserted on Windows, Linux and macOS targets), so it can
live in app state or move to a worker. But Windows has one global clipboard that only one thread can open at a time
(arboard opens it per operation) → parallel use gives `ClipboardOccupied` or can deadlock: use it from one thread.

Linux pitfalls [source]:
- **Owner must stay alive**: on X11 and Wayland the copying process serves the data. Dropping the last `Clipboard`
  (or exiting) loses the content unless a clipboard manager grabbed it. Keep one `Clipboard` for the app's lifetime;
  before exit, or in short-lived tools, use `SetExtLinux::wait()` / `wait_until(Instant)` (blocks until another app
  takes ownership / deadline).
- `wayland-data-control` is opt-in: used only when `WAYLAND_DISPLAY` is set **and** the compositor offers
  `ext-data-control-v1` or `wlr-data-control-unstable-v1`; otherwise arboard logs a warning and uses the X11 backend
  (needs XWayland; Flatpak/Snap must expose the X11 socket). `LinuxClipboardKind::Primary/Secondary` via `GetExtLinux/SetExtLinux::clipboard(..)`.
- Pure Rust (x11rb, wl-clipboard-rs): no -dev packages needed.

Errors: `ContentNotAvailable`, `ClipboardNotSupported`, `ClipboardOccupied`, `ConversionFailure`, `Unknown{description}` (`#[non_exhaustive]`).

---

## 5. Native file dialogs — rfd 0.18

```rust
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use rfd::{AsyncFileDialog, FileDialog};

pub const IMAGE_EXTS: &[&str] = &["png", "jpg", "jpeg", "webp", "tif", "tiff", "bmp"];

/// Blocking. None = cancelled (Windows: also COM failure, see threading).
pub fn pick_image(start_dir: Option<&Path>) -> Option<PathBuf> {
    let mut d = FileDialog::new()
        .set_title("Open image")
        .add_filter("Images", IMAGE_EXTS)
        .add_filter("All files", &["*"]); // "*" (or "") also matches names without a dot since 0.18
    if let Some(dir) = start_dir { d = d.set_directory(dir); }
    d.pick_file()
}
pub fn pick_images() -> Option<Vec<PathBuf>> { FileDialog::new().add_filter("Images", IMAGE_EXTS).pick_files() }
pub fn pick_output_folder() -> Option<PathBuf> {
    FileDialog::new().set_title("Choose output folder").set_can_create_directories(true).pick_folder()
}
pub fn save_png(suggested_name: &str, dir: Option<&Path>) -> Option<PathBuf> {
    let mut d = FileDialog::new().add_filter("PNG image", &["png"]).set_file_name(suggested_name);
    if let Some(dir) = dir { d = d.set_directory(dir); }
    // Windows/macOS append the filter's extension; GTK/portal do NOT -> enforce it.
    d.save_file().map(|p| if p.extension().is_none() { p.with_extension("png") } else { p })
}
/// Modal to the app window; eframe::Frame implements both traits (raw-window-handle 0.6).
pub fn pick_image_for<W>(parent: &W) -> Option<PathBuf>
where W: raw_window_handle::HasWindowHandle + raw_window_handle::HasDisplayHandle + ?Sized {
    FileDialog::new().add_filter("Images", IMAGE_EXTS).set_parent(parent).pick_file()
}
/// Non-blocking for immediate-mode UI: create the future on the UI (main) thread,
/// drive it on a worker, poll the receiver each frame.
pub fn pick_image_async() -> mpsc::Receiver<Option<PathBuf>> {
    let (tx, rx) = mpsc::channel();
    let fut = AsyncFileDialog::new().add_filter("Images", IMAGE_EXTS).pick_file(); // main thread
    std::thread::spawn(move || {
        let picked = pollster::block_on(fut).map(|h| h.path().to_path_buf());
        let _ = tx.send(picked);
        // ctx.request_repaint() here (clone egui::Context into the closure)
    });
    rx
}
```
Other builder methods: `set_show_hidden_files(bool)` (new in 0.18; macOS/Windows/GTK3), `set_format_label(..)` (macOS
save "Format:" popup), `pick_folders()`, macOS-only `pick_file_or_folder()`. `FileHandle`: `path()`, `file_name()`,
`read().await`, `write(&[u8]).await`. The returned futures are `Send`.

Measured on Windows [ran] (dialogs opened from worker threads, then closed with `WM_CLOSE`): `pick_file`, `save_file` +
`set_file_name`, and `AsyncFileDialog::pick_folder` driven by `pollster` on another thread each showed their window
after 60–105 ms and returned `None` on close. **On a thread already initialised as COM MTA, `pick_file` returned
`None` after 3 µs without showing anything** (rfd calls `CoInitializeEx(APARTMENTTHREADED)`, gets `RPC_E_CHANGED_MODE`,
and maps the error to `None`).

Threading [source + ran on Windows]:

| OS | sync `FileDialog` | async |
|---|---|---|
| Windows | any thread that is not COM-MTA; modal loop runs on the calling thread | spawns its own thread per dialog |
| macOS | main thread = `runModal`; other thread → dispatched to main and waited **only if NSApplication is running** (true in eframe), else **panic** "You are running RFD in NonWindowed environment…" | create the future on the main thread, await anywhere |
| Linux portal | any thread; D-Bus call via pollster `block_on`; falls back to zenity if the portal call fails | spawns a thread |
| Linux GTK3 | any thread; rfd runs GTK on its own global thread | same |

Calling the sync API inside `App::ui` blocks the eframe event loop until the dialog closes (window stops
repainting) — prefer the async pattern for anything but quick dialogs; on Linux the portal dialog is a separate
process anyway.

Linux backends [source] — exactly one of `xdg-portal` (default) / `gtk3` / `gtk4` must be enabled (build.rs panics otherwise):

| backend | Cargo | Ubuntu 22.04 build deps | runtime |
|---|---|---|---|
| XDG portal (default) | `rfd = "0.18"` | none (libdbus is `dlopen`ed: `libdbus-1.so.3`); plus `libwayland-dev pkg-config` only for the `wayland` feature when not using eframe (see §1) | `libdbus-1-3`, `xdg-desktop-portal` + `xdg-desktop-portal-gnome`/`-gtk`/`-kde` (`-wlr` does NOT implement the FileChooser API rfd needs); `zenity` for the fallback and for `MessageDialog` |
| GTK3 | `rfd = { version = "0.18", default-features = false, features = ["gtk3"] }` | `libgtk-3-dev pkg-config` | `libgtk-3-0` |
| GTK4 (new in 0.18) | `default-features = false, features = ["gtk4"]` | `libgtk-4-dev` | `libgtk-4-1` |

0.17 → 0.18: GTK4 backend (`gtk4` feature); MSRV 1.92; `set_show_hidden_files`; macOS honours `set_directory`
together with `set_file_name`; zenity fallback honours `set_directory`; GTK3 leak fixes; GTK3 message-dialog
`%` bug fixed (`%%` no longer shown as `%`); `"*"`/`""` filters map to glob `*` (files without extension match) in
GTK3/zenity; zenity handles `|` and leading/trailing spaces in names; wasm no longer uses `innerHTML`.
Earlier: 0.17 removed the `tokio`/`async-std` features and replaced ashpd/zbus with a `dlopen`ed libdbus;
0.16 made Wayland support the optional `wayland` feature; `set_parent` needs `HasWindowHandle + HasDisplayHandle + ?Sized`.

---

## 6. SVG icons → egui textures — resvg/usvg 0.50 + tiny-skia 0.12

```rust
use resvg::{tiny_skia, usvg}; // use the re-exports: versions always match resvg

/// Real Nucleo exports put CSS custom properties into presentation attributes:
/// stroke-width="var(--nucleo-stroke-width, 2)". usvg does NOT evaluate var() -> replace by the fallback.
pub fn resolve_css_var_fallbacks(svg: &str) -> String {
    let mut out = String::with_capacity(svg.len());
    let mut rest = svg;
    while let Some(start) = rest.find("var(") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 4..];
        let Some(end) = after.find(')') else { out.push_str(&rest[start..]); return out; };
        if let Some((_, fallback)) = after[..end].split_once(',') { out.push_str(fallback.trim()); }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

/// Parse once (usvg::Tree is Send + Sync), rasterise at any size.
pub fn parse_icon(svg: &str, color: [u8; 3]) -> Result<usvg::Tree, usvg::Error> {
    let hex = format!("#{:02x}{:02x}{:02x}", color[0], color[1], color[2]);
    let svg = resolve_css_var_fallbacks(svg).replace("currentColor", &hex);
    usvg::Tree::from_str(&svg, &usvg::Options::default()) // no fontdb needed without the `text` feature
}

/// Equivalent without text replacement: inject CSS, `color` drives currentColor (pixel-identical result [ran]).
pub fn parse_icon_with_stylesheet(svg: &str, color: [u8; 3]) -> Result<usvg::Tree, usvg::Error> {
    let opt = usvg::Options {
        style_sheet: Some(format!("svg {{ color: #{:02x}{:02x}{:02x}; }}", color[0], color[1], color[2])),
        ..usvg::Options::default()
    };
    usvg::Tree::from_str(&resolve_css_var_fallbacks(svg), &opt)
}

/// Exact size x size premultiplied RGBA pixmap, aspect-fit and centred.
pub fn rasterize(tree: &usvg::Tree, size: u32) -> tiny_skia::Pixmap {
    let mut pixmap = tiny_skia::Pixmap::new(size, size).expect("size > 0");
    let svg_size = tree.size(); // width/height attrs, else viewBox (24x24 for Nucleo)
    let scale = (size as f32 / svg_size.width()).min(size as f32 / svg_size.height());
    let dx = (size as f32 - svg_size.width() * scale) * 0.5;
    let dy = (size as f32 - svg_size.height() * scale) * 0.5;
    let transform = tiny_skia::Transform::from_scale(scale, scale).post_translate(dx, dy);
    resvg::render(tree, transform, &mut pixmap.as_mut());
    pixmap
}

/// egui Color32 is premultiplied sRGBA in gamma space - same as tiny-skia: pass bytes straight through.
pub fn to_color_image(pixmap: &tiny_skia::Pixmap) -> egui::ColorImage {
    egui::ColorImage::from_rgba_premultiplied([pixmap.width() as usize, pixmap.height() as usize], pixmap.data())
}

/// Straight RGBA8 (for arboard, PNG encoders, the image crate).
pub fn to_straight_rgba(pixmap: tiny_skia::Pixmap) -> Vec<u8> { pixmap.take_demultiplied() } // new in tiny-skia 0.12
```

Nucleo-style input used in the tests (same structure as a real Nucleo "core outline 24px" export):
```xml
<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><path d="M22 18V6a2 2 0 0 0-2-2H4a2 2 0 0 0-2 2v12a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2Z" stroke="currentColor" stroke-width="var(--nucleo-stroke-width, 2)" stroke-linecap="var(--nucleo-stroke-linecap, square)" fill="none"/><path d="M2 18l4.5-5 4 3.5 6-7.5L22 16" stroke="currentColor" stroke-width="var(--nucleo-stroke-width, 2)" fill="none" stroke-linejoin="var(--nucleo-stroke-linejoin, miter)"/><circle cx="9" cy="9" r="1" fill="currentColor" stroke="currentColor" stroke-width="var(--nucleo-stroke-width, 2)" data-color="color-2"/></svg>
```

Measured [ran, release, Windows x64]:
- **var() pitfall**: unresolved, the strokes silently fall back to width 1 / butt caps — alpha coverage at 48 px
  106 451 vs 208 591 resolved (same numbers for a real Nucleo file). No error is returned.
- Text `replace("currentColor", "#ffffff")` and the `style_sheet` approach give byte-identical pixmaps.
- Parse (var-resolve + replace + `Tree::from_str`): **~23 µs/icon**. Render + `ColorImage`: 16 px 25 µs, 24 px 23 µs,
  32 px 44 µs, 48 px 44 µs, 256 px 290 µs. A few hundred icons at startup cost a few ms.
- 24 px: opaque pixels are exactly (255,255,255,255); an anti-aliased edge pixel is premultiplied (16,16,16,16) →
  demultiplied (255,255,255,16). `from_rgba_premultiplied(pixmap.data())` and
  `from_rgba_unmultiplied(take_demultiplied())` gave identical `ColorImage`s (0 px differ) — the direct path just skips work.
- Tests assert exact output sizes 16/24/32/48 and pure-white opaque pixels.

egui tips: render **white** once and tint at draw time (`egui::Image::new((tex.id(), vec2(16.0,16.0))).tint(color)`),
so one texture serves light and dark themes; rasterise at physical pixels `logical_px * ctx.pixels_per_point()`
and re-rasterise when it changes. Duo icons: `data-color="color-2"` elements are ordinary elements — for a second
colour, replace `currentColor` inside those elements before parsing.

`default-features = false` [source]: resvg defaults are `svgz, text, system-fonts, memmap-fonts, raster-images`.
Icons need none: no `text` → no fontdb, harfrust, skrifa, no system-font scan, and `<text>` nodes are skipped; no
`raster-images` → `<image>` PNG/JPEG/GIF/WebP data is not decoded; no `svgz` → gzip input returns
`Error::SvgzFeatureNotEnabled`. tiny-skia keeps its defaults (`std, simd, png-format`; `Pixmap::save_png` available).

API changes you will meet (resvg/usvg CHANGELOG):
- 0.42: fontdb moved **into `usvg::Options`** (`opt.fontdb`, `opt.fontdb_mut().load_system_fonts()`), `Options<'a>` has a
  lifetime, `Tree::from_str(&str, &Options)` / `from_data(&[u8], &Options)` take no separate fontdb; removed
  `ViewBox`, `AspectRatio`, `Tree::view_box` (use `tree.size()` + your own transform); `Visibility` → `bool`; `FontResolver`.
- 0.40: `Tree` is `Send + Sync`; `resvg::render(&tree, transform, &mut pixmap.as_mut())` — no `FitTo`, no `render_to_*`.
- 0.44 `Options::style_sheet` (CSS injection); 0.46 `Tree::from_data_nested`, edition 2024; 0.47 **tiny-skia 0.12**
  (variable fonts); 0.48 `svgz`/`writer` feature gates, text via harfrust + skrifa (rustybuzz/ttf-parser gone);
  0.49 `PlusLighter` blend/composite; **0.50** `Node/Group/Path` bounding-box methods return `Option`,
  `Options::max_depth` + `usvg::DEFAULT_MAX_DEPTH`, fonts prepared once per tree; MSRV 1.85.
- tiny-skia 0.12: `Pixmap::take_demultiplied`, `RadialGradient::new` takes a start radius, sweep gradients.

---

## 7. Open URLs / files / folders — open 5.4.5

```rust
/// Default handler, non-blocking. With `shellexecute-on-windows`: ShellExecuteExW on Windows.
pub fn open_default(target: impl AsRef<std::ffi::OsStr>) -> std::io::Result<()> {
    open::that_detached(target)
}

/// Show a file selected in the file manager (open has no "reveal").
pub fn reveal_in_file_manager(path: &std::path::Path) -> std::io::Result<()> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        // explorer.exe exits with code 1 even on success -> only check that it spawned.
        std::process::Command::new("explorer.exe")
            .raw_arg(format!("/select,\"{}\"", path.display()))
            .spawn()
            .map(drop)
    }
    #[cfg(target_os = "macos")]
    { std::process::Command::new("open").arg("-R").arg(path).status().map(drop) }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        // org.freedesktop.FileManager1.ShowItems (D-Bus) can select in Nautilus/Dolphin/Nemo;
        // opening the parent folder always works.
        open::that_detached(path.parent().unwrap_or(path))
    }
}
```
Measured on Windows [ran]:
- **Since open 5.4.0 the Windows default launcher is `powershell.exe -NoProfile -NonInteractive -Command <script>`**
  (`Invoke-Item -LiteralPath` / `Start-Process`, target passed in env var `OPEN_RS_TARGET`), then `explorer.exe`
  as fallback only if PowerShell can't be spawned. `open::that()` waits for PowerShell: 375–420 ms for a failing target
  (exit code 1 → `Err`, no explorer fallback because Windows uses stop-on-failure). `cmd /c start` only with the
  `insecure` feature (don't).
- `that_detached` on a folder with `shellexecute-on-windows`: `Ok` after **1.05 s** (it calls
  `SHOpenFolderAndSelectItems` synchronously) → call open functions from a worker thread.
- `reveal_in_file_manager` (explorer /select) spawned in 17 ms.
- With `shellexecute-on-windows`, `that_detached` uses ShellExecuteExW **without** `SEE_MASK_FLAG_NO_UI` → for a missing
  file Windows may show a modal error box: check `path.exists()` first. `that_detached_with_timeout` always uses the
  command launchers (PowerShell on Windows).

Other OS [source]: macOS `/usr/bin/open` (`that_detached` = `that` there, no zombie double-fork); Linux/BSD tries `xdg-open`,
then `gio open`, `gnome-open`, `kde-open6`, `kde-open5`, `kde-open`, moving to the next launcher on a non-zero exit
(5.4.5); `that_detached` watches each launcher 250 ms for an early failure. WSL tries PowerShell first (no `wslview`).
API: `that`, `that_detached`, `that_detached_with_timeout(path, Duration)` (5.4.5), `that_in_background` (thread),
`with(path, app)`, `with_detached`, `commands(path) -> Vec<Command>`, `with_command`.

---

## 8. Per-OS app directories — directories 6

```rust
use directories::ProjectDirs;
pub fn project_dirs() -> Option<ProjectDirs> {
    ProjectDirs::from("io.github", "zcarecrow", "superimage") // qualifier, organisation, application
}
// let dirs = project_dirs().expect("home dir"); std::fs::create_dir_all(dirs.config_dir())?; // nothing is created for you
```

| method | Windows [ran on this machine] | macOS [source] | Linux [source] |
|---|---|---|---|
| `project_path()` | `zcarecrow\superimage` | `io.github.zcarecrow.superimage` | `superimage` |
| `config_dir()` | `C:\Users\zcrow\AppData\Roaming\zcarecrow\superimage\config` | `~/Library/Application Support/io.github.zcarecrow.superimage` | `$XDG_CONFIG_HOME/superimage` or `~/.config/superimage` |
| `config_local_dir()` | `C:\Users\zcrow\AppData\Local\zcarecrow\superimage\config` | same as config_dir | same as config_dir |
| `data_dir()` | `C:\Users\zcrow\AppData\Roaming\zcarecrow\superimage\data` | `~/Library/Application Support/io.github.zcarecrow.superimage` | `~/.local/share/superimage` |
| `data_local_dir()` | `C:\Users\zcrow\AppData\Local\zcarecrow\superimage\data` | same as data_dir | same as data_dir |
| `cache_dir()` | `C:\Users\zcrow\AppData\Local\zcarecrow\superimage\cache` | `~/Library/Caches/io.github.zcarecrow.superimage` | `~/.cache/superimage` |
| `preference_dir()` | `C:\Users\zcrow\AppData\Roaming\zcarecrow\superimage\config` | `~/Library/Preferences/io.github.zcarecrow.superimage` | `~/.config/superimage` |
| `state_dir()` | `None` | `None` | `Some(~/.local/state/superimage)` |
| `runtime_dir()` | `None` | `None` | `$XDG_RUNTIME_DIR/superimage` if set |

Notes: Windows ignores the qualifier; Linux ignores qualifier and organisation and lowercases the app name without
spaces. On macOS config and data are the **same folder** — use distinct file names or subfolders. `from` returns `None`
only without a home directory. `BaseDirs` / `UserDirs` (`picture_dir()`, `download_dir()`, …) for user folders.

---

## 9. Find executables — which 8

```rust
use std::path::PathBuf;

/// PATH first (Windows: PATHEXT turns "claude" into claude.exe / claude.cmd; the extension-less
/// npm sh-shim is skipped), then install dirs a GUI app's PATH may lack.
pub fn find_claude() -> Option<PathBuf> {
    if let Ok(p) = which::which_global("claude") { return Some(p); } // ignores cwd
    let extra = extra_claude_dirs();
    if extra.is_empty() { return None; }
    let joined = std::env::join_paths(&extra).ok()?;
    which::which_in("claude", Some(joined), std::env::temp_dir()).ok() // cwd only for relative names
}

fn extra_claude_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let home = directories::BaseDirs::new().map(|b| b.home_dir().to_path_buf());
    #[cfg(windows)]
    {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            dirs.push(PathBuf::from(appdata).join("npm")); // npm -g shims: claude.cmd, claude.ps1, claude
        }
        if let Some(h) = &home { dirs.push(h.join(".local").join("bin")); } // native installer: claude.exe
    }
    #[cfg(not(windows))]
    {
        if let Some(h) = &home {
            dirs.push(h.join(".local/bin"));
            dirs.push(h.join(".claude/local"));
            dirs.push(h.join(".npm-global/bin"));
        }
        dirs.push(PathBuf::from("/opt/homebrew/bin"));
        dirs.push(PathBuf::from("/usr/local/bin"));
    }
    dirs
}
```
Builder form: `which::WhichConfig::new().binary_name("claude".into()).custom_path_list(joined).all_results()`.
Also `which_all`, `which_in_all`, `which_re` (feature `regex`), `which::Path` / `CanonicalPath`.
Error when nothing is found: `which::Error::CannotFindBinaryPath`.

Measured on this machine [ran]: `which("claude")` = `C:\Users\zcrow\.local\bin\claude.exe` (native installer; no npm
shim installed; `where.exe claude` agrees); `which("claude.cmd")` = `Err(CannotFindBinaryPath)`.
npm-layout test [ran]: dir with `claude` (sh script), `claude.ps1`, `claude.cmd` → `which_in` returns `claude.cmd`,
`which_in_all` returns only `claude.cmd` (Windows: a file without extension must pass `GetBinaryTypeW`; `.ps1` is
not in default `PATHEXT`). `std::process::Command::new(found).arg("--version")` runs the `.cmd` directly (Rust
escapes args for cmd.exe and returns `InvalidInput` for args it cannot escape safely); spawn it with
`CREATE_NO_WINDOW` (`CommandExt::creation_flags(0x0800_0000)`) from a GUI app to avoid a console flash.
macOS: apps started from Finder/Dock get launchd's minimal PATH (`/usr/bin:/bin:/usr/sbin:/sbin`) → the extra
dirs matter there.

---

## 10. eframe 0.37 glue (compiled, clippy-clean)

eframe 0.37: the required method is **`fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame)`** (optional
`fn logic(&mut self, ctx, frame)`); `CentralPanel::default().show(ui, ..)` (`show_inside` is deprecated);
`eframe::Frame` implements `HasWindowHandle + HasDisplayHandle`.

```rust
struct App {
    icon: egui::TextureHandle,
    picked: Option<std::path::PathBuf>,
    pending_pick: Option<std::sync::mpsc::Receiver<Option<std::path::PathBuf>>>,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let px = (16.0 * cc.egui_ctx.pixels_per_point()).round() as u32; // physical pixels
        let tree = icons::parse_icon(icons::SAMPLE_ICON, [255, 255, 255]).expect("valid svg");
        let image = icons::to_color_image(&icons::rasterize(&tree, px));
        let icon = cc.egui_ctx.load_texture("icon-image", image, egui::TextureOptions::LINEAR);
        Self { icon, picked: None, pending_pick: None }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        if let Some(rx) = &self.pending_pick
            && let Ok(result) = rx.try_recv()
        {
            self.picked = result;
            self.pending_pick = None;
        }
        egui::CentralPanel::default().show(ui, |ui| {
            let tint = ui.visuals().text_color();
            ui.add(egui::Image::new((self.icon.id(), egui::vec2(16.0, 16.0))).tint(tint));

            if ui.button("Open… (blocking)").clicked() {
                self.picked = rfd::FileDialog::new().add_filter("Images", &["png", "jpg", "jpeg", "webp"])
                    .set_parent(frame).pick_file();
            }
            if ui.button("Open… (async)").clicked() && self.pending_pick.is_none() {
                let (tx, rx) = std::sync::mpsc::channel();
                let fut = rfd::AsyncFileDialog::new().add_filter("Images", &["png", "jpg", "jpeg", "webp"])
                    .set_parent(frame).pick_file(); // created on the UI thread
                let ctx = ui.ctx().clone();
                std::thread::spawn(move || {
                    let r = pollster::block_on(fut).map(|h| h.path().to_path_buf());
                    let _ = tx.send(r);
                    ctx.request_repaint();
                });
                self.pending_pick = Some(rx);
            }
            if ui.button("Copy icon image").clicked() {
                let tree = icons::parse_icon(icons::SAMPLE_ICON, [0, 0, 0]).unwrap();
                ui.ctx().copy_image(icons::to_color_image(&icons::rasterize(&tree, 256)));
            }
            if ui.button("Copy text").clicked() { ui.ctx().copy_text("hello".to_owned()); }
            ui.input(|i| {
                for ev in &i.events {
                    if let egui::Event::PasteImage(img) = ev { let _size = img.size; }
                }
            });
            if let Some(p) = &self.picked { ui.label(p.display().to_string()); }
        });
    }
}
```

---

## 11. Ubuntu 22.04 packages for this crate set

- **Build** (inside eframe with default features): nothing extra for these crates (zbus, x11rb, wl-clipboard-rs are
  pure Rust; libdbus and libwayland are `dlopen`ed). Without eframe: `libwayland-dev pkg-config` (rfd `wayland`).
  Only with rfd `gtk3`: `libgtk-3-dev`. Only with notify-rust `d`: `libdbus-1-dev`.
- **Runtime**: `libdbus-1-3`, `xdg-desktop-portal` + `xdg-desktop-portal-gnome` or `-gtk` or `-kde`, `zenity`,
  a Secret Service provider (`gnome-keyring` / KWallet / KeePassXC), a notification daemon (any desktop
  environment ships one), `xdg-utils` (xdg-open).

## 12. Pitfalls checklist
1. keyring: don't write `keyring::set_default_credential_builder` / v3 features — they're gone; use keyring-core + stores.
2. keyring on Linux: Secret Service failure happens in `Store::new()`; keyutils fallback is lost on reboot — surface `is_persistent()`.
3. keyring tests: use a per-test `mock::Store` + `Entry::new_in_store`, not the global default store (parallel tests race).
4. Windows Credential Manager: password stored as UTF-16, 2560-byte blob limit; avoid concurrent access to the same entry.
5. notify-rust macOS: `show()` sends on handle drop; call `set_application(bundle_id)` or it shows as Finder.
6. notify-rust Windows: without `app_id` toasts are branded "Windows PowerShell"; register your AUMID (DisplayName/IconUri).
7. arboard: arboard is straight alpha, egui `Color32` premultiplied — convert (`to_srgba_unmultiplied` / `from_rgba_unmultiplied`).
8. arboard Linux: keep one `Clipboard` alive; `wait()` before exiting; Wayland needs the data-control protocol, else X11/XWayland.
9. rfd Windows: COM-MTA thread → silent `None`; rfd macOS: background-thread dialog without NSApplication → panic.
10. rfd Linux: GTK/portal don't append the filter extension to `save_file` results.
11. resvg: resolve `var(--x, fallback)` before parsing Nucleo SVGs or strokes silently become 1 px wide.
12. resvg: `pixmap.data()` is premultiplied — feed `ColorImage::from_rgba_premultiplied`, not `from_rgba_unmultiplied`.
13. open: on Windows the default path spawns PowerShell (~0.4 s, blocking in `that`) — enable `shellexecute-on-windows`, use `that_detached` off the UI thread, check existence first.
14. directories: macOS config_dir == data_dir; Linux uses only the app name; dirs are not created.
15. which: GUI apps on macOS lack the shell PATH; on Windows `claude` resolves to `.exe`/`.cmd` via PATHEXT, never to the extension-less shim.

## 13. Not verified (only compiled or read)
- All Linux and macOS runtime behaviour (§2.4, §3, §4 Linux, §5 macOS/Linux, §7, §8 paths) — `cargo check`/clippy only;
  notify-rust for macOS not even compiled (mac-notification-sys needs Apple clang + SDK).
- Appearance of the Windows toast for an unregistered AUMID, and the AUMID registry registration (documented by
  Microsoft, not executed).
- rfd dialogs were only opened and cancelled (`WM_CLOSE`), never with a user selecting a file.
- `open` with a URL (not executed; only a folder, a missing file and explorer /select).
- keyring 3 → 4 data compatibility (inferred from both sources).
