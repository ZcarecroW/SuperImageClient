//! Dragging files out of the window into Explorer, Finder, browsers and chat apps (drag 2.1).
//!
//! What the window has to do around [`start_drag`] (the `desktop-file-handoff` skill, §3): start
//! it on the UI thread while the primary button is still down (Windows drops at once otherwise),
//! push a primary-button release and `PointerGone` into the next frame's input (the OS swallows
//! the real release), and leave out its own files when they come back as a drop onto the window.

use std::path::PathBuf;

/// Whether files can be dragged out of the window here: Windows and macOS. On Linux the drag
/// crate needs a GTK window, which winit does not have: offer Copy and Show in folder instead.
pub const DRAG_SUPPORTED: bool = cfg!(any(windows, target_os = "macos"));

/// Longest side of the drag preview in pixels. The OS shows it at its own size (Windows: physical
/// pixels with the top-left corner at the pointer; macOS: points, centred on the pointer).
pub const DRAG_PREVIEW_EDGE: u32 = 96;

/// Most files in one drag.
const MAX_FILES: usize = 10_000;
/// Largest preview accepted, per side (it would cover the drop target).
const MAX_PREVIEW_SIDE: u32 = 512;

/// How a drag ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragOutcome {
    Dropped,
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DragError {
    #[error("Dragging files out of the window isn't available on this system. Use Copy or Show in folder instead.")]
    Unsupported,
    /// Nothing started: a path or the preview was not usable.
    #[error("{0}")]
    Invalid(String),
    #[error("The drag could not start: {0}")]
    Failed(String),
}

/// Starts dragging `paths` (absolute paths of existing files) with `preview_png` (a PNG of at
/// most [`DRAG_PREVIEW_EDGE`] pixels per side works best) as the picture under the pointer.
/// `window` is the app window (`eframe::Frame` in `App::ui`). Call it on the UI thread while the
/// primary button is down. `on_end` reports the end of the drag:
/// - Windows: this call blocks inside `DoDragDrop` (the OS's modal drag loop; the window keeps
///   its last frame) until the drop or cancel, and `on_end` runs before it returns.
/// - macOS: this call returns at once; `on_end` runs later on the main thread.
/// - Linux: [`DragError::Unsupported`], nothing starts.
///
/// The target copies the files; ours stay where they are. Everything is checked first, and a
/// panic inside the drag crate (it has `expect`s) is caught and reported as [`DragError::Failed`].
pub fn start_drag<W, F>(window: &W, paths: &[PathBuf], preview_png: Vec<u8>, on_end: F) -> Result<(), DragError>
where
    W: raw_window_handle::HasWindowHandle,
    F: Fn(DragOutcome) + Send + 'static,
{
    if !DRAG_SUPPORTED {
        return Err(DragError::Unsupported);
    }
    let files = checked(paths, &preview_png)?;
    os::start(window, files, preview_png, on_end)
}

/// The paths, if all of them are absolute paths of existing files and the preview is a PNG of a
/// sensible size. drag 2.1 panics on a file that vanished (Windows) and on bytes that are not an
/// image (macOS).
fn checked(paths: &[PathBuf], preview_png: &[u8]) -> Result<Vec<PathBuf>, DragError> {
    if paths.is_empty() {
        return Err(DragError::Invalid("Nothing to drag.".to_owned()));
    }
    if paths.len() > MAX_FILES {
        return Err(DragError::Invalid(format!("Too many files to drag at once (at most {MAX_FILES}).")));
    }
    if let Some(bad) = paths.iter().find(|path| !path.is_absolute() || !path.is_file()) {
        return Err(DragError::Invalid(format!("Not an existing file: {}", bad.display())));
    }
    match png_size(preview_png) {
        Some((width, height)) if (1..=MAX_PREVIEW_SIDE).contains(&width) && (1..=MAX_PREVIEW_SIDE).contains(&height) => Ok(paths.to_vec()),
        Some((width, height)) => Err(DragError::Invalid(format!("The drag preview is {width} × {height}; at most {MAX_PREVIEW_SIDE} per side."))),
        None => Err(DragError::Invalid("The drag preview is not a PNG.".to_owned())),
    }
}

/// Width and height from a PNG's header (signature, then the IHDR chunk).
fn png_size(bytes: &[u8]) -> Option<(u32, u32)> {
    const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
    let header = bytes.strip_prefix(SIGNATURE)?;
    if header.len() < 16 || header[..4] != [0, 0, 0, 13] || &header[4..8] != b"IHDR" {
        return None;
    }
    let number = |at: usize| header.get(at..at + 4).and_then(|four| four.try_into().ok()).map(u32::from_be_bytes);
    Some((number(8)?, number(12)?))
}

