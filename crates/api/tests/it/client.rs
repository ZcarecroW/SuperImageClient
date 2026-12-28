//! `HttpApi` against the scripted local server.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::json;
use superimage_api::{Api, ApiConfig, ApiError, HttpApi, ModelList, RateBudget};
use superimage_core::RemoteId;
use superimage_core::request::ClassicRequest;

use crate::server::{Reply, Server, serve};

const KEY: &str = "sk-testkey0000000000000000000000000";

fn api_for(server: &Server) -> HttpApi {
    patient_api(server, Duration::from_secs(5))
}

fn patient_api(server: &Server, timeout: Duration) -> HttpApi {
    let api = HttpApi::new(ApiConfig {
        base_url: format!("{}/v1/", server.origin),
        user_agent: "SuperImageTests/1".into(),
        timeout,
        allow_insecure_downloads: true,
    });
    api.set_key(Some(format!("  {KEY}\n")));
    api
}

fn request() -> ClassicRequest {
    ClassicRequest {
        model: "Supermachine General".into(),
        prompt: "a lighthouse".into(),
        width: 512,
        height: 512,
        steps: 20,
        guidance: 7.0,
        count: 1,
        ..Default::default()
    }
}

fn error(code: &str, message: &str) -> serde_json::Value {
    json!({"error": {"code": code, "message": message}})
}

fn unix_now() -> i64 {
    i64::try_from(SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()).unwrap()
}

#[test]
fn error_bodies_become_the_matching_errors() {
    let server = serve(vec![
        Reply::json(
            400,
            json!({"error": {"code": "INVALID_RESOLUTION", "message": "Resolution 500x500 is not available for this model",
                             "availableResolutions": ["512x512 (Square (512x512))", "768x512 (Landscape)"]}}),
        ),
        Reply::json(400, error("VALIDATION_ERROR", "prompt is required")),
        Reply::json(402, error("INSUFFICIENT_CREDITS", "Not enough credits. Required: 4, Available: 2.5")),
        Reply::json(401, error("UNAUTHORIZED", "Invalid API key")),
        Reply::json(403, error("FORBIDDEN", "API access needs the Master plan")),
        Reply::json(404, error("NOT_FOUND", "Image not found")),
        // A proxy's HTML page: only the status can be trusted.
        Reply::raw(502, "<html><body>Bad gateway</body></html>").header("Content-Type", "text/html"),
        // A 2xx that is not the JSON promised.
        Reply::raw(200, "<html>captive portal</html>"),
    ]);
    let api = api_for(&server);

    match api.generate(&request()) {
        Err(ApiError::Invalid { message, available_resolutions }) => {
            assert!(message.contains("500x500"), "{message}");
            assert_eq!(available_resolutions, ["512x512 (Square (512x512))", "768x512 (Landscape)"]);
        }
        other => panic!("expected INVALID_RESOLUTION, got {other:?}"),
    }
    let validation = api.generate(&request()).unwrap_err();
    assert_eq!(validation.code(), "VALIDATION_ERROR");
    assert_eq!(validation.to_string(), "prompt is required");
    assert_eq!(api.generate(&request()).unwrap_err(), ApiError::InsufficientCredits("Not enough credits. Required: 4, Available: 2.5".into()));
    assert_eq!(api.account().unwrap_err(), ApiError::Unauthorized);
    assert_eq!(api.account().unwrap_err(), ApiError::Forbidden("API access needs the Master plan".into()));
    assert_eq!(api.image(&RemoteId::from("lbtqzujik7iwt8h")).unwrap_err(), ApiError::NotFound("Image not found".into()));
    // POST, so the 502 is reported at once instead of being retried.
    assert!(matches!(api.create_folder("Renders").unwrap_err(), ApiError::Server { status: 502, .. }));
    assert!(matches!(api.create_folder("Renders").unwrap_err(), ApiError::Decode(_)));

    let seen = server.seen();
    assert_eq!(seen.len(), 8, "no request may be repeated after a 4xx: {seen:?}");
    // The key is sent trimmed, as a bearer token, with our user agent, on every call.
    assert!(seen.iter().all(|request| request.header("authorization") == Some(&format!("Bearer {KEY}")[..])));
    assert!(seen.iter().all(|request| request.header("user-agent") == Some("SuperImageTests/1")));
    assert_eq!(seen[0].path(), "/v1/generate");
    assert_eq!(seen[0].json()["prompt"], "a lighthouse");
    assert_eq!(seen[5].path(), "/v1/images/lbtqzujik7iwt8h");
}

