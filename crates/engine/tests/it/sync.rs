//! Cloud sync against the simulated Supermachine: new pictures, folders, moves, deletions, the
//! app's own cloud folder and whole-folder downloads.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use superimage_api::{Api, MockApi};
use superimage_core::{JobState, LibraryQuery, RemoteId};
use superimage_engine::commands as c;
use superimage_engine::sync::{self as s, SyncStatus};
use superimage_engine::{Session, sync::NO_CLOUD_FOLDER};

use crate::{Fixture, draft, fixture, run_queue, settle};

/// Every file below `dir`, relative, with `/`, sorted.
fn files(dir: &Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(folder) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else { continue };
        for entry in entries.filter_map(Result::ok) {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                found.push(path.strip_prefix(dir).unwrap().to_string_lossy().replace('\\', "/"));
            }
        }
    }
    found.sort();
    found
}

fn folder(api: &MockApi, name: &str) -> RemoteId {
    api.create_folder(name).unwrap().id
}

/// Runs one connection (or all) to its end and returns the status of `id`.
fn sync(session: &mut Session, id: &str) -> SyncStatus {
    session.execute(s::SYNC_RUN, &json!({"id": id})).unwrap();
    settle(session);
    let status = session.sync_status(id);
    assert!(!status.running, "the run ended");
    status
}

fn add(session: &mut Session, params: Value) -> String {
    let answer = session.execute(s::SYNC_ADD, &params).unwrap();
    answer["id"].as_str().unwrap().to_owned()
}

fn report(status: &SyncStatus) -> &superimage_core::sync::SyncReport {
    status.last_report.as_ref().expect("a run leaves a report")
}

fn out(fixture: &Fixture, name: &str) -> PathBuf {
    fixture.dir.join(name)
}

#[test]
fn without_a_profile_a_key_from_the_environment_still_gets_sync_connections() {
    let mut fixture = fixture();
    let profile = fixture.session.active_profile_id();
    fixture.session.execute(c::PROFILE_REMOVE, &json!({"id": profile})).unwrap();
    let target = out(&fixture, "env");
    let refused = fixture.session.execute(s::SYNC_ADD, &json!({"target": "folder", "path": target, "auto": false}));
    assert!(refused.is_err(), "no key at all: no connection");
    // What SUPERIMAGE_API_KEY does in the app: a key without a profile.
    fixture.api.set_key(Some("sk-from-the-environment".into()));
    add(&mut fixture.session, json!({"target": "folder", "path": target, "auto": false}));
    assert_eq!(fixture.session.sync_connections().len(), 1, "the environment's key owns it");
}

#[test]
fn a_folder_target_gets_one_subfolder_per_cloud_folder_and_each_picture_once() {
    let mut fixture = fixture();
    let trips = folder(&fixture.api, "Trips");
    let pets = folder(&fixture.api, "Pets");
    for prompt in ["a lighthouse", "a harbour", "a ferry"] {
        fixture.api.seed_image(Some(&trips), prompt);
    }
    fixture.api.seed_image(Some(&pets), "a cat");
    fixture.api.seed_image(None, "outside any folder");
    let target = out(&fixture, "synced");
    let id = add(&mut fixture.session, json!({"target": "folder", "path": target, "auto": false}));
    let first = sync(&mut fixture.session, &id);
    assert_eq!(report(&first).downloaded, 4, "{first:?}");
    let copied = files(&target);
    assert_eq!(copied.iter().filter(|path| path.starts_with("Trips/")).count(), 3, "{copied:?}");
    assert_eq!(copied.iter().filter(|path| path.starts_with("Pets/")).count(), 1, "{copied:?}");
    assert!(!copied.iter().any(|path| path.contains("outside")), "pictures outside folders are not synced");
    assert!(copied.iter().any(|path| path.contains("lighthouse")), "names come from the file-name template: {copied:?}");

    let again = sync(&mut fixture.session, &id);
    assert_eq!(report(&again).downloaded, 0, "nothing is copied twice");
    assert_eq!(files(&target), copied);

    fixture.api.seed_image(Some(&pets), "a dog");
    let third = sync(&mut fixture.session, &id);
    assert_eq!(report(&third).downloaded, 1);
    assert_eq!(files(&target).len(), 5);
    // A copy the user deleted here is not made again.
    std::fs::remove_file(target.join(&copied[0])).unwrap();
    assert_eq!(report(&sync(&mut fixture.session, &id)).downloaded, 0);
}