#[cfg(any(windows, target_os = "macos"))]
mod os {
    use std::path::PathBuf;

    use super::{DragError, DragOutcome};

    pub fn start<W, F>(window: &W, files: Vec<PathBuf>, preview_png: Vec<u8>, on_end: F) -> Result<(), DragError>
    where
        W: raw_window_handle::HasWindowHandle,
        F: Fn(DragOutcome) + Send + 'static,
    {
        let started = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            ::drag::start_drag(
                window,
                ::drag::DragItem::Files(files),
                ::drag::Image::Raw(preview_png),
                move |result, _pointer| {
                    on_end(match result {
                        ::drag::DragResult::Dropped => DragOutcome::Dropped,
                        ::drag::DragResult::Cancel => DragOutcome::Cancelled,
                    });
                },
                // DragMode::Copy: the target copies, our file stays.
                ::drag::Options::default(),
            )
        }));
        match started {
            Ok(Ok(())) => Ok(()),
            Ok(Err(error)) => Err(DragError::Failed(error.to_string())),
            Err(_) => Err(DragError::Failed("the drag stopped unexpectedly".to_owned())),
        }
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod os {
    use std::path::PathBuf;

    use super::{DragError, DragOutcome};

    pub fn start<W, F>(_window: &W, _files: Vec<PathBuf>, _preview_png: Vec<u8>, _on_end: F) -> Result<(), DragError>
    where
        W: raw_window_handle::HasWindowHandle,
        F: Fn(DragOutcome) + Send + 'static,
    {
        Err(DragError::Unsupported)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A window handle that is not a window: every check must refuse before it is used.
    struct NoWindow;

    impl raw_window_handle::HasWindowHandle for NoWindow {
        fn window_handle(&self) -> Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError> {
            Err(raw_window_handle::HandleError::Unavailable)
        }
    }

    /// The smallest header `png_size` reads: signature and IHDR.
    fn png_header(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
        bytes.extend_from_slice(&[0, 0, 0, 13]);
        bytes.extend_from_slice(b"IHDR");
        bytes.extend_from_slice(&width.to_be_bytes());
        bytes.extend_from_slice(&height.to_be_bytes());
        bytes.extend_from_slice(&[8, 6, 0, 0, 0]);
        bytes
    }

    fn refused(paths: &[PathBuf], preview: Vec<u8>) -> bool {
        matches!(start_drag(&NoWindow, paths, preview, |_| {}), Err(DragError::Invalid(_) | DragError::Unsupported))
    }

    #[test]
    fn the_preview_size_is_read_from_the_png_header() {
        assert_eq!(png_size(&png_header(96, 64)), Some((96, 64)));
        assert_eq!(png_size(b"GIF89a"), None);
        assert_eq!(png_size(&png_header(96, 64)[..20]), None, "cut short");
        let mut wrong_chunk = png_header(96, 64);
        wrong_chunk[12..16].copy_from_slice(b"IDAT");
        assert_eq!(png_size(&wrong_chunk), None);
    }

    #[test]
    fn nothing_starts_without_existing_absolute_files_and_a_usable_preview() {
        let file = std::env::temp_dir().join(format!("superimage-drag-{}.png", crate::random_id()));
        std::fs::write(&file, png_header(4, 4)).unwrap();
        let good = || png_header(DRAG_PREVIEW_EDGE, DRAG_PREVIEW_EDGE);
        let cases = [
            (Vec::new(), good()),
            (vec![file.with_file_name("missing.png")], good()),
            (vec![PathBuf::from("relative.png")], good()),
            (vec![std::env::temp_dir()], good()),
            (vec![file.clone()], b"not a png".to_vec()),
            (vec![file.clone()], png_header(0, 10)),
            (vec![file.clone()], png_header(4096, 4096)),
        ];
        for (paths, preview) in cases {
            assert!(refused(&paths, preview), "{paths:?}");
        }
        assert!(checked(std::slice::from_ref(&file), &good()).is_ok(), "the checks pass a real file and a small PNG");
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn linux_says_unsupported_before_anything_else() {
        let outcome = start_drag(&NoWindow, &[], Vec::new(), |_| {});
        if DRAG_SUPPORTED {
            assert!(matches!(outcome, Err(DragError::Invalid(_))));
        } else {
            assert_eq!(outcome, Err(DragError::Unsupported));
        }
    }
}
