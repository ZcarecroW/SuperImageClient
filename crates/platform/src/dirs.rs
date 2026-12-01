//! Where the app keeps its files.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use directories::{ProjectDirs, UserDirs};

use crate::{APP_NAME, ENV_CONFIG_DIR, ENV_DATA_DIR};

/// The marker file next to the executable that turns on portable mode.
const PORTABLE_MARKER: &str = "portable";
/// In portable mode config, data and cache live in this folder next to the executable.
const PORTABLE_DIR: &str = "superimage-data";

/// The app's folders.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppDirs {
    /// settings.json.
    pub config: PathBuf,
    /// library.sqlite, workspace.json, jobs.
    pub data: PathBuf,
    /// Downloaded previews (model images), safe to delete.
    pub cache: PathBuf,
    /// The default library folder: `<Pictures>/SuperImage Studio`.
    pub default_library: PathBuf,
}

/// The app's folders for this user. Nothing is created: callers create what they write to.
///
/// In order of precedence:
/// 1. `SUPERIMAGE_CONFIG_DIR` sets `config`; `SUPERIMAGE_DATA_DIR` sets `data` and puts `cache`
///    in `<data>/cache`. Empty values are ignored; relative ones are made absolute against the
///    current folder.
/// 2. A file named `portable` next to the executable puts config, data and cache in
///    `<exe folder>/superimage-data/{config,data,cache}`.
/// 3. The OS folders for `io.github.zcarecrow.superimage`:
///    - Windows: config `%APPDATA%\zcarecrow\superimage\config` (roams with the profile),
///      data `%LOCALAPPDATA%\zcarecrow\superimage\data`, cache `%LOCALAPPDATA%\zcarecrow\superimage\cache`.
///    - macOS: config and data `~/Library/Application Support/io.github.zcarecrow.superimage`
///      (the same folder), cache `~/Library/Caches/io.github.zcarecrow.superimage`.
///    - Linux: `$XDG_CONFIG_HOME/superimage` (`~/.config/superimage`), `$XDG_DATA_HOME/superimage`
///      (`~/.local/share/superimage`), `$XDG_CACHE_HOME/superimage` (`~/.cache/superimage`).
///    - Without a home folder: `<temp>/superimage/{config,data,cache}` (logged as a warning).
///
/// `default_library` is `<Pictures>/SuperImage Studio` (the user's Pictures folder on every OS;
/// on Linux `XDG_PICTURES_DIR`), or `<data>/library` when there is no Pictures folder.
pub fn app_dirs() -> AppDirs {
    let os = ProjectDirs::from("io.github", "zcarecrow", "superimage").map(|project| OsDirs {
        config: project.config_dir().to_path_buf(),
        data: project.data_local_dir().to_path_buf(),
        cache: project.cache_dir().to_path_buf(),
    });
    resolve(Inputs {
        config_env: std::env::var_os(ENV_CONFIG_DIR),
        data_env: std::env::var_os(ENV_DATA_DIR),
        portable_root: portable_root(),
        os,
        pictures: UserDirs::new().and_then(|user| user.picture_dir().map(Path::to_path_buf)),
    })
}

/// Folders the OS suggests for this app.
struct OsDirs {
    config: PathBuf,
    data: PathBuf,
    cache: PathBuf,
}

/// Everything [`app_dirs`] reads from the environment, so the rules can be tested without
/// touching process-wide state.
struct Inputs {
    config_env: Option<OsString>,
    data_env: Option<OsString>,
    /// `<exe folder>/superimage-data` when the portable marker exists.
    portable_root: Option<PathBuf>,
    os: Option<OsDirs>,
    pictures: Option<PathBuf>,
}

fn resolve(inputs: Inputs) -> AppDirs {
    let base = if let Some(root) = inputs.portable_root {
        OsDirs { config: root.join("config"), data: root.join("data"), cache: root.join("cache") }
    } else if let Some(os) = inputs.os {
        os
    } else {
        let root = std::env::temp_dir().join("superimage");
        log::warn!("No home folder found; settings and data go to {} and may be lost", root.display());
        OsDirs { config: root.join("config"), data: root.join("data"), cache: root.join("cache") }
    };
    let config = override_dir(inputs.config_env).unwrap_or(base.config);
    let (data, cache) = match override_dir(inputs.data_env) {
        Some(data) => {
            let cache = data.join("cache");
            (data, cache)
        }
        None => (base.data, base.cache),
    };
    let default_library = match inputs.pictures {
        Some(pictures) => pictures.join(APP_NAME),
        None => data.join("library"),
    };
    AppDirs { config, data, cache, default_library }
}