#[test]
fn moves_and_renames_in_the_cloud_move_the_copies() {
    let mut fixture = fixture();
    let trips = folder(&fixture.api, "Trips");
    let pets = folder(&fixture.api, "Pets");
    let moving = fixture.api.seed_image(Some(&trips), "a parrot");
    fixture.api.seed_image(Some(&trips), "a mountain");
    let target = out(&fixture, "synced");
    let id = add(&mut fixture.session, json!({"target": "folder", "path": target, "auto": false}));
    sync(&mut fixture.session, &id);
    fixture.api.move_image(&moving, Some(&pets)).unwrap();
    let moved = sync(&mut fixture.session, &id);
    assert_eq!(report(&moved).moved, 1);
    let copied = files(&target);
    assert!(copied.iter().any(|path| path.starts_with("Pets/") && path.contains("parrot")), "{copied:?}");
    assert!(!copied.iter().any(|path| path.starts_with("Trips/") && path.contains("parrot")), "{copied:?}");
    fixture.api.rename_folder(&trips, "Holidays").unwrap();
    sync(&mut fixture.session, &id);
    let renamed = files(&target);
    assert!(renamed.iter().any(|path| path.starts_with("Holidays/") && path.contains("mountain")), "{renamed:?}");
    assert!(!target.join("Trips").exists(), "the subfolder was renamed, not copied");
}

#[test]
fn mirroring_recycles_only_its_own_copies_and_keeping_keeps_them() {
    let mut fixture = fixture();
    let bin = out(&fixture, "recycle-bin");
    fixture.session.library().set_recycle_dir(Some(bin.clone()));
    let trips = folder(&fixture.api, "Trips");
    let doomed = fixture.api.seed_image(Some(&trips), "a sandcastle");
    fixture.api.seed_image(Some(&trips), "a sunset");
    let (mirror_dir, keep_dir) = (out(&fixture, "mirror"), out(&fixture, "keep"));
    let mirror = add(&mut fixture.session, json!({"target": "folder", "path": mirror_dir, "deletions": "mirror", "auto": false}));
    let keep = add(&mut fixture.session, json!({"target": "folder", "path": keep_dir, "auto": false}));
    sync(&mut fixture.session, &mirror);
    sync(&mut fixture.session, &keep);
    fixture.api.delete_image(&doomed).unwrap();
    let mirrored = sync(&mut fixture.session, &mirror);
    assert_eq!(report(&mirrored).recycled, 1, "{mirrored:?}");
    assert_eq!(files(&mirror_dir).len(), 1);
    assert_eq!(files(&bin).len(), 1, "the copy went to the recycle bin, not away");
    assert!(files(&bin)[0].contains("sandcastle"));
    let kept = sync(&mut fixture.session, &keep);
    assert_eq!(report(&kept).kept, 1);
    assert_eq!(files(&keep_dir).len(), 2, "keep leaves the copy");
    assert_eq!(report(&sync(&mut fixture.session, &keep)).kept, 0, "a gone picture is counted once");
    // A listing with nothing at all in it looks like a fault: the mirror holds back.
    let last = files(&mirror_dir);
    let left =
        fixture.api.images(&superimage_api::ImageQuery { folder_id: Some(trips.clone()), page: 1, per_page: 20, ..Default::default() }).unwrap();
    fixture.api.delete_image(&left.items[0].id).unwrap();
    let held = sync(&mut fixture.session, &mirror);
    assert_eq!(report(&held).held, 1, "{held:?}");
    assert_eq!(files(&mirror_dir), last, "nothing was recycled");
}

