//! The cloud tab's sync dialog and folder download, Create's cloud folder and the cache in
//! Settings → Library, driven through the accessibility tree.

use egui::accesskit::Role;
use egui_kittest::kittest::{By, Queryable as _};
use superimage_api::Api as _;
use superimage_core::LibraryQuery;
use superimage_library::DiskCache;
use superimage_ui_egui::app::Page;
use superimage_ui_egui::pages::settings::Section;

use crate::fixture::{temp_dir, with_api, with_images};
use crate::{duplicate_control_names, settle};

fn cloud_tab(session: superimage_engine::Session) -> egui_kittest::Harness<'static, superimage_ui_egui::App> {
    let mut harness = crate::harness(session);
    harness.state_mut().go(Page::Library);
    harness.run_steps(2);
    harness.get_by_label("Supermachine cloud").click();
    settle(&mut harness);
    harness.run_steps(2);
    harness
}

#[test]
fn a_sync_connection_made_in_the_cloud_tab_copies_the_cloud_folders_into_a_folder() {
    let (session, api) = with_api();
    let trips = api.create_folder("Trips").unwrap().id;
    api.seed_image(Some(&trips), "a lighthouse");
    api.seed_image(Some(&trips), "a harbour");
    let mut harness = cloud_tab(session);
    harness.get_by_label("Sync settings…").click();
    harness.run_steps(2);
    harness.get_by_label("No sync connections yet");
    harness.get_by_label("Add connection…").click();
    // The dialog grows and centres itself again: let it settle before clicking inside it.
    harness.run();
    assert_eq!(duplicate_control_names(&harness), Vec::<String>::new(), "in the connection form");
    harness.get_by_label("A folder").click();
    harness.run();
    let target = temp_dir().join("synced");
    harness.get_by_label("Folder on this computer").focus();
    harness.run();
    harness.get_by_label("Folder on this computer").type_text(&target.to_string_lossy());
    harness.run();
    harness.get_by_label("Sync automatically").click();
    harness.run();
    harness.get_by_label("Add and sync").click();
    settle(&mut harness);
    harness.run_steps(2);
    let connections = harness.state().session.sync_connections();
    assert_eq!(connections.len(), 1);
    assert!(!connections[0].auto, "the switch was turned off");
    let copied: Vec<_> = std::fs::read_dir(target.join("Trips")).map(|entries| entries.flatten().collect()).unwrap_or_default();
    assert_eq!(copied.len(), 2, "both pictures were copied into the Trips subfolder");
    // The list shows the connection with its own buttons.
    harness.get_by_label("Sync Cloud to synced now");
    assert_eq!(duplicate_control_names(&harness), Vec::<String>::new(), "in the connection list");
    harness.get_by_label("Remove Cloud to synced").click();
    harness.run_steps(2);
    assert!(harness.state().session.sync_connections().is_empty());
    assert_eq!(std::fs::read_dir(target.join("Trips")).map(|entries| entries.count()).unwrap_or(0), 2, "the copies stay");
}

#[test]
fn a_whole_cloud_folder_downloads_into_the_library_from_the_folder_list() {
    let (session, api) = with_api();
    let pets = api.create_folder("Pets").unwrap().id;
    for prompt in ["a cat", "a dog", "a parrot"] {
        api.seed_image(Some(&pets), prompt);
    }
    let mut harness = cloud_tab(session);
    harness.get(By::new().role(Role::ListBoxOption).label("Pets")).click();
    settle(&mut harness);
    harness.get_by_label("Download this folder…").click();
    harness.run_steps(2);
    harness.get_by_label("Into the library").click();
    settle(&mut harness);
    harness.run_steps(2);
    let library = harness.state().session.library().search(&LibraryQuery::default()).unwrap();
    assert_eq!(library.total, 3, "every picture of the folder");
}

