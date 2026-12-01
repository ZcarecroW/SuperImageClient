//! API keys in the operating system's keychain, one entry per profile.
//!
//! The store is chosen once per process, on first use:
//!
//! | OS | store | survives a reboot |
//! |---|---|---|
//! | Windows | Credential Manager, generic credential `"<profile id>.io.github.zcarecrow.superimage"` | yes |
//! | macOS | login keychain, generic password (service = [`KEYCHAIN_SERVICE`], account = profile id) | yes |
//! | Linux | Secret Service (GNOME Keyring, KWallet, KeePassXC) | yes |
//! | Linux without Secret Service | kernel keyring (`keyctl`), linked to the persistent keyring | no |
//! | anything else, or all of the above failing | [`keystore`] falls back to memory | no |
//!
//! Keys never appear in errors or logs.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use keyring_core::{CredentialStore, Entry, Error};

use crate::KEYCHAIN_SERVICE;

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum KeyError {
    #[error("the system keychain is not available: {0}")]
    Unavailable(String),
    #[error("the keychain refused: {0}")]
    Failed(String),
}

/// Where API keys are kept, by profile id.
pub trait KeyStore: Send + Sync {
    /// The key saved for this profile; `Ok(None)` when there is none.
    fn get(&self, profile_id: &str) -> Result<Option<String>, KeyError>;
    /// Saves the key for this profile, replacing an earlier one.
    fn set(&self, profile_id: &str, key: &str) -> Result<(), KeyError>;
    /// Removing a key that is not there is not an error.
    fn delete(&self, profile_id: &str) -> Result<(), KeyError>;
    /// Where keys go, for the UI: "Windows Credential Manager", "macOS Keychain",
    /// "Secret Service", "Linux kernel keyring (cleared on reboot)", "memory only (not saved)".
    fn name(&self) -> String;
    /// Whether a saved key survives quitting the app and restarting the computer. When it does
    /// not, the UI should say so next to the key field.
    fn is_persistent(&self) -> bool {
        true
    }
}

/// The credential store behind [`OsKeyStore`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum KeyBackend {
    /// Windows Credential Manager.
    WindowsCredentialManager,
    /// The macOS login keychain.
    MacKeychain,
    /// The freedesktop Secret Service on Linux (GNOME Keyring, KWallet, KeePassXC …).
    LinuxSecretService,
    /// The Linux kernel keyring: kept only until the computer restarts.
    LinuxKernelKeyring,
    /// Process memory: lost when the app quits.
    Memory,
}

impl KeyBackend {
    /// The name shown to the user.
    pub fn name(self) -> &'static str {
        match self {
            Self::WindowsCredentialManager => "Windows Credential Manager",
            Self::MacKeychain => "macOS Keychain",
            Self::LinuxSecretService => "Secret Service",
            Self::LinuxKernelKeyring => "Linux kernel keyring (cleared on reboot)",
            Self::Memory => "memory only (not saved)",
        }
    }

    /// `true` if a saved key survives an app restart and a reboot.
    pub fn is_persistent(self) -> bool {
        !matches!(self, Self::LinuxKernelKeyring | Self::Memory)
    }
}

/// The operating system's keychain (see the module table for what each OS gets). The store is
/// picked once per process; every `OsKeyStore` value uses that same store. When the OS has no
/// usable keychain, every call returns [`KeyError::Unavailable`]: use [`OsKeyStore::new`] or
/// [`keystore`] to find out up front.
#[derive(Debug, Clone, Copy)]
pub struct OsKeyStore;

impl OsKeyStore {
    /// The OS keychain, or why there is none. Picks the store on the first call (on Linux this
    /// connects to the Secret Service over D-Bus, falling back to the kernel keyring).
    pub fn new() -> Result<Self, KeyError> {
        native().map(|_| Self)
    }

    /// Which store is in use, `None` when the OS has no usable keychain.
    pub fn backend() -> Option<KeyBackend> {
        native().ok().map(|native| native.backend)
    }
}