#[test]
fn the_library_target_keeps_the_settings_and_never_removes_pictures_made_in_the_app() {
    let mut fixture = fixture();
    let bin = out(&fixture, "recycle-bin");
    fixture.session.library().set_recycle_dir(Some(bin.clone()));
    let trips = folder(&fixture.api, "Trips");
    let web = fixture.api.seed_image(Some(&trips), "a castle made on the website");
    fixture.api.seed_image(Some(&trips), "a tower that stays");
    // A picture made in the app: in the library already, in the app's cloud folder.
    let session = &mut fixture.session;
    session.execute(c::DRAFT_SET_MODEL, &json!({"model": "Mock General"})).unwrap();
    draft(session, json!({"prompt": "an owl made in the app", "width": 512, "height": 512}));
    session.execute(c::GENERATE_RUN, &Value::Null).unwrap();
    run_queue(session);
    let JobState::Done { images, .. } = session.jobs()[0].state.clone() else { panic!("not done") };
    let made = session.library().get(images[0]).unwrap().unwrap();
    let id = add(session, json!({"target": "library", "deletions": "mirror", "auto": false}));
    let first = sync(session, &id);
    assert_eq!(report(&first).downloaded, 2, "the app's own picture is there already: {first:?}");
    let copied = session.library().by_remote_id(&web).unwrap().expect("the website's picture is in the library");
    assert_eq!(copied.prompt, "a castle made on the website");
    assert_eq!(copied.folder_id, Some(trips.clone()), "the cloud folder is kept");
    let library_total = |session: &Session| session.library().search(&LibraryQuery { limit: 50, ..LibraryQuery::default() }).unwrap().total;
    assert_eq!(library_total(session), 3);

    fixture.api.delete_image(&web).unwrap();
    fixture.api.delete_image(made.remote_id.as_ref().unwrap()).unwrap();
    let session = &mut fixture.session;
    let mirrored = sync(session, &id);
    assert_eq!(report(&mirrored).recycled, 1, "{mirrored:?}");
    assert_eq!(report(&mirrored).kept, 1, "the picture made in the app stays");
    assert!(session.library().by_remote_id(&web).unwrap().is_none());
    assert!(session.library().get(made.id).unwrap().is_some());
    assert_eq!(library_total(session), 2);
    assert_eq!(files(&bin).len(), 1, "the synced copy's file is in the recycle bin");
}

#[test]
fn chosen_folders_limit_what_is_copied_and_big_folders_are_listed_page_by_page() {
    let mut fixture = fixture();
    let trips = folder(&fixture.api, "Trips");
    let pets = folder(&fixture.api, "Pets");
    for n in 0..105 {
        fixture.api.seed_image(Some(&pets), &format!("pet number {n}"));
    }
    fixture.api.seed_image(Some(&trips), "a bridge");
    let target = out(&fixture, "pets");
    let id = add(&mut fixture.session, json!({"target": "folder", "path": target, "scope": "folders", "folders": [pets.0], "auto": false}));
    let status = sync(&mut fixture.session, &id);
    assert_eq!(report(&status).downloaded, 105, "{:?}", report(&status).errors);
    assert_eq!(report(&status).folders, 1);
    assert!(files(&target).iter().all(|path| path.starts_with("Pets/")));
    let pages = fixture.api.calls().iter().filter(|(kind, folder)| kind == "images" && folder == pets.as_str()).count();
    assert_eq!(pages, 2, "105 pictures are two pages of 100");
}

#[test]
fn a_connection_must_say_where_and_what_and_a_new_target_starts_afresh() {
    let mut fixture = fixture();
    let session = &mut fixture.session;
    assert!(session.execute(s::SYNC_ADD, &json!({"target": "folder"})).is_err(), "a folder target needs its folder");
    assert!(session.execute(s::SYNC_ADD, &json!({"target": "folder", "path": "relative/dir"})).is_err());
    assert!(session.execute(s::SYNC_ADD, &json!({"scope": "folders"})).is_err(), "chosen folders need a folder");
    let trips = folder(&fixture.api, "Trips");
    fixture.api.seed_image(Some(&trips), "a canoe");
    let (first_dir, second_dir) = (out(&fixture, "one"), out(&fixture, "two"));
    let session = &mut fixture.session;
    let id = add(session, json!({"name": "Backup", "target": "folder", "path": first_dir, "auto": false}));
    sync(session, &id);
    session.execute(s::SYNC_UPDATE, &json!({"id": id, "path": second_dir})).unwrap();
    assert_eq!(report(&sync(session, &id)).downloaded, 1, "the new folder gets its own copies");
    assert_eq!(files(&first_dir).len(), 1);
    assert_eq!(files(&second_dir).len(), 1);
    let listed = session.execute(s::SYNC_LIST, &Value::Null).unwrap();
    assert_eq!(listed["connections"][0]["name"], "Backup");
    assert!(listed["connections"][0]["status"]["lastRun"].as_i64().unwrap() > 0);
    session.execute(s::SYNC_REMOVE, &json!({"id": id})).unwrap();
    assert!(session.sync_connections().is_empty());
    assert_eq!(files(&second_dir).len(), 1, "removing a connection keeps its copies");
}