#[test]
fn a_rate_limited_write_waits_for_retry_after_and_then_succeeds() {
    let server = serve(vec![
        // The header (1 s) wins over the body's 45 s.
        Reply::json(429, json!({"error": {"code": "RATE_LIMITED", "message": "Too many requests", "retryAfter": 45}})).header("Retry-After", 1),
        Reply::json(200, json!({"batchId": "al8oqgd1iit6jdr", "method": "Vanilla/text2img", "type": "GENERATE", "creditsRemaining": 4993})),
    ]);
    let api = api_for(&server);
    let started = Instant::now();
    let submitted = api.generate(&request()).unwrap();
    let elapsed = started.elapsed();
    assert_eq!(submitted.batch_id, RemoteId::from("al8oqgd1iit6jdr"));
    assert_eq!(server.seen().len(), 2);
    assert!(elapsed >= Duration::from_millis(950) && elapsed < Duration::from_secs(5), "waited {elapsed:?}");
}

#[test]
fn a_write_is_never_repeated_after_a_server_error() {
    // The job may have been accepted and charged before the error: sending it again could pay
    // twice. A retry would get the 200 and succeed, so the error proves there was none.
    let generate =
        serve(vec![Reply::json(500, error("INTERNAL_ERROR", "Something went wrong")), Reply::json(200, json!({"batchId": "second-attempt"}))]);
    let api = api_for(&generate);
    assert_eq!(api.generate(&request()).unwrap_err(), ApiError::Server { status: 500, message: "Something went wrong".into() });
    assert_eq!(generate.seen().len(), 1);

    let move_image = serve(vec![Reply::raw(503, "Service Unavailable"), Reply::json(200, json!({"success": true}))]);
    let api = api_for(&move_image);
    assert!(matches!(api.move_image(&RemoteId::from("img1"), None).unwrap_err(), ApiError::Server { status: 503, .. }));
    let seen = move_image.seen();
    assert_eq!(seen.len(), 1);
    assert_eq!((seen[0].method.as_str(), seen[0].path()), ("POST", "/v1/images/img1/move"));
    // "No folder" is folder 0, the uncategorised gallery.
    assert_eq!(seen[0].json(), json!({"folderId": 0}));
}

#[test]
fn a_write_whose_answer_breaks_off_may_have_been_charged_and_is_not_sent_again() {
    let accepted = json!({"batchId": "al8oqgd1iit6jdr"}).to_string();
    let server = serve(vec![
        // Announces gzip and sends something else, as a broken proxy does.
        Reply::raw(200, accepted.clone()).header("Content-Encoding", "gzip"),
        // Announces more than it sends.
        Reply::raw(200, accepted).without_length().header("Content-Length", 5000),
    ]);
    let api = api_for(&server);
    for broken in ["not gzip", "cut off"] {
        let error = api.generate(&request()).unwrap_err();
        assert!(matches!(error, ApiError::NoAnswer(_)) && !error.is_retryable(), "{broken}: {error:?}");
    }
    assert_eq!(server.seen().len(), 2, "each was sent once");
}