impl KeyStore for OsKeyStore {
    fn get(&self, profile_id: &str) -> Result<Option<String>, KeyError> {
        let native = native()?;
        let _one_at_a_time = native.lock();
        match native.entry(profile_id)?.get_password() {
            Ok(key) => Ok(Some(key)),
            Err(Error::NoEntry) => Ok(None),
            Err(error) => Err(describe(&error)),
        }
    }

    fn set(&self, profile_id: &str, key: &str) -> Result<(), KeyError> {
        let native = native()?;
        let _one_at_a_time = native.lock();
        native.entry(profile_id)?.set_password(key).map_err(|error| describe(&error))
    }

    fn delete(&self, profile_id: &str) -> Result<(), KeyError> {
        let native = native()?;
        let _one_at_a_time = native.lock();
        match native.entry(profile_id)?.delete_credential() {
            Ok(()) | Err(Error::NoEntry) => Ok(()),
            Err(error) => Err(describe(&error)),
        }
    }

    fn name(&self) -> String {
        match native() {
            Ok(native) => native.backend.name().to_owned(),
            Err(_) => "system keychain (not available)".to_owned(),
        }
    }

    fn is_persistent(&self) -> bool {
        native().is_ok_and(|native| native.backend.is_persistent())
    }
}

/// Keys in memory only: tests, and a fallback when no keychain exists (the user is told).
#[derive(Default)]
pub struct MemoryKeyStore {
    keys: Mutex<HashMap<String, String>>,
}

impl MemoryKeyStore {
    fn keys(&self) -> MutexGuard<'_, HashMap<String, String>> {
        // A panic elsewhere while holding the lock leaves the map itself intact.
        self.keys.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl KeyStore for MemoryKeyStore {
    fn get(&self, profile_id: &str) -> Result<Option<String>, KeyError> {
        Ok(self.keys().get(profile_id).cloned())
    }
    fn set(&self, profile_id: &str, key: &str) -> Result<(), KeyError> {
        self.keys().insert(profile_id.to_owned(), key.to_owned());
        Ok(())
    }
    fn delete(&self, profile_id: &str) -> Result<(), KeyError> {
        self.keys().remove(profile_id);
        Ok(())
    }
    fn name(&self) -> String {
        KeyBackend::Memory.name().to_owned()
    }
    fn is_persistent(&self) -> bool {
        false
    }
}

/// The best key store this computer offers, chosen once per process: [`OsKeyStore`] when the OS
/// keychain works, otherwise a [`MemoryKeyStore`] (logged as a warning). Show
/// [`KeyStore::name`] and warn when [`KeyStore::is_persistent`] is `false`. Every call returns
/// the same store, so keys typed into the memory fallback last until the app quits.
pub fn keystore() -> Arc<dyn KeyStore> {
    static CHOSEN: OnceLock<Arc<dyn KeyStore>> = OnceLock::new();
    CHOSEN
        .get_or_init(|| match OsKeyStore::new() {
            Ok(store) => {
                log::info!("API keys are kept in {}", store.name());
                Arc::new(store)
            }
            Err(error) => {
                log::warn!("{error}; API keys are kept in memory only and are not saved");
                Arc::new(MemoryKeyStore::default())
            }
        })
        .clone()
}

/// The OS store picked for this process.
struct Native {
    store: Arc<CredentialStore>,
    backend: KeyBackend,
    /// Windows Credential Manager does not order concurrent changes to one entry reliably, and
    /// the other stores gain nothing from parallel calls: one call at a time.
    busy: Mutex<()>,
}

impl Native {
    #[cfg_attr(not(any(target_os = "windows", target_os = "macos", target_os = "linux")), allow(dead_code))]
    fn new(store: Arc<CredentialStore>, backend: KeyBackend) -> Self {
        Self { store, backend, busy: Mutex::new(()) }
    }

    fn lock(&self) -> MutexGuard<'_, ()> {
        self.busy.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn entry(&self, profile_id: &str) -> Result<Entry, KeyError> {
        if profile_id.is_empty() {
            return Err(KeyError::Failed("the profile id is empty".into()));
        }
        Entry::new_in_store(&self.store, KEYCHAIN_SERVICE, profile_id).map_err(|error| describe(&error))
    }
}

fn native() -> Result<&'static Native, KeyError> {
    static NATIVE: OnceLock<Result<Native, KeyError>> = OnceLock::new();
    NATIVE.get_or_init(open_native).as_ref().map_err(Clone::clone)
}

