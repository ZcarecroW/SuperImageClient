//! A session over the mock API and a real library in a temporary folder.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::json;
use superimage_api::MockApi;
use superimage_claude::MockClaude;
use superimage_engine::commands as c;
use superimage_engine::{Services, Session, library_database};
use superimage_library::Library;
use superimage_platform::MemoryKeyStore;

pub fn temp_dir() -> PathBuf {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("superimage-ui-test-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A session as on the very first start: no account, no key.
pub fn without_key() -> Session {
    Session::open(services(Arc::new(MockApi::new())))
}

/// A session with an account and the mock catalog, and the mock itself to script the gallery.
// The snapshot binary shares this file and does not script the mock.
#[allow(dead_code)]
pub fn with_api() -> (Session, Arc<MockApi>) {
    let api = Arc::new(MockApi::new());
    let mut session = Session::open(services(api.clone()));
    session.execute(c::PROFILE_ADD, &json!({"name": "Test", "key": "sk-test-123456"})).unwrap();
    settle(&mut session);
    (session, api)
}

/// A session with an account, the mock catalog, and `images` finished generations.
// The snapshot binary paints pictures instead (`with_pictures`).
#[allow(dead_code)]
pub fn with_images(images: usize) -> Session {
    let mut session = Session::open(services(Arc::new(MockApi::new())));
    session.execute(c::PROFILE_ADD, &json!({"name": "Test", "key": "sk-test-123456"})).unwrap();
    settle(&mut session);
    if images > 0 {
        session.execute(c::DRAFT_SET_MODEL, &json!({"model": "Mock General"})).unwrap();
        session
            .execute(c::DRAFT_SET, &json!({"prompt": "a lighthouse at dusk, cinematic", "width": 512, "height": 512, "count": images.min(4)}))
            .unwrap();
        session.execute(c::GENERATE_RUN, &json!({})).unwrap();
        for _ in 0..50 {
            session.step_runner();
            session.pump();
        }
    }
    session
}

/// Like [`with_images`], but the results are painted pictures (a sky, a sun, hills) in varied
/// colours instead of 1×1 pixels, so snapshots show what the look does with real pictures.
// Only the snapshot binary paints pictures.
#[allow(dead_code)]
pub fn with_pictures(images: usize) -> Session {
    let api = Arc::new(MockApi::new());
    api.set_pictures(Box::new(paint_picture));
    let mut session = Session::open(services(api));
    session.execute(c::PROFILE_ADD, &json!({"name": "Test", "key": "sk-test-123456"})).unwrap();
    settle(&mut session);
    session.execute(c::DRAFT_SET_MODEL, &json!({"model": "Mock General"})).unwrap();
    let prompts = ["a lighthouse at dusk, cinematic light", "a quiet forest clearing at dawn, soft god rays", "neon city in the rain, reflections"];
    let mut left = images;
    let mut round = 0;
    while left > 0 {
        let count = left.min(4);
        let prompt = prompts[round % prompts.len()];
        session.execute(c::DRAFT_SET, &json!({"prompt": prompt, "width": 512, "height": 512, "count": count})).unwrap();
        session.execute(c::GENERATE_RUN, &json!({})).unwrap();
        for _ in 0..60 {
            session.step_runner();
            session.pump();
        }
        left -= count;
        round += 1;
    }
    session
}

/// A 512×512 landscape whose colours follow the URL: sky gradient, sun, two hill silhouettes.
#[allow(dead_code)]
pub fn paint_picture(url: &str) -> Vec<u8> {
    let seed = url.bytes().fold(2166136261u32, |hash, byte| (hash ^ u32::from(byte)).wrapping_mul(16777619));
    let palettes: [[[f32; 3]; 4]; 5] = [
        [[34.0, 48.0, 95.0], [224.0, 122.0, 106.0], [255.0, 210.0, 154.0], [27.0, 33.0, 66.0]],
        [[18.0, 63.0, 69.0], [120.0, 190.0, 150.0], [255.0, 240.0, 200.0], [14.0, 58.0, 51.0]],
        [[27.0, 11.0, 51.0], [91.0, 33.0, 182.0], [255.0, 120.0, 210.0], [15.0, 23.0, 42.0]],
        [[70.0, 30.0, 10.0], [230.0, 150.0, 60.0], [255.0, 230.0, 170.0], [40.0, 20.0, 12.0]],
        [[10.0, 30.0, 60.0], [60.0, 120.0, 200.0], [230.0, 240.0, 255.0], [12.0, 24.0, 44.0]],
    ];
    let [top, horizon, sun, ground] = palettes[(seed % 5) as usize];
    let size = 512u32;
    let sun_x = 140.0 + f32::from((seed >> 8) as u8) * 0.9;
    let sun_y = 170.0 + f32::from((seed >> 16) as u8) * 0.3;
    let mut pixels = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let (fx, fy) = (x as f32, y as f32);
            let t = fy / size as f32;
            let mix = |a: [f32; 3], b: [f32; 3], k: f32| [a[0] + (b[0] - a[0]) * k, a[1] + (b[1] - a[1]) * k, a[2] + (b[2] - a[2]) * k];
            let mut color = mix(top, horizon, (t * 1.4).min(1.0));
            let d = ((fx - sun_x).powi(2) + (fy - sun_y).powi(2)).sqrt();
            if d < 46.0 {
                color = sun;
            } else if d < 140.0 {
                color = mix(color, sun, (1.0 - (d - 46.0) / 94.0).powi(2) * 0.5);
            }
            let hill_far = 330.0 + 26.0 * ((fx / 70.0) + (seed % 7) as f32).sin();
            let hill_near = 390.0 + 34.0 * ((fx / 110.0) + (seed % 11) as f32).cos();
            if fy > hill_far {
                color = mix(ground, horizon, 0.25);
            }
            if fy > hill_near {
                color = ground;
            }
            pixels.extend([color[0] as u8, color[1] as u8, color[2] as u8, 255]);
        }
    }
    superimage_library::encode_png(&superimage_library::Rgba { width: size, height: size, pixels }).unwrap()
}