#[test]
fn a_null_reads_like_a_missing_field() {
    let server = serve(vec![
        Reply::json(200, json!({"batchId": "b7", "method": null, "type": null, "creditsRemaining": null})),
        Reply::json(
            200,
            json!({"items": [{"id": "i1", "batchId": "b7", "status": "completed", "url": "https://example.com/a.png", "prompt": null, "model": null,
                              "width": null, "createdAt": null}],
                   "pagination": {"page": 1, "perPage": null, "totalItems": 1, "totalPages": null}}),
        ),
    ]);
    let api = api_for(&server);
    assert_eq!(api.generate(&request()).unwrap().batch_id, RemoteId::from("b7"), "the job is paid: its id must come through");
    let page = api.images(&superimage_api::ImageQuery { batch_id: Some("b7".into()), ..Default::default() }).unwrap();
    assert_eq!((page.items[0].id.as_str(), page.items[0].prompt.as_str(), page.items[0].width), ("i1", "", 0));
}

#[test]
fn listings_follow_every_page_and_stop_at_the_last() {
    let lora = |id: &str| json!({"id": id, "name": id, "slug": id, "triggerWords": ["retro"]});
    // The server caps pages at 2 items and echoes the perPage it was sent, as /models does.
    let page = |page: u32, ids: &[&str]| {
        Reply::json(
            200,
            json!({"items": ids.iter().map(|id| lora(id)).collect::<Vec<_>>(),
                   "pagination": {"page": page, "perPage": 100, "totalItems": 5, "totalPages": 3}}),
        )
    };
    let server = serve(vec![page(1, &["a", "b"]), page(2, &["c", "d"]), page(3, &["e"])]);
    let api = api_for(&server);
    let loras = api.loras(&RemoteId::from("pw77ym1w11a78vp"), None).unwrap();
    let ids: Vec<&str> = loras.iter().map(|lora| lora.id.as_str()).collect();
    assert_eq!(ids, ["a", "b", "c", "d", "e"]);
    let seen = server.seen();
    assert_eq!(seen.len(), 3, "a fourth request would mean the last page was not recognised");
    for (index, request) in seen.iter().enumerate() {
        assert_eq!(request.path(), "/v1/loras");
        assert_eq!(request.query("modelId").as_deref(), Some("pw77ym1w11a78vp"));
        assert_eq!(request.query("page"), Some((index + 1).to_string()));
        assert_eq!(request.query("perPage").as_deref(), Some("100"));
    }
}

#[test]
fn an_empty_page_ends_a_listing_even_when_more_are_announced() {
    let server = serve(vec![
        Reply::json(200, json!({"items": [{"id": "m1", "title": "One"}], "pagination": {"page": 1, "perPage": 20, "totalPages": 9}})),
        Reply::json(200, json!({"items": [], "pagination": {"page": 2, "perPage": 20, "totalPages": 9}})),
    ]);
    let api = api_for(&server);
    let models = api.models(ModelList::Images).unwrap();
    assert_eq!(models.len(), 1);
    let seen = server.seen();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[0].query("type"), None, "the image listing asks for every kind but video");
}

#[test]
fn both_rate_budgets_are_read_from_the_headers_of_their_own_requests() {
    let reset_reads = unix_now() + 37;
    let reset_writes = unix_now() + 51;
    let server = serve(vec![
        Reply::json(200, json!({"id": "u1", "credits": 12.5}))
            .header("X-RateLimit-Limit", 60)
            .header("X-RateLimit-Remaining", 41)
            .header("X-RateLimit-Reset", reset_reads),
        Reply::json(201, json!({"id": "f1", "name": "Renders"}))
            .header("X-RateLimit-Limit", 10)
            .header("X-RateLimit-Remaining", 3)
            .header("X-RateLimit-Reset", reset_writes),
        // An answer without rate headers leaves what is known alone.
        Reply::json(200, json!({"id": "u1", "credits": 11.5})),
    ]);
    let api = api_for(&server);
    assert_eq!(api.account().unwrap().credits, 12.5);
    assert_eq!(api.create_folder("Renders").unwrap().id, RemoteId::from("f1"));
    api.account().unwrap();
    let status = api.rate_status();
    assert_eq!(status.reads, RateBudget { limit: 60, remaining: 41, reset_at: reset_reads });
    assert_eq!(status.writes, RateBudget { limit: 10, remaining: 3, reset_at: reset_writes });
}