#[test]
fn new_pictures_go_into_the_apps_cloud_folder_which_is_created_once() {
    let mut fixture = fixture();
    let session = &mut fixture.session;
    session.execute(c::DRAFT_SET_MODEL, &json!({"model": "Mock General"})).unwrap();
    for prompt in ["first", "second"] {
        draft(session, json!({"prompt": prompt, "width": 512, "height": 512}));
        session.execute(c::GENERATE_RUN, &Value::Null).unwrap();
        run_queue(session);
    }
    let created: Vec<String> = fixture.api.calls().into_iter().filter(|(kind, _)| kind == "createFolder").map(|(_, name)| name).collect();
    assert_eq!(created, ["SuperImage Studio"], "made once, then found");
    let own = fixture
        .api
        .folders(superimage_core::remote::FolderSort::Oldest)
        .unwrap()
        .into_iter()
        .find(|folder| folder.name == "SuperImage Studio")
        .unwrap();
    assert_eq!(own.image_count, 2, "both pictures are in it");
    let stored = fixture.session.library().search(&LibraryQuery::default()).unwrap().images;
    assert!(stored.iter().all(|image| image.folder_id.as_ref() == Some(&own.id)), "the library knows the folder");
    // A job may say "outside folders", and the default can be switched off.
    let session = &mut fixture.session;
    draft(session, json!({"prompt": "loose", "folderId": NO_CLOUD_FOLDER}));
    session.execute(c::GENERATE_RUN, &Value::Null).unwrap();
    run_queue(session);
    session.execute(c::DRAFT_SET, &json!({"folderId": null})).unwrap();
    session.execute(c::SETTINGS_UPDATE, &json!({"patch": {"library": {"cloudFolder": ""}}})).unwrap();
    draft(session, json!({"prompt": "also loose"}));
    session.execute(c::GENERATE_RUN, &Value::Null).unwrap();
    run_queue(session);
    let outside = fixture.api.images(&superimage_api::ImageQuery { page: 1, per_page: 20, ..Default::default() }).unwrap();
    assert_eq!(outside.items.len(), 2, "both went outside folders");
    assert_eq!(fixture.api.calls().iter().filter(|(kind, _)| kind == "createFolder").count(), 1);
}

#[test]
fn a_whole_cloud_folder_downloads_into_a_subfolder_named_after_it() {
    let mut fixture = fixture();
    let trips = folder(&fixture.api, "Trips: 2026");
    for n in 0..3 {
        fixture.api.seed_image(Some(&trips), &format!("a view {n}"));
    }
    let target = out(&fixture, "downloads");
    let session = &mut fixture.session;
    session.execute(c::CLOUD_FOLDERS, &json!({})).unwrap();
    settle(session);
    session.execute(c::CLOUD_DOWNLOAD, &json!({"folderId": trips.0, "folder": target})).unwrap();
    settle(session);
    let written = files(&target);
    assert_eq!(written.len(), 3, "{written:?}");
    assert!(written.iter().all(|path| path.starts_with("Trips_ 2026/")), "{written:?}");
    // Into the library: every picture, once.
    session.execute(c::CLOUD_DOWNLOAD, &json!({"folderId": trips.0, "toLibrary": true})).unwrap();
    settle(session);
    session.execute(c::CLOUD_DOWNLOAD, &json!({"folderId": trips.0, "toLibrary": true})).unwrap();
    settle(session);
    assert_eq!(session.library().search(&LibraryQuery::default()).unwrap().total, 3);
}

#[test]
fn the_cloud_cache_reports_its_size_and_clears() {
    let mut fixture = fixture();
    let cache = superimage_library::DiskCache::at(&fixture.session.services().data_dir.join("cache"));
    cache.write("web/one", &[7u8; 5000]).unwrap();
    let session = &mut fixture.session;
    session.execute(s::CACHE_STATUS, &Value::Null).unwrap();
    settle(session);
    let usage = session.cache_usage().expect("measured");
    assert_eq!(usage.files, 1);
    assert_eq!(usage.bytes, 8192, "sized on disk, in 4 KB blocks");
    assert_eq!(usage.limit, 1024 * 1024 * 1024, "1 GB unless set otherwise");
    session.execute(s::CACHE_CLEAR, &Value::Null).unwrap();
    settle(session);
    assert_eq!(session.cache_usage().unwrap().files, 0);
    assert!(!fixture.session.services().data_dir.join("cache").join("web").join("one").exists());
}