fn services(api: Arc<MockApi>) -> Services {
    let dir = temp_dir();
    let root = dir.join("library");
    Services {
        api,
        library: Arc::new(Library::open(&root, &library_database(&root)).unwrap()),
        claude: Arc::new(MockClaude::default()),
        keys: Arc::new(MemoryKeyStore::default()),
        config_dir: dir.join("config"),
        data_dir: dir.join("data"),
        cli_exe: None,
        persist: false,
        background: false,
        role: superimage_engine::Role::App,
    }
}

pub fn settle(session: &mut Session) {
    let start = Instant::now();
    while session.tasks().any(|task| task.outcome.is_none()) && start.elapsed() < Duration::from_secs(5) {
        session.pump();
        std::thread::sleep(Duration::from_millis(5));
    }
    session.pump();
}

/// Like [`with_pictures`], plus the Usage page's material: nine weeks of spending on several
/// models (premium models in gems, tools without a model, quiet weekends, a day off), priced
/// Claude answers from four features, and a daily limit of 500 credits that today has mostly used.
// Only the snapshot binary and the Usage tests use it.
#[allow(dead_code)]
pub fn with_usage_history(images: usize) -> Session {
    let api = Arc::new(MockApi::new());
    api.set_pictures(Box::new(paint_picture));
    let claude = Arc::new(MockClaude::default());
    let dir = temp_dir();
    let root = dir.join("library");
    let services = Services {
        api,
        library: Arc::new(Library::open(&root, &library_database(&root)).unwrap()),
        claude: claude.clone(),
        keys: Arc::new(MemoryKeyStore::default()),
        config_dir: dir.join("config"),
        data_dir: dir.join("data"),
        cli_exe: None,
        persist: false,
        background: false,
        role: superimage_engine::Role::App,
    };
    let mut session = Session::open(services);
    session.execute(c::PROFILE_ADD, &json!({"name": "Test", "key": "sk-test-123456"})).unwrap();
    settle(&mut session);
    record_usage_history(&session);
    // Real generations after the history: their spending also refreshes today's total.
    session.execute(c::DRAFT_SET_MODEL, &json!({"model": "Mock General"})).unwrap();
    session
        .execute(c::DRAFT_SET, &json!({"prompt": "a lighthouse at dusk, cinematic light", "width": 512, "height": 512, "count": images.clamp(1, 4)}))
        .unwrap();
    session.execute(c::GENERATE_RUN, &json!({})).unwrap();
    for _ in 0..60 {
        session.step_runner();
        session.pump();
    }
    // Claude answers, each with the price the CLI reports.
    let answer = |structured: serde_json::Value, text: &str, cost: f64| superimage_claude::ClaudeResponse {
        text: text.to_owned(),
        structured: Some(structured),
        cost_usd: cost,
        ..superimage_claude::ClaudeResponse::default()
    };
    let ideas = json!({"prompts": [{"title": "Harbour", "prompt": "a harbour at blue hour, long exposure", "negativePrompt": ""}]});
    let rewrite = json!({"prompt": "a lighthouse at dusk, warm rim light, cinematic", "negativePrompt": "", "changes": "Added light."});
    let runs = [
        (c::CLAUDE_IDEAS, json!({"idea": "a harbour"}), answer(ideas.clone(), "", 0.012)),
        (c::CLAUDE_IDEAS, json!({"idea": "a harbour at night"}), answer(ideas.clone(), "", 0.009)),
        (c::CLAUDE_IDEAS, json!({"idea": "a harbour in fog"}), answer(ideas, "", 0.014)),
        (c::CLAUDE_ENHANCE, json!({}), answer(rewrite.clone(), "", 0.021)),
        (c::CLAUDE_ENHANCE, json!({"instruction": "shorter"}), answer(rewrite, "", 0.017)),
        (c::CLAUDE_TRANSLATE, json!({}), answer(json!({"text": "a lighthouse at dusk"}), "", 0.004)),
        (c::CLAUDE_CHAT, json!({"message": "Which model suits a foggy harbour?"}), answer(json!({}), "Try a photographic model.", 0.031)),
        (c::CLAUDE_CHAT, json!({"message": "And for a painting?"}), answer(json!({}), "A painterly one.", 0.026)),
    ];
    for (command, params, response) in runs {
        claude.push(Ok(response));
        session.execute(command, &params).unwrap();
        settle(&mut session);
    }
    session.execute(c::SETTINGS_UPDATE, &json!({"patch": {"budget": {"dailyCredits": 500, "dailyGems": 40}}})).unwrap();
    session.take_notices();
    session
}

