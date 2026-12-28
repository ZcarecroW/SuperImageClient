#![forbid(unsafe_code)]

//! Repository tasks, run as `cargo xtask <task>`.
//!
//! - `ci`: the gate. Format check, layers, clippy with warnings as errors, tests. Stops at the
//!   first failure. Run it before calling work done.
//! - `layers`: checks the crate layering below.
//! - `tidy`: removes the folders that tests left in the temporary folder (`ci` ends with it).
//! - `icons`: renders `assets/app-icon/superimage.svg` to PNGs (16-1024 px) and a Windows `.ico`.

use std::process::{Command, ExitCode};

/// Each workspace crate and its layer. A crate depends only on strictly lower layers; a crate
/// missing from the table is an error, so a new crate has to be placed deliberately.
const LAYERS: &[(&str, u8)] = &[
    ("superimage-core", 0),
    ("superimage-api", 1),
    ("superimage-library", 1),
    ("superimage-claude", 1),
    ("superimage-platform", 1),
    ("superimage-engine", 2),
    ("superimage-automation", 3),
    ("superimage-ui-egui", 4),
];
/// Binaries and tools: they sit on top and may depend on anything.
const EXEMPT: &[&str] = &["superimage", "superimage-cli", "xtask"];
/// Window and UI crates, allowed only from this layer up. This keeps the engine usable from the
/// CLI, tests and a web build.
const UI_CRATES: &[&str] = &["egui", "eframe", "winit", "rfd"];
const UI_MIN_LAYER: u8 = 4;

fn main() -> ExitCode {
    let task = std::env::args().nth(1);
    let ok = match task.as_deref() {
        Some("ci") => ci(),
        Some("layers") => report("layers", layers()),
        Some("tidy") => tidy(),
        Some("icons") => report("icons", icons()),
        _ => {
            eprintln!("Usage: cargo xtask <ci|layers|tidy|icons>");
            return ExitCode::from(2);
        }
    };
    if ok { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

fn ci() -> bool {
    let steps: [(&str, &dyn Fn() -> bool); 5] = [
        ("fmt", &|| cargo(&["fmt", "--all", "--", "--check"])),
        ("layers", &|| report("layers", layers())),
        ("clippy", &|| cargo(&["clippy", "--workspace", "--all-targets", "--", "-D", "warnings"])),
        ("test", &|| cargo(&["test", "--workspace"])),
        ("tidy", &tidy),
    ];
    for (name, step) in steps {
        println!("==> {name}");
        if !step() {
            println!("FAIL {name}");
            return false;
        }
    }
    println!("ok: every step passed");
    true
}

/// Removes what tests left in the temporary folder: a window's threads can still hold its files when
/// a test ends, and Windows does not delete open files. Only names that tests make up.
fn tidy() -> bool {
    const TESTS: [&str; 12] = [
        "superimage-api-it-",
        "superimage-claude-fake-",
        "superimage-claude-locate-",
        "superimage-cli-test-",
        "superimage-control-test-",
        "superimage-engine-test-",
        "superimage-exe-test-",
        "superimage-mcp-test-",
        "superimage-platform-",
        "superimage-ui-test-",
        "superimage-updater-test",
        "superimage-watch-unit-",
    ];
    let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) else { return true };
    let (mut gone, mut stay) = (0, 0);
    for entry in entries.filter_map(Result::ok) {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !TESTS.iter().any(|test| name.starts_with(test)) {
            continue;
        }
        let path = entry.path();
        let removed = if path.is_dir() { std::fs::remove_dir_all(&path) } else { std::fs::remove_file(&path) };
        if removed.is_ok() { gone += 1 } else { stay += 1 }
    }
    println!("{gone} test folder(s) removed{}", if stay > 0 { format!(", {stay} still in use") } else { String::new() });
    true
}

fn cargo(args: &[&str]) -> bool {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());
    Command::new(cargo).args(args).status().is_ok_and(|status| status.success())
}

fn report(name: &str, result: Result<(), Vec<String>>) -> bool {
    match result {
        Ok(()) => true,
        Err(problems) => {
            for problem in problems {
                eprintln!("{name}: {problem}");
            }
            false
        }
    }
}