#[test]
fn a_picture_the_queue_is_about_to_fetch_is_left_to_its_job() {
    let mut fixture = fixture();
    let session = &mut fixture.session;
    session.execute(c::DRAFT_SET_MODEL, &json!({"model": "Mock General"})).unwrap();
    draft(session, json!({"prompt": "a comet", "width": 512, "height": 512}));
    // Sent and asked for once: the picture is finished right after that, unknown to the job.
    session.execute(c::GENERATE_RUN, &Value::Null).unwrap();
    session.step_runner();
    session.pump();
    let JobState::Running { batch_id, .. } = session.jobs()[0].state.clone() else { panic!("{:?}", session.jobs()[0].state) };
    let id = add(session, json!({"target": "library", "auto": false}));
    let first = sync(session, &id);
    assert_eq!((report(&first).downloaded, report(&first).pending), (0, 1), "{first:?}");
    run_queue(session);
    let JobState::Done { images, .. } = session.jobs()[0].state.clone() else { panic!("{:?}", session.jobs()[0].state) };
    let made = session.library().get(images[0]).unwrap().unwrap();
    assert_eq!((made.batch_id.as_ref(), made.cost_credits), (Some(&batch_id), 1.0), "its job stored it, with what it cost");
    sync(session, &id);
    assert_eq!(session.library().search(&LibraryQuery { limit: 10, ..LibraryQuery::default() }).unwrap().total, 1, "and it is there once");
}

#[test]
fn a_copy_goes_to_the_recycle_bin_only_when_its_picture_is_really_gone() {
    let mut fixture = fixture();
    fixture.session.library().set_recycle_dir(Some(out(&fixture, "recycle-bin")));
    let trips = folder(&fixture.api, "Trips");
    let other = folder(&fixture.api, "Not synced");
    let moving = fixture.api.seed_image(Some(&trips), "a parrot");
    let leaving = fixture.api.seed_image(Some(&trips), "a mountain");
    fixture.api.seed_image(Some(&trips), "a harbour");
    let target = out(&fixture, "mirror");
    let id = add(
        &mut fixture.session,
        json!({"target": "folder", "path": target, "deletions": "mirror", "auto": false, "scope": "folders", "folders": [trips]}),
    );
    sync(&mut fixture.session, &id);
    assert_eq!(files(&target).len(), 3);
    // One moves between synced folders while they are listed: no listing shows it, yet it is there.
    fixture.api.hide_from_listings(&moving);
    fixture.api.move_image(&leaving, Some(&other)).unwrap();
    let after = sync(&mut fixture.session, &id);
    let left = files(&target);
    assert!(left.iter().any(|path| path.contains("parrot")), "it is still in a synced folder: {left:?}");
    assert!(!left.iter().any(|path| path.contains("mountain")), "this one left the synced folders: {left:?}, {after:?}");
}

#[test]
fn a_record_that_cannot_be_read_stops_the_run_instead_of_copying_everything_again() {
    let mut fixture = fixture();
    let trips = folder(&fixture.api, "Trips");
    fixture.api.seed_image(Some(&trips), "a parrot");
    let target = out(&fixture, "synced");
    let id = add(&mut fixture.session, json!({"target": "folder", "path": target, "auto": false}));
    sync(&mut fixture.session, &id);
    assert_eq!(files(&target).len(), 1);
    let record = fixture.dir.join("data").join("sync").join(format!("{id}.json"));
    std::fs::write(&record, "{\"items\": {\"im").unwrap();
    let broken = sync(&mut fixture.session, &id);
    assert!(report(&broken).errors.iter().any(|error| error.contains("record")), "{broken:?}");
    assert_eq!(files(&target).len(), 1, "nothing is there twice");
    // Another place starts afresh, as the message says.
    let elsewhere = out(&fixture, "elsewhere");
    fixture.session.execute(s::SYNC_UPDATE, &json!({"id": id, "path": elsewhere})).unwrap();
    sync(&mut fixture.session, &id);
    assert_eq!(files(&elsewhere).len(), 1);
}

