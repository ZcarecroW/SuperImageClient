//! Finding executables: tools on the PATH and the app's own helper binaries.

use std::path::{Component, Path, PathBuf};

/// Finds an executable by name: first on the PATH, then in `extra_dirs` (install folders that a
/// GUI app's PATH may lack). The current folder is never searched.
/// - Windows: `PATHEXT` applies, so `"claude"` finds `claude.exe` or `claude.cmd` (an
///   extension-less npm shell shim is skipped).
/// - macOS: apps started from Finder or the Dock get launchd's short PATH
///   (`/usr/bin:/bin:/usr/sbin:/sbin`), so pass Homebrew and user folders in `extra_dirs`.
/// - Linux: the PATH of the session that started the app.
///
/// Folders whose names cannot be part of a PATH list (they contain `;` on Windows or `:`
/// elsewhere) are skipped.
pub fn find_on_path(name: &str, extra_dirs: &[PathBuf]) -> Option<PathBuf> {
    if name.trim().is_empty() {
        return None;
    }
    if let Ok(found) = which::which_global(name) {
        return Some(found);
    }
    let usable = extra_dirs.iter().filter(|dir| std::env::join_paths([dir]).is_ok());
    let joined = std::env::join_paths(usable).ok()?;
    if joined.is_empty() {
        return None;
    }
    which::which_in_global(name, Some(joined)).ok()?.next()
}

/// Finds a program that ships beside the running executable, e.g. `superimage-cli`
/// (`superimage-cli.exe` on Windows). Looks in the executable's folder, in the folder of the
/// executable with symbolic links resolved, and on macOS in `Contents/MacOS` of the `.app` bundle
/// the executable belongs to. `name` is a bare file name; anything with a path separator is
/// refused.
pub fn current_exe_sibling(name: &str) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    sibling_of(&exe, name)
}

fn sibling_of(exe: &Path, name: &str) -> Option<PathBuf> {
    let mut parts = Path::new(name).components();
    if !matches!((parts.next(), parts.next()), (Some(Component::Normal(_)), None)) {
        return None;
    }
    let suffix = std::env::consts::EXE_SUFFIX;
    let mut file_names = Vec::new();
    if !suffix.is_empty() && !name.to_ascii_lowercase().ends_with(suffix) {
        file_names.push(format!("{name}{suffix}"));
    }
    file_names.push(name.to_owned());

    let mut exes = vec![exe.to_path_buf()];
    if let Ok(real) = std::fs::canonicalize(exe) {
        exes.push(real);
    }
    let mut folders: Vec<PathBuf> = Vec::new();
    for exe in &exes {
        let candidates = [exe.parent().map(Path::to_path_buf), if cfg!(target_os = "macos") { bundle_executables(exe) } else { None }];
        for folder in candidates.into_iter().flatten() {
            if !folders.contains(&folder) {
                folders.push(folder);
            }
        }
    }
    folders.iter().flat_map(|folder| file_names.iter().map(move |file| folder.join(file))).find(|candidate| candidate.is_file())
}

/// `<X.app>/Contents/MacOS` for a path inside a macOS app bundle (helpers may live in
/// `Contents/Resources` or `Contents/Helpers`).
fn bundle_executables(exe: &Path) -> Option<PathBuf> {
    let bundle = exe.ancestors().find(|ancestor| ancestor.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("app")))?;
    Some(bundle.join("Contents").join("MacOS"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_a_helper_beside_the_executable_but_never_outside_its_folder() {
        let folder = std::env::temp_dir().join(format!("superimage-exe-test-{}", crate::random_id()));
        std::fs::create_dir_all(&folder).unwrap();
        let helper = folder.join(format!("helper{}", std::env::consts::EXE_SUFFIX));
        std::fs::write(&helper, b"").unwrap();
        std::fs::write(folder.join("data.txt"), b"").unwrap();
        let exe = folder.join("app");

        assert_eq!(sibling_of(&exe, "helper"), Some(helper.clone()));
        assert_eq!(sibling_of(&exe, &format!("helper{}", std::env::consts::EXE_SUFFIX)), Some(helper));
        assert_eq!(sibling_of(&exe, "missing"), None);
        for escaping in ["", "..", ".", "../data.txt", "sub/helper", "/data.txt"] {
            assert_eq!(sibling_of(&exe, escaping), None, "{escaping:?}");
        }
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn bundle_helpers_point_at_contents_macos() {
        let inside = Path::new("/Applications/SuperImage Studio.app/Contents/Resources/bin/tool");
        assert_eq!(bundle_executables(inside), Some(PathBuf::from("/Applications/SuperImage Studio.app/Contents/MacOS")));
        assert_eq!(bundle_executables(Path::new("/usr/local/bin/superimage")), None);
    }

    #[test]
    fn path_search_falls_back_to_the_extra_folders() {
        let folder = std::env::temp_dir().join(format!("superimage-which-test-{}", crate::random_id()));
        std::fs::create_dir_all(&folder).unwrap();
        // A name no PATH holds; on Windows `.cmd` is in PATHEXT, elsewhere the file must be executable.
        let name = format!("superimage-which-{}", crate::random_id());
        #[cfg(windows)]
        let tool = folder.join(format!("{name}.cmd"));
        #[cfg(not(windows))]
        let tool = folder.join(&name);
        std::fs::write(&tool, b"@echo off\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        assert_eq!(find_on_path(&name, &[]), None);
        let found = find_on_path(&name, &[folder.join("absent"), folder.clone()]).unwrap();
        assert_eq!(std::fs::canonicalize(found).unwrap(), std::fs::canonicalize(&tool).unwrap());
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
