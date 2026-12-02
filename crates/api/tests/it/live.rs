//! Against the real Supermachine API, free GET endpoints only (no credits, read budget only).
//! Run with `SUPERIMAGE_LIVE_KEY_FILE=<file holding a key> cargo test -p superimage-api -- --ignored live`.
//! The key is read from that file and never printed.

use superimage_api::{Api, ApiConfig, HttpApi, ModelList};
use superimage_core::remote::{FolderSort, ModelKind};

#[test]
#[ignore = "talks to the real API; needs SUPERIMAGE_LIVE_KEY_FILE"]
fn live_free_endpoints_answer_and_decode() {
    let Some(path) = std::env::var_os("SUPERIMAGE_LIVE_KEY_FILE") else {
        eprintln!("skipped: SUPERIMAGE_LIVE_KEY_FILE is not set");
        return;
    };
    let key = std::fs::read_to_string(path).expect("the key file is readable");
    let api = HttpApi::new(ApiConfig::default());
    api.set_key(Some(key));

    let account = api.account().expect("GET /user");
    assert!(!account.id.is_empty(), "the account has an id");

    let models = api.models(ModelList::Images).expect("GET /models, every page");
    assert!(models.len() > 50, "only {} models", models.len());
    // Ids are strings such as "pw77ym1w11a78vp", not the numbers the documentation shows.
    assert!(models.iter().all(|model| !model.id.is_empty() && !model.title.is_empty()));
    assert!(models.iter().any(|model| model.id.as_str().chars().any(|c| c.is_ascii_alphabetic())));
    let mut ids: Vec<&str> = models.iter().map(|model| model.id.as_str()).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), models.len(), "paging returned a model twice");

    let with_loras = models.iter().find(|model| model.capabilities.lora).expect("a model with LoRA support");
    let loras = api.loras(&with_loras.id, None).expect("GET /loras?modelId=");
    let categories = api.lora_categories().expect("GET /loras/categories");
    let mut in_categories = 0;
    for category in &categories {
        let members = api.loras(&with_loras.id, Some(&category.id)).expect("GET /loras?modelId=&categoryId=");
        assert!(members.iter().all(|member| loras.iter().any(|lora| lora.id == member.id)), "a category lists only the model's styles");
        in_categories += members.len();
    }
    let folders = api.folders(FolderSort::NameAscending).expect("GET /folders?sortBy=name");
    // The API sorts names by their bytes: capitals before small letters ("Zebra" < "apple").
    let names: Vec<&str> = folders.iter().map(|folder| folder.name.as_str()).collect();
    assert!(names.windows(2).all(|pair| pair[0] <= pair[1]), "sorted by name: {names:?}");
    if let Some(first) = folders.first() {
        let one = api.folder(&first.id).expect("GET /folders/:id");
        assert_eq!((one.id.clone(), one.image_count), (first.id.clone(), first.image_count));
    }
    let premium = models.iter().find(|model| model.kind() == ModelKind::GemImage).expect("a premium model");
    let fresh = api.gem_model(&premium.id).expect("GET /models/gems/id/:id");
    assert_eq!(fresh.title, premium.title);
    assert!(!fresh.inputs.is_empty(), "the single answer carries the inputs");
    eprintln!("live: {} LoRA categories cover {in_categories} of {} styles", categories.len(), loras.len());

    let rates = api.rate_status();
    assert_eq!(rates.reads.limit, 60, "the read budget is reported");
    eprintln!(
        "live: {} models, {} LoRAs for one model, {} folders; reads left {}/{}",
        models.len(),
        loras.len(),
        folders.len(),
        rates.reads.remaining,
        rates.reads.limit
    );
}

#[test]
#[ignore = "talks to api.github.com"]
fn live_github_latest_release_reads() {
    // Any public repository with releases will do; rust-lang/rust tags them without a "v".
    let release =
        superimage_api::updates::latest_release("rust-lang/rust", "SuperImageStudio-tests", false).expect("GitHub answers").expect("a release");
    assert!(!release.prerelease);
    assert!(release.html_url.starts_with("https://github.com/rust-lang/rust/releases/"), "{}", release.html_url);
    assert!(superimage_api::updates::is_newer("0.0.1", &release.tag), "tag {} is a version", release.tag);
    eprintln!("live: rust-lang/rust latest is {} with {} assets", release.version, release.assets.len());
}