#[test]
fn a_target_changed_during_a_run_gets_every_picture() {
    let mut fixture = fixture();
    let trips = folder(&fixture.api, "Trips");
    for prompt in ["a parrot", "a mountain", "a harbour"] {
        fixture.api.seed_image(Some(&trips), prompt);
    }
    let (first, second) = (out(&fixture, "first"), out(&fixture, "second"));
    let id = add(&mut fixture.session, json!({"target": "folder", "path": first, "auto": false}));
    // The second picture's download waits until the target was changed.
    let (began, begins) = std::sync::mpsc::channel();
    let (go, goes) = std::sync::mpsc::channel::<()>();
    let goes = std::sync::Mutex::new(goes);
    let count = std::sync::atomic::AtomicUsize::new(0);
    fixture.api.set_pictures(Box::new(move |_| {
        if count.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 1 {
            let _ = began.send(());
            let _ = goes.lock().unwrap().recv_timeout(std::time::Duration::from_secs(5));
        }
        superimage_api::MOCK_PNG.to_vec()
    }));
    fixture.session.execute(s::SYNC_RUN, &json!({"id": id})).unwrap();
    begins.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
    fixture.session.execute(s::SYNC_UPDATE, &json!({"id": id, "path": second})).unwrap();
    go.send(()).unwrap();
    settle(&mut fixture.session);
    let after = sync(&mut fixture.session, &id);
    assert_eq!(files(&second).len(), 3, "the new target has them all: {after:?}");
}

#[test]
fn copies_do_not_go_where_a_watch_folder_would_process_them() {
    let mut fixture = fixture();
    let watched = out(&fixture, "watched");
    std::fs::create_dir_all(&watched).unwrap();
    let session = &mut fixture.session;
    session.execute(c::WATCH_ADD, &json!({"path": watched.to_string_lossy(), "tool": "removeBackground"})).unwrap();
    let refused = session.execute(s::SYNC_ADD, &json!({"target": "folder", "path": watched, "auto": false})).unwrap_err();
    assert!(refused.to_string().contains("watch folder"), "{refused}");
    // The other way round: where the library or the sync writes nothing is watched; an inbox beside
    // the library's own folders is fine.
    let synced = fixture.dir.join("synced");
    let connection = add(session, json!({"target": "folder", "path": synced, "auto": false}));
    let library = session.library().root().to_path_buf();
    for (folder, fine) in
        [(synced.clone(), false), (library.join("images").join("2026"), false), (library.join("Inbox"), true), (fixture.dir.clone(), true)]
    {
        std::fs::create_dir_all(&folder).unwrap();
        let answer = session.execute(c::WATCH_ADD, &json!({"path": folder.to_string_lossy(), "tool": "removeBackground"}));
        assert_eq!(answer.is_ok(), fine, "{}: {answer:?}", folder.display());
    }
    // What is set up like that already (earlier versions allowed it) can still be changed.
    let folder =
        superimage_core::settings::WatchFolder { id: "old".into(), path: synced.join("Scans").to_string_lossy().into_owned(), ..Default::default() };
    session.execute(c::SETTINGS_UPDATE, &json!({"patch": {"watchFolders": [folder]}})).unwrap();
    session.execute(s::SYNC_UPDATE, &json!({"id": connection, "auto": true})).unwrap();
    session.execute(c::WATCH_UPDATE, &json!({"id": "old", "template": "{name}"})).unwrap();
}

#[test]
fn a_mirror_run_does_not_ask_on_and_on_when_supermachine_stops_answering() {
    let mut fixture = fixture();
    let trips = folder(&fixture.api, "Trips");
    let ids: Vec<RemoteId> =
        ["a parrot", "a mountain", "a harbour", "a ferry"].iter().map(|prompt| fixture.api.seed_image(Some(&trips), prompt)).collect();
    let target = out(&fixture, "mirror");
    let id = add(&mut fixture.session, json!({"target": "folder", "path": target, "deletions": "mirror", "auto": false}));
    sync(&mut fixture.session, &id);
    for gone in &ids[..3] {
        fixture.api.delete_image(gone).unwrap();
    }
    fixture.api.fail_lookups(Some(superimage_api::ApiError::NoAnswer("the answer took too long".into())));
    let before = fixture.api.calls().iter().filter(|(kind, _)| kind == "image").count();
    let held = sync(&mut fixture.session, &id);
    let asked = fixture.api.calls().iter().filter(|(kind, _)| kind == "image").count() - before;
    assert_eq!((asked, report(&held).held, files(&target).len()), (1, 3, 4), "asked once, all three wait, no copy is lost: {held:?}");
    fixture.api.fail_lookups(None);
    fixture.session.library().set_recycle_dir(Some(out(&fixture, "recycle-bin")));
    sync(&mut fixture.session, &id);
    assert_eq!(files(&target).len(), 1, "the next run asks again");
}
