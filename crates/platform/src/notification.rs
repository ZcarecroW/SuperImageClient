//! Desktop notifications.

/// Shows a desktop notification without blocking (errors are logged, never shown).
///
/// The notification is sent from a short-lived thread, so the caller never waits. Per OS:
/// - Windows: a toast credited to the AppUserModelID [`APP_ID`](crate::APP_ID). Windows shows the
///   app's name and icon once the installer registers that id
///   (`HKCU\Software\Classes\AppUserModelId\io.github.zcarecrow.superimage` with `DisplayName` and
///   `IconUri`); until then it shows the raw id. `sound` plays the "Default" toast sound,
///   otherwise the toast is silent.
/// - macOS: the first call registers the bundle id [`APP_ID`](crate::APP_ID) so the notification is
///   credited to the app (outside an installed .app bundle macOS may not know the id and credits
///   another app). `sound` plays the default notification sound.
/// - Linux and other Unix: a freedesktop notification over D-Bus with the app name
///   [`APP_NAME`](crate::APP_NAME) and the desktop-entry hint [`APP_ID`](crate::APP_ID); `sound`
///   asks for the "message-new-instant" theme sound, otherwise sound is suppressed. Nothing is
///   shown when no notification daemon runs.
/// - Builds without the `notifications` feature only log that notifications are missing.
pub fn notify(title: &str, body: &str, sound: bool) {
    let title = title.to_owned();
    let body = body.to_owned();
    let spawned = std::thread::Builder::new().name("superimage-notify".into()).spawn(move || {
        if let Err(error) = show(&title, &body, sound) {
            log::warn!("Couldn't show a desktop notification: {error}");
        }
    });
    if let Err(error) = spawned {
        log::warn!("Couldn't start the notification thread: {error}");
    }
}

/// Sends one notification, blocking until the OS accepted it (Windows ~50 ms, macOS up to 2 s,
/// Linux one D-Bus round trip).
#[cfg(feature = "notifications")]
fn show(title: &str, body: &str, sound: bool) -> Result<(), String> {
    use notify_rust::Notification;

    let mut notification = Notification::new();
    notification.summary(title).body(body).appname(crate::APP_NAME);

    #[cfg(target_os = "windows")]
    {
        notification.app_id(crate::APP_ID);
        if sound {
            notification.sound_name("Default");
        }
    }
    #[cfg(target_os = "macos")]
    {
        register_bundle_id();
        if sound {
            // mac-notification-sys maps this name to NSUserNotificationDefaultSoundName.
            notification.sound_name("NSUserNotificationDefaultSoundName");
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        notification.icon("image-x-generic").hint(notify_rust::Hint::DesktopEntry(crate::APP_ID.to_owned()));
        if sound {
            notification.sound_name("message-new-instant");
        } else {
            notification.hint(notify_rust::Hint::SuppressSound(true));
        }
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", all(unix, not(target_os = "macos")))))]
    let _ = sound;

    // On macOS the notification is sent when the handle is dropped: at the end of this function.
    let _handle = notification.show().map_err(|error| error.to_string())?;
    Ok(())
}

#[cfg(not(feature = "notifications"))]
fn show(_title: &str, _body: &str, _sound: bool) -> Result<(), String> {
    Err("this build has no desktop notifications (feature `notifications` is off)".into())
}

/// Without this macOS credits notifications from a plain binary to Finder. Only the first call
/// counts (later ones fail with "already set"), so it runs once.
#[cfg(all(feature = "notifications", target_os = "macos"))]
fn register_bundle_id() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        if let Err(error) = notify_rust::set_application(crate::APP_ID) {
            log::info!("macOS doesn't know the bundle id {} ({error:?}); notifications may be credited to another app", crate::APP_ID);
        }
    });
}

#[cfg(test)]
mod tests {
    /// Shows a real notification. Run by hand: `cargo test -p superimage-platform -- --ignored notification`.
    #[test]
    #[ignore = "shows a desktop notification"]
    fn notification_is_accepted_from_a_worker_thread() {
        let shown = std::thread::spawn(|| super::show("SuperImage Studio test", "Ignore this notification.", true)).join();
        assert!(matches!(shown, Ok(Ok(()))), "{shown:?}");
    }
}