#[test]
fn downloads_stop_at_the_size_cap_whether_or_not_the_size_is_announced() {
    let file = vec![7u8; 2000];
    let server =
        serve(vec![Reply::raw(200, file.clone()), Reply::raw(200, file.clone()).without_length(), Reply::raw(200, file.clone()).without_length()]);
    let api = api_for(&server);
    let url = format!("{}/generations/result.png", server.origin);
    assert_eq!(api.download(&url, 1000).unwrap_err(), ApiError::TooLarge(1000));
    assert_eq!(api.download(&url, 1999).unwrap_err(), ApiError::TooLarge(1999));
    assert_eq!(api.download(&url, 2000).unwrap(), file);
    // Result files are public: the key never goes to a download host.
    assert!(server.seen().iter().all(|request| request.header("authorization").is_none()));
}

#[test]
fn downloads_accept_only_https_from_public_hosts() {
    let api = HttpApi::new(ApiConfig::default());
    for url in [
        "http://riku-assets.com/a.png",
        "https://127.0.0.1/a.png",
        "https://[::1]/a.png",
        "https://localhost/a.png",
        "ftp://riku-assets.com/a.png",
        "not a url",
    ] {
        let error = api.download(url, 1000).unwrap_err();
        assert!(matches!(error, ApiError::Invalid { .. }), "{url}: {error:?}");
    }
    // No key is needed to download, but every API call needs one.
    assert_eq!(api.account().unwrap_err(), ApiError::NoKey);
}

#[test]
fn a_server_that_falls_silent_is_given_up_on_and_a_slow_one_is_not() {
    let pause = Duration::from_millis(300);
    let server = serve(vec![
        // Longer than the timeout in all, but something arrives all the time.
        Reply::raw(200, vec![7u8; 60_000]).drip(6, pause),
        // Two tries, both silent in the middle of the file.
        Reply::raw(200, vec![7u8; 60_000]).drip(2, Duration::from_secs(20)),
    ]);
    let api = patient_api(&server, Duration::from_secs(1));
    assert_eq!(api.download(&format!("{}/slow.png", server.origin), 1 << 20).unwrap().len(), 60_000);
    let started = Instant::now();
    let error = api.download(&format!("{}/silent.png", server.origin), 1 << 20).unwrap_err();
    assert!(error.is_outage(), "{error:?}");
    assert!(started.elapsed() < Duration::from_secs(8), "gave up after {:?}", started.elapsed());
}

#[test]
fn a_write_waits_longer_than_a_read_and_health_follows_the_last_answer() {
    let late = Duration::from_millis(1500);
    let submitted = || Reply::json(200, json!({"batchId": "b"}));
    let server = serve(vec![submitted().late(late), submitted().late(Duration::from_secs(6)), Reply::json(404, error("NOT_FOUND", "gone"))]);
    let api = patient_api(&server, Duration::from_secs(1));
    assert_eq!(api.health(), superimage_api::Health::default(), "nothing known is not an outage");
    assert!(api.generate(&request()).is_ok(), "an answer after {late:?} is still taken: giving up leaves open who paid");
    let error = api.generate(&request()).unwrap_err();
    assert!(matches!(error, ApiError::NoAnswer(_)), "{error:?}");
    assert!(api.health().outage.is_some_and(|outage| outage.error == error.to_string()));
    // The scripted server answers one connection at a time: let the late one finish.
    std::thread::sleep(Duration::from_secs(4));
    assert!(api.image(&RemoteId::from("i")).is_err());
    assert_eq!(api.health().outage, None, "a refusal is an answer too");
}