#[test]
fn the_cloud_tab_opens_the_apps_own_folder_where_its_pictures_are() {
    // with_images generates through the queue: the pictures go into "SuperImage Studio".
    let mut harness = cloud_tab(with_images(2));
    let folders = harness.state().session.cloud().folders.clone();
    let own = folders.iter().find(|folder| folder.name == "SuperImage Studio").expect("the app made its folder");
    assert_eq!(harness.state().session.cloud().folder.as_ref(), Some(&own.id), "it is the one shown");
    assert_eq!(harness.state().session.cloud().images.len(), 2);
    harness.get(By::new().role(Role::ListBoxOption).label("Outside folders")).click();
    settle(&mut harness);
    harness.run_steps(2);
    harness.get_by_label("Open supermachine.art");
}

#[test]
fn create_chooses_the_cloud_folder_per_job() {
    let mut harness = crate::harness(with_images(1));
    harness.state_mut().go(Page::Create);
    harness.run();
    harness.get_by_label("Advanced").click();
    settle(&mut harness);
    harness.run_steps(2);
    harness.get(By::new().role(Role::ComboBox).label("Cloud folder")).focus();
    harness.key_press(egui::Key::Space);
    harness.run_steps(2);
    harness.get_by_label("Outside folders").click();
    harness.run_steps(2);
    assert_eq!(harness.state().session.draft().folder_id.as_ref().map(|id| id.as_str()), Some(superimage_engine::sync::NO_CLOUD_FOLDER));
}

#[test]
fn settings_show_the_cache_and_clear_it_and_change_its_size() {
    let session = with_images(0);
    let root = session.services().data_dir.join("cache");
    DiskCache::at(&root).write("web/picture", &[0u8; 5000]).unwrap();
    let mut harness = crate::harness(session);
    harness.state_mut().settings.open(Section::Library);
    harness.state_mut().go(Page::Settings);
    settle(&mut harness);
    harness.run_steps(2);
    harness.get_by_label("0 MB of 1 GB");
    harness.get_by_label("Clear cache").click();
    settle(&mut harness);
    harness.run_steps(2);
    assert_eq!(harness.state().session.cache_usage().map(|usage| usage.files), Some(0));
    assert!(!root.join("web").join("picture").exists());
    harness.get(By::new().role(Role::ComboBox).label("Cache size")).focus();
    harness.key_press(egui::Key::Space);
    harness.run_steps(2);
    harness.get_by_label("512 MB").click();
    harness.run_steps(2);
    assert_eq!(harness.state().session.settings().library.cache_limit_mb, 512);
    assert_eq!(duplicate_control_names(&harness), Vec::<String>::new());
}

#[test]
fn open_sync_in_settings_shows_the_sync_dialog_even_before_the_cloud_tab_was_visited() {
    let mut harness = crate::harness(with_images(0));
    harness.state_mut().settings.open(Section::Library);
    harness.state_mut().go(Page::Settings);
    settle(&mut harness);
    harness.run_steps(2);
    harness.get_by_label("Open the cloud sync settings…").click();
    settle(&mut harness);
    harness.run_steps(2);
    // The cloud tab's first frame starts its state for the account: the dialog survives it.
    harness.get_by_label("No sync connections yet");
    harness.get_by_label("Add connection…");
}

/// The vertical centres of the cloud toolbar's buttons.
fn toolbar_centres(harness: &egui_kittest::Harness<'static, superimage_ui_egui::App>) -> Vec<f32> {
    ["Import to library", "Delete…", "Move to folder…", "Select all"]
        .into_iter()
        .map(|label| harness.get(By::new().role(Role::Button).label(label)).rect().center().y)
        .collect()
}

#[test]
fn the_cloud_toolbar_keeps_its_buttons_on_one_line_when_wide_and_when_narrow() {
    let mut harness = cloud_tab(with_images(2));
    let wide = toolbar_centres(&harness);
    assert!(wide.iter().all(|y| (y - wide[0]).abs() < 0.5), "one centre line in a wide window: {wide:?}");
    // The smallest window: the buttons may move below the title, but together.
    harness.set_size(egui::vec2(960.0, 600.0));
    harness.run_steps(3);
    let narrow = toolbar_centres(&harness);
    assert!(narrow.iter().all(|y| (y - narrow[0]).abs() < 0.5), "one centre line in a narrow window: {narrow:?}");
}
