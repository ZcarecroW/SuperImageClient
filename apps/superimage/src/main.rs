#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![forbid(unsafe_code)]

//! SuperImage Studio's desktop binary: arguments, logging, the window, the control channel for
//! agents, and the platform services (file pickers). Everything else lives in the crates.

use std::process::ExitCode;

use superimage_engine::{RealOptions, Role, Session, real_services};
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
            eprintln!("error: {APP_NAME} is already running (it did not answer)");
            return ExitCode::FAILURE;
        }
    };
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        log::error!("internal error: {info}");
        previous(info);
    }));

    let cli_exe = superimage_platform::current_exe_sibling("superimage-cli");
    let services = match real_services(RealOptions { cli_exe, background: true, role: Role::App }) {
        Ok(services) => services,
        Err(error) => {
            eprintln!("error: {error}");
            return ExitCode::FAILURE;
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
            let app = App::new(cc, session, platform(), requests);
            log::debug!("startup: window and app ready after {} ms", launched.elapsed().as_millis());
            Ok(Box::new(Hosted { app, _server: server }))
        }),
    );
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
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

/// The app plus the control server, which stops (and removes its files) when the window closes.
struct Hosted {
    app: App,
    _server: Option<superimage_automation::ControlServer>,
}

impl eframe::App for Hosted {
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.app.logic(ctx, frame);
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.app.ui(ui, frame);
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        self.app.save(storage);
    }

    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        self.app.clear_color(visuals)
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