#[cfg(target_os = "windows")]
fn open_native() -> Result<Native, KeyError> {
    let store = windows_native_keyring_store::Store::new().map_err(|error| unavailable(&error))?;
    Ok(Native::new(store, KeyBackend::WindowsCredentialManager))
}

#[cfg(target_os = "macos")]
fn open_native() -> Result<Native, KeyError> {
    let store = apple_native_keyring_store::keychain::Store::new().map_err(|error| unavailable(&error))?;
    Ok(Native::new(store, KeyBackend::MacKeychain))
}

#[cfg(target_os = "linux")]
fn open_native() -> Result<Native, KeyError> {
    // Connecting fails here, not on first use, when there is no session bus or no Secret Service
    // provider (headless machines, minimal window managers).
    let secret_service_error = match zbus_secret_service_keyring_store::Store::new() {
        Ok(store) => return Ok(Native::new(store, KeyBackend::LinuxSecretService)),
        Err(error) => unavailable(&error),
    };
    log::warn!("Secret Service: {secret_service_error}; trying the kernel keyring");
    let store: Arc<CredentialStore> = linux_keyutils_keyring_store::Store::new().map_err(|error| unavailable(&error))?;
    // The kernel keyring is only touched when an entry is built (containers may forbid keyctl):
    // read an entry no profile uses to find out now rather than when the user saves a key.
    let probe = Entry::new_in_store(&store, KEYCHAIN_SERVICE, "superimage-probe").map_err(|error| unavailable(&error))?;
    match probe.get_password() {
        Ok(_) | Err(Error::NoEntry) => Ok(Native::new(store, KeyBackend::LinuxKernelKeyring)),
        Err(error) => Err(unavailable(&error)),
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
fn open_native() -> Result<Native, KeyError> {
    Err(KeyError::Unavailable("this operating system's keychain is not supported".into()))
}

#[cfg_attr(not(any(target_os = "windows", target_os = "macos", target_os = "linux")), allow(dead_code))]
fn unavailable(error: &Error) -> KeyError {
    match describe(error) {
        KeyError::Failed(message) | KeyError::Unavailable(message) => KeyError::Unavailable(message),
    }
}

/// Turns a keychain error into words without the secret: `BadEncoding` and `BadDataFormat`
/// carry the stored bytes, so they get fixed messages.
fn describe(error: &Error) -> KeyError {
    match error {
        Error::PlatformFailure(cause) => KeyError::Unavailable(cause.to_string()),
        Error::NoDefaultStore => KeyError::Unavailable("no keychain was chosen".into()),
        Error::NoStorageAccess(cause) => KeyError::Failed(format!("access denied or the keychain is locked ({cause})")),
        Error::NoEntry => KeyError::Failed("no key is saved for this profile".into()),
        Error::BadEncoding(_) => KeyError::Failed("the saved key is not text".into()),
        Error::BadDataFormat(..) => KeyError::Failed("the saved key is damaged".into()),
        Error::TooLong(attribute, limit) => KeyError::Failed(format!("the {attribute} is longer than the keychain allows ({limit})")),
        Error::Invalid(attribute, reason) => KeyError::Failed(format!("invalid {attribute}: {reason}")),
        Error::Ambiguous(entries) => KeyError::Failed(format!("{} keychain entries match this profile", entries.len())),
        other => KeyError::Failed(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_that_carry_stored_bytes_do_not_repeat_them() {
        let secret = b"sk-very-secret".to_vec();
        for error in [Error::BadEncoding(secret.clone()), Error::BadDataFormat(secret, "bad".into())] {
            let message = describe(&error).to_string();
            assert!(!message.contains("very-secret"), "{message}");
            assert!(!message.contains("115, 107"), "{message}"); // the bytes in Debug form
        }
    }
}