/// An environment override, or `None` when it is unset, empty or only white space.
fn override_dir(value: Option<OsString>) -> Option<PathBuf> {
    let value = value?;
    if value.is_empty() || value.to_str().is_some_and(|text| text.trim().is_empty()) {
        return None;
    }
    let path = PathBuf::from(value);
    Some(std::path::absolute(&path).unwrap_or(path))
}

fn portable_root() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let folder = exe.parent()?;
    folder.join(PORTABLE_MARKER).is_file().then(|| folder.join(PORTABLE_DIR))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root() -> PathBuf {
        std::env::temp_dir().join("superimage-dirs-test")
    }

    fn os_dirs() -> OsDirs {
        OsDirs { config: root().join("os-config"), data: root().join("os-data"), cache: root().join("os-cache") }
    }

    fn inputs() -> Inputs {
        Inputs { config_env: None, data_env: None, portable_root: None, os: Some(os_dirs()), pictures: Some(root().join("Pictures")) }
    }

    #[test]
    fn data_override_moves_the_cache_but_not_the_config() {
        let data = root().join("custom-data");
        let dirs = resolve(Inputs { data_env: Some(data.clone().into()), ..inputs() });
        assert_eq!(dirs.data, data);
        assert_eq!(dirs.cache, data.join("cache"));
        assert_eq!(dirs.config, os_dirs().config);
    }

    #[test]
    fn config_override_leaves_data_and_cache_alone() {
        let config = root().join("custom-config");
        let dirs = resolve(Inputs { config_env: Some(config.clone().into()), ..inputs() });
        assert_eq!(dirs.config, config);
        assert_eq!((dirs.data, dirs.cache), (os_dirs().data, os_dirs().cache));
    }

    #[test]
    fn empty_overrides_are_ignored() {
        let dirs = resolve(Inputs { config_env: Some("".into()), data_env: Some("  ".into()), ..inputs() });
        assert_eq!(dirs, resolve(inputs()));
    }

    #[test]
    fn relative_overrides_become_absolute() {
        let dirs = resolve(Inputs { data_env: Some("relative-data".into()), ..inputs() });
        assert!(dirs.data.is_absolute(), "{}", dirs.data.display());
        assert!(dirs.data.ends_with("relative-data"));
    }

    #[test]
    fn portable_mode_keeps_everything_beside_the_executable_unless_overridden() {
        let portable = root().join("app").join(PORTABLE_DIR);
        let dirs = resolve(Inputs { portable_root: Some(portable.clone()), ..inputs() });
        for dir in [&dirs.config, &dirs.data, &dirs.cache] {
            assert!(dir.starts_with(&portable), "{}", dir.display());
        }
        assert_ne!(dirs.config, dirs.data);
        assert_ne!(dirs.data, dirs.cache);

        let config = root().join("explicit-config");
        let dirs = resolve(Inputs { portable_root: Some(portable.clone()), config_env: Some(config.clone().into()), ..inputs() });
        assert_eq!(dirs.config, config);
        assert!(dirs.data.starts_with(&portable));
    }

    #[test]
    fn library_goes_to_pictures_or_else_under_data() {
        let with_pictures = resolve(inputs());
        assert_eq!(with_pictures.default_library, root().join("Pictures").join(APP_NAME));

        let data = root().join("custom-data");
        let without = resolve(Inputs { pictures: None, data_env: Some(data.clone().into()), ..inputs() });
        assert_eq!(without.default_library, data.join("library"));
    }

    #[test]
    fn without_a_home_folder_everything_still_has_a_distinct_place() {
        let dirs = resolve(Inputs { os: None, pictures: None, ..inputs() });
        assert_ne!(dirs.config, dirs.data);
        assert_ne!(dirs.data, dirs.cache);
        assert!(dirs.default_library.starts_with(&dirs.data));
    }
}
