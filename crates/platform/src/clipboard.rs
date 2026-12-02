//! The clipboard for images and files (arboard). A `Clipboard` is opened per call.

use std::borrow::Cow;
use std::path::PathBuf;

use arboard::{Clipboard, ImageData};

/// Puts an RGBA image on the clipboard.
///
/// `rgba` is straight (not premultiplied) RGBA8, row by row, `width * height * 4` bytes; anything
/// else is an error. Per OS:
/// - Windows: written as PNG and as a DIB (CF_DIBV5), so both modern and old apps can paste it.
/// - macOS: written to the general pasteboard as an image (NSImage, read back as TIFF).
/// - Linux: on X11 the copying process has to serve the image to apps that paste it, so the
///   clipboard connection is kept open on a background thread for ten minutes or until the next
///   `copy_image` (in the desktop app egui's own clipboard keeps it served for longer); when that
///   ends a running clipboard manager takes the image over. On Wayland compositors with the
///   data-control protocol the image is served for as long as the app runs; other Wayland
///   sessions go through XWayland.
pub fn copy_image(width: u32, height: u32, rgba: &[u8]) -> Result<(), String> {
    let (width, height) = check_rgba(width, height, rgba.len())?;
    let mut clipboard = Clipboard::new().map_err(describe)?;
    clipboard.set_image(ImageData { width, height, bytes: Cow::Borrowed(rgba) }).map_err(describe)?;
    keep_serving(clipboard);
    Ok(())
}

/// Puts files on the clipboard as files, so pasting in Explorer, Finder or a file manager copies
/// them (one image as pixels: [`copy_image`]). Paths that do not exist are left out; returns how
/// many files were put there. Per OS:
/// - Windows: `CF_HDROP` (Explorer pastes copies).
/// - macOS: file URLs (Finder pastes copies).
/// - Linux: `text/uri-list` (Dolphin and most file managers paste it), served as described in
///   [`copy_image`].
///
/// Replaces what was on the clipboard, text and images included.
pub fn copy_files(paths: &[PathBuf]) -> Result<usize, String> {
    // arboard silently skips paths it cannot resolve: count what is really there.
    let existing: Vec<PathBuf> = paths.iter().filter(|path| path.exists()).filter_map(|path| std::path::absolute(path).ok()).collect();
    if existing.is_empty() {
        return Err(match paths {
            [] => "Nothing to copy.".to_owned(),
            _ => "None of these files exist any more.".to_owned(),
        });
    }
    let mut clipboard = Clipboard::new().map_err(describe)?;
    clipboard.set().file_list(&existing).map_err(describe)?;
    keep_serving(clipboard);
    Ok(existing.len())
}

/// An image on the clipboard, as (width, height, straight RGBA8), if there is one. `Ok(None)` when
/// the clipboard is empty or holds something that is not an image. On Windows PNG is preferred
/// over a DIB; on Linux this reads the X11 or Wayland clipboard as described in [`copy_image`].
pub fn paste_image() -> Result<Option<(u32, u32, Vec<u8>)>, String> {
    let mut clipboard = Clipboard::new().map_err(describe)?;
    let image = match clipboard.get_image() {
        Ok(image) => image,
        Err(arboard::Error::ContentNotAvailable) => return Ok(None),
        Err(error) => return Err(describe(error)),
    };
    let too_large = || format!("the image on the clipboard is too large ({} × {})", image.width, image.height);
    let width = u32::try_from(image.width).map_err(|_| too_large())?;
    let height = u32::try_from(image.height).map_err(|_| too_large())?;
    // Another app put this there: check its size before trusting it.
    check_rgba(width, height, image.bytes.len())?;
    Ok(Some((width, height, image.bytes.into_owned())))
}

/// The image size as `usize`, after checking that `len` is exactly `width * height * 4`.
fn check_rgba(width: u32, height: u32, len: usize) -> Result<(usize, usize), String> {
    if width == 0 || height == 0 {
        return Err(format!("the image is empty ({width} × {height})"));
    }
    let too_large = || format!("the image is too large ({width} × {height})");
    let w = usize::try_from(width).map_err(|_| too_large())?;
    let h = usize::try_from(height).map_err(|_| too_large())?;
    let expected = w.checked_mul(h).and_then(|pixels| pixels.checked_mul(4)).ok_or_else(too_large)?;
    if len != expected {
        return Err(format!("a {width} × {height} RGBA image needs {expected} bytes, got {len}"));
    }
    Ok((w, h))
}

fn describe(error: arboard::Error) -> String {
    format!("clipboard: {error}")
}

/// Windows and macOS keep the data themselves once it is set.
#[cfg(not(all(unix, not(target_os = "macos"))))]
fn keep_serving(_clipboard: Clipboard) {}

/// X11: the data lives in this process and is served while any `Clipboard` exists; dropping the
/// last one hands it to a clipboard manager if there is one, else it is gone. Keep this one open
/// until the next copy replaces it or `HOLD_FOR` passes.
#[cfg(all(unix, not(target_os = "macos")))]
fn keep_serving(clipboard: Clipboard) {
    use std::sync::{Condvar, Mutex, PoisonError};
    use std::time::Duration;

    /// How long a copied image stays available after `copy_image` returns.
    const HOLD_FOR: Duration = Duration::from_secs(10 * 60);
    /// Counts copies; a holder ends when the count moves past its own copy.
    static COPIES: Mutex<u64> = Mutex::new(0);
    static NEWER_COPY: Condvar = Condvar::new();

    let this_copy = {
        let mut copies = COPIES.lock().unwrap_or_else(PoisonError::into_inner);
        *copies = copies.wrapping_add(1);
        NEWER_COPY.notify_all();
        *copies
    };
    let spawned = std::thread::Builder::new().name("superimage-clipboard".into()).spawn(move || {
        let copies = COPIES.lock().unwrap_or_else(PoisonError::into_inner);
        let waited = NEWER_COPY.wait_timeout_while(copies, HOLD_FOR, |copies| *copies == this_copy);
        // Release the counter before the drop, which may wait ~100 ms for a clipboard manager.
        drop(waited);
        drop(clipboard);
    });
    if let Err(error) = spawned {
        log::warn!("Couldn't keep the copied image available: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgba_length_must_match_the_size() {
        assert_eq!(check_rgba(3, 2, 24), Ok((3, 2)));
        assert!(check_rgba(3, 2, 23).is_err());
        assert!(check_rgba(3, 2, 25).is_err());
        assert!(check_rgba(0, 2, 0).is_err());
        assert!(check_rgba(2, 0, 0).is_err());
    }

    #[test]
    fn copying_files_that_do_not_exist_is_refused_before_the_clipboard_is_touched() {
        let missing = std::env::temp_dir().join(format!("superimage-missing-{}", crate::random_id()));
        assert!(copy_files(&[]).is_err());
        assert!(copy_files(&[missing.clone(), missing.join("deeper.png")]).is_err());
    }

    #[test]
    fn huge_sizes_are_rejected_without_overflow() {
        assert!(check_rgba(u32::MAX, u32::MAX, 16).is_err());
    }
}
