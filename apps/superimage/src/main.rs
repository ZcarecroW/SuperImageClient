#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![forbid(unsafe_code)]

//! SuperImage Studio's desktop binary: arguments, logging, the window, the control channel for
//! agents, and the platform services (file pickers). Everything else lives in the crates.

use std::process::ExitCode;

use superimage_engine::{RealOptions, Role, Session, real_services, use_library_folder};
use superimage_ui_egui::{APP_ID, APP_NAME, App, Platform, window};

const DEFAULT_SIZE: [f32; 2] = [1440.0, 900.0];
const MIN_SIZE: [f32; 2] = [960.0, 600.0];
const USAGE: &str = "Usage: superimage [--version] [--help] [--no-control]";

fn main() -> ExitCode {
    let mut control = true;
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            // `--version` answers without opening a window, so installers and scripts can ask.
            "--version" | "-V" => {
                println!("{APP_NAME} {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            "--help" | "-h" => {
                println!(
                    "{USAGE}\n\n--no-control  do not open the local control channel that superimage-cli and Claude Code use to drive the window"
                );
                return ExitCode::SUCCESS;
            }
            "--no-control" => control = false,
            other => {
                eprintln!("error: unknown argument {other}\n{USAGE}");
                return ExitCode::from(2);
            }
        }
    }

    let launched = std::time::Instant::now();
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn,superimage=info")).format_timestamp_millis().init();

    // One window per library: a second start brings the running one to the front and ends. Two
    // windows would overwrite each other's settings, form and queue, and fight over the channel.
    let data = superimage_platform::app_dirs().data;
    if show_running(&data) {
        return ExitCode::SUCCESS;
    }
    // A second start right after the first (an impatient double click) finds no window yet, but
    // the lock: it waits for that window. The lock ends with the process, however it ends.
    let _only = match only_instance(&data) {
        Ok(lock) => lock,
        Err(Running) => {
            for _ in 0..40 {
                std::thread::sleep(std::time::Duration::from_millis(250));
                if show_running(&data) {
                    return ExitCode::SUCCESS;
                }
            }
            return cannot_start(&format!(
                "{APP_NAME} is already running, but its window does not answer. End it (in the Task Manager), then start it again."
            ));
        }
    };
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        log::error!("internal error: {info}");
        previous(info);
    }));

    let cli_exe = superimage_platform::current_exe_sibling("superimage-cli");
    let services = loop {
        match real_services(RealOptions { cli_exe: cli_exe.clone(), background: true, role: Role::App }) {
            Ok(services) => break services,
            Err(error) if try_again(&error) => {}
            Err(_) => return ExitCode::FAILURE,
        }
    };
    let data_dir = services.data_dir.clone();
    log::debug!("startup: services ready after {} ms", launched.elapsed().as_millis());
    let session = Session::open(services);
    log::debug!("startup: session open after {} ms", launched.elapsed().as_millis());

    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../../../assets/app-icon/superimage-256.png")).ok();
    let mut viewport =
        egui::ViewportBuilder::default().with_title(APP_NAME).with_app_id(APP_ID).with_inner_size(DEFAULT_SIZE).with_min_inner_size(MIN_SIZE);
    if let Some(icon) = icon {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions { viewport: window::chromeless(viewport), persist_window: true, ..Default::default() };
    let result = eframe::run_native(
        APP_ID,
        options,
        Box::new(move |cc| {
            superimage_ui_egui::theme::install_fonts(&cc.egui_ctx);
            let ctx = cc.egui_ctx.clone();
            let (server, requests) = if control {
                match superimage_automation::ControlServer::start(&data_dir, Box::new(move || ctx.request_repaint())) {
                    Ok((server, requests)) => (Some(server), Some(requests)),
                    Err(error) => {
                        log::warn!("the control channel is off: {error}");
                        (None, None)
                    }
                }
            } else {
                (None, None)
            };
            let mut app = App::new(cc, session, platform(), requests);
            // It stops, and removes its files, when the window closes.
            if let Some(server) = server {
                app.keep(server);
            }
            log::debug!("startup: window and app ready after {} ms", launched.elapsed().as_millis());
            Ok(Box::new(app))
        }),
    );
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => cannot_start(&format!("The window could not be opened: {error}")),
    }
}

/// Says why the app does not start. A release build has no console: without a message box it would
/// just not appear, and nobody would know why.
fn cannot_start(problem: &str) -> ExitCode {
    eprintln!("error: {problem}");
    rfd::MessageDialog::new().set_level(rfd::MessageLevel::Error).set_title(APP_NAME).set_description(problem).show();
    ExitCode::FAILURE
}

/// The library could not be opened: asks whether to try again (its drive was plugged in), to use
/// another folder, or to give up.
fn try_again(problem: &str) -> bool {
    eprintln!("error: {problem}");
    let question = format!(
        "{problem}\n\nIf the folder is on a drive or a network share, connect it first.\n\nYes: try again\nNo: choose another library folder\nCancel: quit"
    );
    let answer = rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Error)
        .set_title(APP_NAME)
        .set_description(question)
        .set_buttons(rfd::MessageButtons::YesNoCancel)
        .show();
    match answer {
        rfd::MessageDialogResult::Yes => true,
        rfd::MessageDialogResult::No => match rfd::FileDialog::new().set_title("Library folder").pick_folder() {
            Some(folder) => match use_library_folder(&folder) {
                Ok(()) => true,
                Err(error) => {
                    let _ = cannot_start(&error);
                    false
                }
            },
            // Not chosen after all: the question again.
            None => true,
        },
        _ => false,
    }
}

/// Brings a window that is already open to the front. Returns whether there is one.
fn show_running(data: &std::path::Path) -> bool {
    let Ok(mut running) = superimage_automation::ControlClient::connect(data) else { return false };
    let _ = running.set_timeout(std::time::Duration::from_secs(5));
    let shown = running.call("ui.show", serde_json::json!({}));
    log::info!("{APP_NAME} is already running; brought it to the front ({})", if shown.is_ok() { "done" } else { "it did not answer" });
    true
}

/// Another window holds the lock.
struct Running;

/// The lock that only one window holds at a time (`None` on a drive without file locks).
fn only_instance(data: &std::path::Path) -> Result<Option<std::fs::File>, Running> {
    let lock = std::fs::create_dir_all(data)
        .and_then(|()| std::fs::File::options().create(true).truncate(false).write(true).open(data.join("app.lock")))
        .map_err(std::fs::TryLockError::Error)
        .and_then(|file| file.try_lock().map(|()| file));
    match lock {
        Ok(file) => Ok(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => Err(Running),
        Err(std::fs::TryLockError::Error(error)) => {
            log::warn!("cannot lock {}: {error}", data.display());
            Ok(None)
        }
    }
}

fn platform() -> Platform {
    let images = || rfd::FileDialog::new().add_filter("Images", &["png", "jpg", "jpeg", "webp"]);
    Platform {
        pick_images: Some(Box::new(
            move |many| if many { images().pick_files().unwrap_or_default() } else { images().pick_file().into_iter().collect() },
        )),
        pick_folder: Some(Box::new(|| rfd::FileDialog::new().pick_folder())),
        pick_save: Some(Box::new(|name, extension| {
            rfd::FileDialog::new().add_filter(extension.to_uppercase(), &[extension]).set_file_name(name).save_file()
        })),
        desktop: true,
    }
}