/// Nine weeks of spending events up to today for the session's account, so the 30-day trend
/// compares two full periods. Deterministic.
fn record_usage_history(session: &Session) {
    const DAY: i64 = 86_400_000;
    const HOUR: i64 = 3_600_000;
    let noise = |seed: u64| {
        let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xD1B5_4A32_D192_ED03;
        x ^= x >> 31;
        x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
        x ^= x >> 29;
        (x % 10_000) as f64 / 10_000.0
    };
    // (model, kind, credits per image, gems per image, share of a day's images)
    let models = [
        ("Flux Dev", "generate", 4.0, 0.0, 0.34),
        ("SDXL Lightning", "generate", 1.5, 0.0, 0.26),
        ("Juggernaut XL", "generate", 2.5, 0.0, 0.16),
        ("Mock General", "generate", 1.0, 0.0, 0.12),
        ("DreamShaper 8", "generate", 1.0, 0.0, 0.08),
        ("Imagen 4 Ultra", "gem", 0.0, 2.0, 0.04),
    ];
    let profile = session.active_profile_id();
    let library = session.library();
    let midnight = superimage_engine::start_of_today();
    let today = chrono::Local::now().date_naive();
    for back in 0..63u64 {
        let start = midnight - back as i64 * DAY;
        let Some(day) = today.checked_sub_days(chrono::Days::new(back)) else { continue };
        let weekend = chrono::Datelike::weekday(&day).number_from_monday() >= 6;
        if back > 0 && noise(back * 7 + 1) < 0.07 {
            continue; // a day off
        }
        // Today is fixed so the daily limit shows its amber tint: 380 credits before the fixture's own jobs.
        let images = if back == 0 { 0.0 } else { ((if weekend { 18.0 } else { 52.0 }) * (0.55 + noise(back) * 0.9)).round() };
        for (i, (model, kind, credits, gems, share)) in models.iter().enumerate() {
            let count = (images * share * (0.4 + 1.2 * noise(back * 13 + i as u64))).round();
            if count < 1.0 {
                continue;
            }
            let event = superimage_core::library::SpendEvent {
                at: start + (9 + i as i64) * HOUR,
                profile_id: profile.clone(),
                kind: (*kind).to_owned(),
                model_title: (*model).to_owned(),
                credits: credits * count,
                gems: gems * count,
                images: count as u32,
            };
            library.record_spend(&event).unwrap();
        }
        if noise(back * 3 + 5) < 0.3 {
            let upscale = superimage_core::library::SpendEvent {
                at: start + 16 * HOUR,
                profile_id: profile.clone(),
                kind: "upscale".to_owned(),
                credits: 2.0,
                images: 1,
                ..Default::default()
            };
            library.record_spend(&upscale).unwrap();
        }
    }
    for (hour, model, credits, images) in
        [(8, "Flux Dev", 160.0, 40), (9, "SDXL Lightning", 96.0, 64), (10, "Juggernaut XL", 80.0, 32), (11, "Flux Dev", 44.0, 11)]
    {
        let event = superimage_core::library::SpendEvent {
            at: midnight + hour * HOUR,
            profile_id: profile.clone(),
            kind: "generate".to_owned(),
            model_title: model.to_owned(),
            credits,
            gems: 0.0,
            images,
        };
        library.record_spend(&event).unwrap();
    }
    let video = superimage_core::library::SpendEvent {
        at: midnight + 12 * HOUR,
        profile_id: profile,
        kind: "video".to_owned(),
        model_title: "Kling 2.1".to_owned(),
        gems: 12.0,
        images: 1,
        ..Default::default()
    };
    library.record_spend(&video).unwrap();
}