fn layer_of(name: &str) -> Option<u8> {
    LAYERS.iter().find(|(krate, _)| *krate == name).map(|(_, layer)| *layer)
}

fn layers() -> Result<(), Vec<String>> {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());
    let output = Command::new(cargo).args(["metadata", "--no-deps", "--format-version", "1"]).output().map_err(|error| vec![error.to_string()])?;
    let metadata: serde_json::Value = serde_json::from_slice(&output.stdout).map_err(|error| vec![error.to_string()])?;
    let mut problems = Vec::new();
    for package in metadata["packages"].as_array().into_iter().flatten() {
        let name = package["name"].as_str().unwrap_or_default();
        if EXEMPT.contains(&name) {
            continue;
        }
        let Some(layer) = layer_of(name) else {
            problems.push(format!("{name} is not in the LAYERS table (xtask/src/main.rs)"));
            continue;
        };
        for dependency in package["dependencies"].as_array().into_iter().flatten() {
            let dep = dependency["name"].as_str().unwrap_or_default();
            if let Some(dep_layer) = layer_of(dep)
                && dep_layer >= layer
            {
                problems.push(format!("{name} (layer {layer}) depends on {dep} (layer {dep_layer})"));
            }
            let is_ui = UI_CRATES.iter().any(|ui| dep == *ui || dep.starts_with(&format!("{ui}_")) || dep.starts_with(&format!("{ui}-")));
            if is_ui && layer < UI_MIN_LAYER {
                problems.push(format!("{name} (layer {layer}) depends on the UI crate {dep}"));
            }
        }
    }
    if problems.is_empty() { Ok(()) } else { Err(problems) }
}

/// PNG sizes rendered from the icon master (Linux hicolor, Windows .ico, macOS .icns, docs).
const ICON_SIZES: &[u32] = &[16, 20, 24, 32, 40, 48, 64, 128, 256, 512, 1024];
/// Sizes packed into the Windows .ico.
const ICO_SIZES: &[u32] = &[16, 20, 24, 32, 40, 48, 64, 128, 256];

fn icons() -> Result<(), Vec<String>> {
    use resvg::{tiny_skia, usvg};
    let dir = std::path::Path::new("assets/app-icon");
    let svg = std::fs::read_to_string(dir.join("superimage.svg")).map_err(|error| vec![error.to_string()])?;
    let tree = usvg::Tree::from_str(&svg, &usvg::Options::default(), &usvg::Resolvers::default()).map_err(|error| vec![error.to_string()])?;
    let mut ico_images = Vec::new();
    for &size in ICON_SIZES {
        let mut pixmap = tiny_skia::Pixmap::new(size, size).ok_or_else(|| vec![format!("no pixmap for {size}")])?;
        let scale = size as f32 / tree.size().width();
        resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
        let png = pixmap.encode_png().map_err(|error| vec![error.to_string()])?;
        std::fs::write(dir.join(format!("superimage-{size}.png")), &png).map_err(|error| vec![error.to_string()])?;
        if ICO_SIZES.contains(&size) {
            ico_images.push((size, png));
        }
    }
    // ICO with PNG entries: a 6-byte header, a 16-byte directory entry per image, then the PNGs.
    let mut ico = vec![0u8, 0, 1, 0];
    ico.extend((ico_images.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * ico_images.len() as u32;
    for (size, png) in &ico_images {
        let side = if *size >= 256 { 0 } else { *size as u8 };
        ico.extend([side, side, 0, 0]);
        ico.extend(1u16.to_le_bytes());
        ico.extend(32u16.to_le_bytes());
        ico.extend((png.len() as u32).to_le_bytes());
        ico.extend(offset.to_le_bytes());
        offset += png.len() as u32;
    }
    for (_, png) in &ico_images {
        ico.extend(png);
    }
    std::fs::write(dir.join("superimage.ico"), ico).map_err(|error| vec![error.to_string()])?;
    println!("rendered {} PNGs and superimage.ico", ICON_SIZES.len());
    Ok(())
}
