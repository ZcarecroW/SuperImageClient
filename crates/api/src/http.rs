//! The real client: Supermachine over HTTPS with ureq 3 (see the `rust-http-client` skill).
//!
//! Every call blocks. Rate limits are tracked from the response headers and respected before a
//! request is sent; 429 answers are waited out and retried. Reads (GET) are also retried after
//! server and network errors; writes never are, because the server may already have accepted
//! (and charged for) a write whose answer got lost.
//!
//! A server that stops answering is given up on by silence, not by size: every wait for the
//! next bytes is bounded (`stall`), so a hung call ends within seconds while a large file on a
//! slow line may take its time.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::Read;
use std::net::IpAddr;
use std::sync::{Mutex, PoisonError, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use log::{debug, warn};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use superimage_core::RemoteId;
use superimage_core::remote::{
    Account, Category, Character, DryRun, Folder, FolderSort, ImagePrompt, Lora, Model, Page, RemoteImage, RemoteVideo, Submitted,
};
use superimage_core::request::{ClassicRequest, GemRequest, ToolKind, ToolRequest};
use ureq::Agent;
use ureq::http::{HeaderMap, Response, StatusCode, Uri};

use crate::{Api, ApiError, Health, ImageQuery, ModelList, Outage, RateBudget, RateStatus};

/// Connect budget (DNS, TCP and TLS handshake): a server that does not answer within this is down.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// Whole-request budget for downloads. Results can be hundreds of MB on a slow line; one that
/// stands still ends much earlier ([`STALL_TIMEOUT`]).
pub(crate) const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(30 * 60);
/// The longest silence in the middle of a transfer (no byte read or written) before it counts
/// as dead.
pub(crate) const STALL_TIMEOUT: Duration = Duration::from_secs(30);
/// How much longer than a read a write may think: image to prompt answers with its result, and
/// giving up on a write leaves open whether it was charged.
const WRITE_PATIENCE: u32 = 3;
/// Whole-request budget for a write, with its upload (a 50 MB picture on a slow line).
const WRITE_TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// The largest JSON answer read. The biggest real one (a page of 100 premium models with their
/// input schemas) is well below 1 MB.
const MAX_JSON_BYTES: u64 = 16 * 1024 * 1024;
/// The largest error body read; error bodies only matter for their message.
const MAX_ERROR_BYTES: u64 = 64 * 1024;
/// Listings ask for this many items per page (`/models` silently caps it at 20).
const PER_PAGE: u32 = 100;
/// A listing stops after this many pages even if the server says there are more, so a server
/// that always answers "has more" cannot keep a worker busy forever.
const MAX_PAGES: u32 = 100;
/// Retries after a 429 (the API rejected the request, so retrying is always safe).
const RATE_LIMIT_RETRIES: u32 = 2;
/// The wait after a 429 when neither `Retry-After` nor the body says how long.
const DEFAULT_RETRY_AFTER_SECS: u64 = 10;
/// The longest wait after a 429, whatever the server asks for.
const MAX_RETRY_AFTER_SECS: u64 = 90;
/// Waits before the retries of a GET after a server or network error. One that got no answer is
/// tried again once only: each try has already waited out the whole timeout.
const GET_BACKOFF: [Duration; 2] = [Duration::from_secs(1), Duration::from_secs(3)];
/// After a budget's reset time, wait this much longer: the server's clock and ours differ a little.
const RESET_SLACK_SECS: f64 = 0.5;
/// The longest wait for an exhausted budget. Windows are 60 s, so a longer wait means the reset
/// time is wrong, not that waiting longer helps.
const MAX_BUDGET_WAIT_SECS: f64 = 65.0;
/// Redirect hops followed for a download (CDNs and GitHub use one or two).
const MAX_DOWNLOAD_REDIRECTS: u32 = 5;

#[derive(Clone, Debug)]
pub struct ApiConfig {
    pub base_url: String,
    /// Sent as `User-Agent`.
    pub user_agent: String,
    /// How long to wait for the answer to a read (writes get [`WRITE_PATIENCE`] times that,
    /// and a transfer that makes progress may take longer).
    pub timeout: Duration,
    /// Lets [`Api::download`] fetch `http://` and local addresses. Only for tests against a local
    /// server: the app leaves it off so a result URL can never point the client at the user's
    /// own network.
    pub allow_insecure_downloads: bool,
}

impl Default for ApiConfig {
    fn default() -> Self {
        Self {
            base_url: crate::DEFAULT_BASE_URL.to_owned(),
            user_agent: format!("SuperImageStudio/{}", env!("CARGO_PKG_VERSION")),
            timeout: Duration::from_secs(30),
            allow_insecure_downloads: false,
        }
    }
}

/// The HTTP methods the API uses. GET spends the read budget, everything else the write budget.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Method {
    Get,
    Post,
    Put,
    Delete,
}

impl Method {
    fn name(self) -> &'static str {
        match self {
            Method::Get => "GET",
            Method::Post => "POST",
            Method::Put => "PUT",
            Method::Delete => "DELETE",
        }
    }

    fn is_read(self) -> bool {
        self == Method::Get
    }
}

/// See the module documentation.
pub struct HttpApi {
    config: ApiConfig,
    /// `base_url` without a trailing slash, so paths can start with one.
    base: String,
    /// One agent for every call: clones share its connection pool.
    agent: Agent,
    key: RwLock<Option<String>>,
    rates: Mutex<RateStatus>,
    pulse: Mutex<Pulse>,
}

/// What the last calls say about Supermachine (see [`Health`]).
#[derive(Default)]
struct Pulse {
    outage: Option<Outage>,
    /// The calls waiting for an answer right now, by number, and when they were sent.
    waiting: BTreeMap<u64, Instant>,
    next: u64,
    /// When Supermachine answered last: a call sent before that and lost says nothing new.
    answered: Option<Instant>,
}

impl HttpApi {
    pub fn new(config: ApiConfig) -> Self {
        let agent = build_agent(&config.user_agent, config.timeout);
        let base = config.base_url.trim_end_matches('/').to_owned();
        Self { config, base, agent, key: RwLock::new(None), rates: Mutex::new(RateStatus::default()), pulse: Mutex::default() }
    }

    fn key(&self) -> Result<String, ApiError> {
        let key = self.key.read().unwrap_or_else(PoisonError::into_inner).clone().ok_or(ApiError::NoKey)?;
        // A pasted key with a stray control character would otherwise fail deep inside ureq with
        // an unreadable "invalid header value".
        if key.chars().any(|c| !c.is_ascii_graphic()) {
            return Err(ApiError::Invalid {
                message: "The API key contains characters that cannot be sent. Check it in Settings → Accounts.".into(),
                available_resolutions: Vec::new(),
            });
        }
        Ok(key)
    }

    /// One API call with the rate-limit and retry policy from the module documentation; returns
    /// the body of the 2xx answer.
    fn call(&self, method: Method, path: &str, query: &[(&str, String)], body: Option<&Value>) -> Result<Vec<u8>, ApiError> {
        let key = self.key()?;
        let url = format!("{}{}", self.base, path);
        let body = match body {
            Some(value) => Some(serde_json::to_vec(value).map_err(|error| invalid(format!("The request could not be encoded: {error}.")))?),
            None => None,
        };
        let mut rate_retries = 0;
        let mut get_retries: usize = 0;
        loop {
            self.wait_for_budget(method);
            let error = match self.send(method, &url, path, query, body.as_deref(), &key) {
                Ok(bytes) => return Ok(bytes),
                Err(error) => error,
            };
            match &error {
                // The API rejected the request, so even a write can be sent again.
                ApiError::RateLimited { retry_after_secs } if rate_retries < RATE_LIMIT_RETRIES => {
                    rate_retries += 1;
                    let wait = (*retry_after_secs).min(MAX_RETRY_AFTER_SECS);
                    debug!("{} {path}: rate limited, retrying in {wait} s", method.name());
                    std::thread::sleep(Duration::from_secs(wait));
                }
                ApiError::Server { .. } | ApiError::Network(_) | ApiError::NoAnswer(_) if method.is_read() && get_retries < tries_after(&error) => {
                    let wait = GET_BACKOFF[get_retries];
                    get_retries += 1;
                    debug!("{} {path}: {error}; retrying in {} s", method.name(), wait.as_secs());
                    std::thread::sleep(wait);
                }
                _ => return Err(error),
            }
        }
    }

    fn pulse(&self) -> std::sync::MutexGuard<'_, Pulse> {
        self.pulse.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// One HTTP exchange, no retries; notes how Supermachine is doing ([`Api::health`]).
    fn send(&self, method: Method, url: &str, path: &str, query: &[(&str, String)], body: Option<&[u8]>, key: &str) -> Result<Vec<u8>, ApiError> {
        let sent = Instant::now();
        let call = {
            let mut pulse = self.pulse();
            pulse.next += 1;
            let call = pulse.next;
            pulse.waiting.insert(call, sent);
            call
        };
        let result = self.exchange(method, url, path, query, body, key);
        let mut pulse = self.pulse();
        pulse.waiting.remove(&call);
        match &result {
            Err(error) if error.is_outage() => {
                if pulse.answered.is_some_and(|answered| answered > sent) {
                    return result;
                }
                let since = pulse.outage.as_ref().map_or_else(superimage_core::now_millis, |outage| outage.since);
                pulse.outage = Some(Outage { since, error: error.to_string() });
            }
            // Any other answer, a refusal too, shows that it is there.
            _ => {
                pulse.outage = None;
                pulse.answered = Some(Instant::now());
            }
        }
        drop(pulse);
        result
    }

    fn exchange(&self, method: Method, url: &str, path: &str, query: &[(&str, String)], body: Option<&[u8]>, key: &str) -> Result<Vec<u8>, ApiError> {
        let started = Instant::now();
        let auth = format!("Bearer {key}");
        let query = query.iter().map(|(name, value)| (*name, value.as_str()));
        let patience = self.config.timeout * WRITE_PATIENCE;
        let result = match method {
            Method::Get => self.agent.get(url).header("Authorization", &auth).header("Accept", "application/json").query_pairs(query).call(),
            Method::Delete => self
                .agent
                .delete(url)
                .header("Authorization", &auth)
                .header("Accept", "application/json")
                .query_pairs(query)
                .config()
                .timeout_per_read(Some(patience))
                .timeout_recv_response(Some(patience))
                .timeout_global(Some(WRITE_TIMEOUT))
                .build()
                .call(),
            Method::Post | Method::Put => {
                let builder = if method == Method::Post { self.agent.post(url) } else { self.agent.put(url) };
                builder
                    .header("Authorization", &auth)
                    .header("Accept", "application/json")
                    .query_pairs(query)
                    .content_type("application/json")
                    .config()
                    .timeout_per_read(Some(patience))
                    .timeout_recv_response(Some(patience))
                    .timeout_global(Some(WRITE_TIMEOUT))
                    .build()
                    .send(body.unwrap_or(&b"{}"[..]))
            }
        };
        let mut response = result.map_err(|error| {
            debug!("{} {path} failed after {} ms: {error}", method.name(), started.elapsed().as_millis());
            if method.is_read() { transport_error(error) } else { write_error(error) }
        })?;
        let status = response.status();
        debug!("{} {path} -> {} in {} ms", method.name(), status.as_u16(), started.elapsed().as_millis());
        self.record_rate(method, response.headers());
        if status.is_success() {
            return response.body_mut().with_config().limit(MAX_JSON_BYTES).read_to_vec().map_err(|error| match transport_error(error) {
                // A write was accepted, whatever became of the answer.
                ApiError::Network(why) if !method.is_read() => ApiError::NoAnswer(why),
                other => other,
            });
        }
        let retry_after = header_u64(response.headers(), "retry-after");
        let text = response.body_mut().with_config().limit(MAX_ERROR_BYTES).lossy_utf8(true).read_to_string().unwrap_or_default();
        let error = error_from_response(status.as_u16(), &text, retry_after, path);
        debug!("{} {path}: {}", method.name(), error.code());
        Err(error)
    }

    fn get<T: DeserializeOwned>(&self, path: &str, query: &[(&str, String)]) -> Result<T, ApiError> {
        decode(&self.call(Method::Get, path, query, None)?, path)
    }

    fn post<T: DeserializeOwned>(&self, path: &str, body: &Value) -> Result<T, ApiError> {
        decode(&self.call(Method::Post, path, &[], Some(body))?, path)
    }

    /// Every page of a listing, concatenated.
    fn all_pages<T: DeserializeOwned>(&self, path: &str, query: &[(&str, String)]) -> Result<Vec<T>, ApiError> {
        let mut items = Vec::new();
        for page in 1..=MAX_PAGES {
            let mut paged = query.to_vec();
            paged.push(("page", page.to_string()));
            paged.push(("perPage", PER_PAGE.to_string()));
            let answer: Page<T> = self.get(path, &paged)?;
            let empty = answer.items.is_empty();
            items.extend(answer.items);
            // Judge "more pages" by the page we asked for: the server's echo is not needed then.
            let pagination = superimage_core::remote::Pagination { page, ..answer.pagination };
            if empty || !pagination.has_next() {
                return Ok(items);
            }
        }
        warn!("{path}: stopped after {MAX_PAGES} pages although the server reports more");
        Ok(items)
    }

    /// Sleeps while the budget `method` spends is used up (see [`budget_wait`]).
    fn wait_for_budget(&self, method: Method) {
        let budget = {
            let rates = self.rates.lock().unwrap_or_else(PoisonError::into_inner);
            if method.is_read() { rates.reads } else { rates.writes }
        };
        if let Some(wait) = budget_wait(&budget, unix_now()) {
            debug!("{} budget used up; waiting {:.1} s for its reset", if method.is_read() { "read" } else { "write" }, wait.as_secs_f64());
            std::thread::sleep(wait);
        }
    }

    fn record_rate(&self, method: Method, headers: &HeaderMap) {
        let limit = header_u64(headers, "x-ratelimit-limit");
        let remaining = header_u64(headers, "x-ratelimit-remaining");
        let reset = header_u64(headers, "x-ratelimit-reset");
        if limit.is_none() && remaining.is_none() && reset.is_none() {
            return;
        }
        // The limit says which budget answered (10 = writes, 60 = reads); the method decides
        // when the limit is missing or has a value this build does not know.
        let is_read = match limit {
            Some(10) => false,
            Some(60) => true,
            _ => method.is_read(),
        };
        let mut rates = self.rates.lock().unwrap_or_else(PoisonError::into_inner);
        let budget = if is_read { &mut rates.reads } else { &mut rates.writes };
        if let Some(limit) = limit {
            budget.limit = u32::try_from(limit).unwrap_or(u32::MAX);
        }
        if let Some(remaining) = remaining {
            budget.remaining = u32::try_from(remaining).unwrap_or(u32::MAX);
        }
        if let Some(reset) = reset {
            budget.reset_at = reset_to_unix(reset, unix_now());
        }
    }

    /// The `POST /generate` body with `dryRun` set by the call, not by the request: a price check
    /// must never go out as a paid generation.
    fn generate_body(request: &ClassicRequest, dry_run: bool) -> Result<Value, ApiError> {
        let mut body = serde_json::to_value(request).map_err(|error| invalid(format!("The request could not be encoded: {error}.")))?;
        if let Value::Object(map) = &mut body {
            if dry_run {
                map.insert("dryRun".into(), Value::Bool(true));
            } else {
                map.remove("dryRun");
            }
        }
        Ok(body)
    }
}

impl Api for HttpApi {
    fn set_key(&self, key: Option<String>) {
        let key = key.map(|key| key.trim().to_owned()).filter(|key| !key.is_empty());
        *self.key.write().unwrap_or_else(PoisonError::into_inner) = key;
    }

    fn has_key(&self) -> bool {
        self.key.read().unwrap_or_else(PoisonError::into_inner).is_some()
    }

    fn rate_status(&self) -> RateStatus {
        *self.rates.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn health(&self) -> Health {
        let pulse = self.pulse();
        Health { outage: pulse.outage.clone(), waiting: pulse.waiting.values().min().map(Instant::elapsed) }
    }

    fn probe(&self) -> Result<(), ApiError> {
        let key = self.key()?;
        let url = format!("{}/user", self.base);
        self.send(Method::Get, &url, "/user", &[], None, &key).map(drop)
    }

    fn account(&self) -> Result<Account, ApiError> {
        self.get("/user", &[])
    }

    fn check_key(&self, key: &str) -> Result<Account, ApiError> {
        let key = key.trim();
        if key.is_empty() || key.chars().any(|c| !c.is_ascii_graphic()) {
            return Err(invalid("The API key contains spaces or characters that cannot be sent. Copy it again.".into()));
        }
        self.wait_for_budget(Method::Get);
        let url = format!("{}/user", self.base);
        decode(&self.send(Method::Get, &url, "/user", &[], None, key)?, "/user")
    }

    fn models(&self, list: ModelList) -> Result<Vec<Model>, ApiError> {
        match list {
            ModelList::Images => self.all_pages("/models", &[]),
            ModelList::Videos => self.all_pages("/models", &[("type", "video".to_owned())]),
        }
    }

    fn gem_models(&self) -> Result<Vec<Model>, ApiError> {
        self.all_pages("/models/gems", &[])
    }

    fn gem_model(&self, id: &RemoteId) -> Result<Model, ApiError> {
        let path = format!("/models/gems/id/{}", segment(id)?);
        decode_single(&self.call(Method::Get, &path, &[], None)?, &path, &["model", "data"])
    }

    fn model_categories(&self) -> Result<Vec<Category>, ApiError> {
        Ok(self.get::<Page<Category>>("/models/categories", &[])?.items)
    }

    fn loras(&self, model_id: &RemoteId, category: Option<&RemoteId>) -> Result<Vec<Lora>, ApiError> {
        require_id(model_id)?;
        self.all_pages("/loras", &listing_query(model_id, category))
    }

    fn lora_categories(&self) -> Result<Vec<Category>, ApiError> {
        Ok(self.get::<Page<Category>>("/loras/categories", &[])?.items)
    }

    fn characters(&self, model_id: &RemoteId, category: Option<&RemoteId>) -> Result<Vec<Character>, ApiError> {
        require_id(model_id)?;
        self.all_pages("/characters", &listing_query(model_id, category))
    }

    fn character_categories(&self) -> Result<Vec<Category>, ApiError> {
        Ok(self.get::<Page<Category>>("/characters/categories", &[])?.items)
    }

    fn generate(&self, request: &ClassicRequest) -> Result<Submitted, ApiError> {
        if request.dry_run {
            return Err(invalid("This request is marked as a price check; use a dry run for it, not a generation.".into()));
        }
        let submitted: Submitted = self.post("/generate", &Self::generate_body(request, false)?)?;
        require_batch(submitted, "/generate")
    }

    fn dry_run(&self, request: &ClassicRequest) -> Result<DryRun, ApiError> {
        let answer: Value = self.post("/generate", &Self::generate_body(request, true)?)?;
        match answer.get("resolved") {
            Some(resolved @ Value::Object(_)) => {
                serde_json::from_value(resolved.clone()).map_err(|error| ApiError::Decode(format!("the price check's answer: {error}")))
            }
            _ => Err(ApiError::Decode("the price check returned no price".into())),
        }
    }

    fn generate_gem(&self, request: &GemRequest) -> Result<Submitted, ApiError> {
        if request.dry_run {
            return Err(invalid("This premium request is marked as a price check; it was not sent as a generation.".into()));
        }
        let body = serde_json::to_value(request).map_err(|error| invalid(format!("The request could not be encoded: {error}.")))?;
        let submitted: Submitted = self.post("/generate/gem", &body)?;
        require_batch(submitted, "/generate/gem")
    }

    fn tool(&self, request: &ToolRequest) -> Result<Submitted, ApiError> {
        if request.tool == ToolKind::ImageToPrompt {
            return Err(invalid("Image to prompt answers at once and is not run as a background tool.".into()));
        }
        let path = format!("/{}", request.tool.path());
        let submitted: Submitted = self.post(&path, &request.body())?;
        require_batch(submitted, &path)
    }

    fn image_to_prompt(&self, image: &str) -> Result<ImagePrompt, ApiError> {
        let mut body = Map::new();
        body.insert("image".into(), Value::from(image));
        let path = format!("/{}", ToolKind::ImageToPrompt.path());
        self.post(&path, &Value::Object(body))
    }

    fn images(&self, query: &ImageQuery) -> Result<Page<RemoteImage>, ApiError> {
        let mut params = Vec::new();
        if let Some(batch) = &query.batch_id {
            params.push(("batchId", batch.0.clone()));
        }
        if let Some(folder) = &query.folder_id {
            params.push(("folderId", folder.0.clone()));
        }
        if query.page > 0 {
            params.push(("page", query.page.to_string()));
        }
        if query.per_page > 0 {
            params.push(("perPage", query.per_page.to_string()));
        }
        self.get("/images", &params)
    }

    fn image(&self, id: &RemoteId) -> Result<RemoteImage, ApiError> {
        let path = format!("/images/{}", segment(id)?);
        decode_single(&self.call(Method::Get, &path, &[], None)?, &path, &["image", "data"])
    }

    fn move_image(&self, id: &RemoteId, folder: Option<&RemoteId>) -> Result<(), ApiError> {
        let path = format!("/images/{}/move", segment(id)?);
        let folder = match folder {
            Some(folder) if !folder.is_empty() => Value::from(folder.0.clone()),
            _ => Value::from(0),
        };
        let mut body = Map::new();
        body.insert("folderId".into(), folder);
        self.call(Method::Post, &path, &[], Some(&Value::Object(body))).map(drop)
    }

    fn delete_image(&self, id: &RemoteId) -> Result<(), ApiError> {
        let path = format!("/images/{}", segment(id)?);
        self.call(Method::Delete, &path, &[], None).map(drop)
    }

    fn videos(&self, batch_id: Option<&RemoteId>, page: u32) -> Result<Page<RemoteVideo>, ApiError> {
        let mut params = Vec::new();
        if let Some(batch) = batch_id {
            params.push(("batchId", batch.0.clone()));
        }
        if page > 0 {
            params.push(("page", page.to_string()));
        }
        self.get("/videos", &params)
    }

    fn video(&self, id: &RemoteId) -> Result<RemoteVideo, ApiError> {
        let path = format!("/videos/{}", segment(id)?);
        decode_single(&self.call(Method::Get, &path, &[], None)?, &path, &["video", "data"])
    }

    fn delete_video(&self, id: &RemoteId) -> Result<(), ApiError> {
        let path = format!("/videos/{}", segment(id)?);
        self.call(Method::Delete, &path, &[], None).map(drop)
    }

    fn folders(&self, sort: FolderSort) -> Result<Vec<Folder>, ApiError> {
        let (by, order) = sort.query();
        self.all_pages("/folders", &[("sortBy", by.to_owned()), ("orderBy", order.to_owned())])
    }

    fn folder(&self, id: &RemoteId) -> Result<Folder, ApiError> {
        let path = format!("/folders/{}", segment(id)?);
        decode_single(&self.call(Method::Get, &path, &[], None)?, &path, &["folder", "data"])
    }

    fn create_folder(&self, name: &str) -> Result<Folder, ApiError> {
        let mut body = Map::new();
        body.insert("name".into(), Value::from(name));
        let folder: Folder = decode_single(&self.call(Method::Post, "/folders", &[], Some(&Value::Object(body)))?, "/folders", &["folder", "data"])?;
        if folder.id.is_empty() {
            return Err(ApiError::Decode("the new folder came back without an id".into()));
        }
        Ok(folder)
    }

    fn rename_folder(&self, id: &RemoteId, name: &str) -> Result<(), ApiError> {
        let path = format!("/folders/{}", segment(id)?);
        let mut body = Map::new();
        body.insert("name".into(), Value::from(name));
        self.call(Method::Put, &path, &[], Some(&Value::Object(body))).map(drop)
    }

    fn delete_folder(&self, id: &RemoteId, delete_images: bool) -> Result<(), ApiError> {
        let path = format!("/folders/{}", segment(id)?);
        let query = if delete_images { vec![("deleteImages", "true".to_owned())] } else { Vec::new() };
        self.call(Method::Delete, &path, &query, None).map(drop)
    }

    fn download(&self, url: &str, max_bytes: u64) -> Result<Vec<u8>, ApiError> {
        let max = max_bytes.min(crate::MAX_DOWNLOAD_BYTES);
        let rules = UrlRules { allow_insecure: self.config.allow_insecure_downloads, host_allowed: &|_| true };
        let mut retries = 0;
        loop {
            let started = Instant::now();
            let result = open_download(&self.agent, url, &rules).and_then(|response| read_capped(response, max));
            match result {
                Ok(bytes) => {
                    debug!("download of {} bytes in {} ms", bytes.len(), started.elapsed().as_millis());
                    return Ok(bytes);
                }
                // A download is a GET: retrying it cannot charge anything twice.
                Err(error @ (ApiError::Server { .. } | ApiError::Network(_) | ApiError::NoAnswer(_))) if retries < tries_after(&error) => {
                    debug!("download failed: {error}; retrying");
                    std::thread::sleep(GET_BACKOFF[retries]);
                    retries += 1;
                }
                Err(error) => return Err(error),
            }
        }
    }
}

/// How often a GET that failed with `error` is tried again.
fn tries_after(error: &ApiError) -> usize {
    if matches!(error, ApiError::NoAnswer(_)) { 1 } else { GET_BACKOFF.len() }
}

/// `modelId` and, when given, `categoryId` for the LoRA and character listings.
fn listing_query(model_id: &RemoteId, category: Option<&RemoteId>) -> Vec<(&'static str, String)> {
    let mut query = vec![("modelId", model_id.0.clone())];
    if let Some(category) = category.filter(|category| !category.is_empty()) {
        query.push(("categoryId", category.0.clone()));
    }
    query
}

/// The one agent configuration: errors as answers (to read their JSON and headers), our user
/// agent, and bounded waits: to connect, for the answer (`timeout`), for each further piece of
/// it, and in total. The environment's proxy settings apply (ureq default).
pub(crate) fn build_agent(user_agent: &str, timeout: Duration) -> Agent {
    // ureq unwraps the user agent into a header value on every request, so a control character
    // in it would panic there; keep printable ASCII only (an empty result sends ureq's default).
    let user_agent: String = user_agent.chars().filter(|c| c.is_ascii_graphic() || *c == ' ').collect();
    Agent::config_builder()
        .http_status_as_error(false)
        .timeout_resolve(Some(CONNECT_TIMEOUT))
        .timeout_connect(Some(CONNECT_TIMEOUT))
        .timeout_recv_response(Some(timeout))
        .timeout_per_read(Some(timeout.min(STALL_TIMEOUT)))
        .timeout_per_write(Some(STALL_TIMEOUT))
        // A body that keeps coming gets another share of time; a trickle still ends.
        .timeout_global(Some(timeout * 2))
        .user_agent(user_agent.trim())
        .build()
        .new_agent()
}

/// How long to wait before spending from `budget`: until its reset (plus slack, at most
/// [`MAX_BUDGET_WAIT_SECS`]) when it is used up, else not at all. `now` is unix seconds.
fn budget_wait(budget: &RateBudget, now: f64) -> Option<Duration> {
    if budget.limit == 0 || budget.remaining > 0 {
        return None;
    }
    let wait = budget.reset_at as f64 + RESET_SLACK_SECS - now;
    (wait > 0.0).then(|| Duration::from_secs_f64(wait.min(MAX_BUDGET_WAIT_SECS)))
}

/// `X-RateLimit-Reset` is documented as unix seconds; a small value can only be "seconds from
/// now", which some servers send instead, so both are understood.
fn reset_to_unix(reset: u64, now: f64) -> i64 {
    let reset = i64::try_from(reset).unwrap_or(i64::MAX);
    if reset < 1_000_000_000 {
        let now = now as i64;
        now.saturating_add(reset)
    } else {
        reset
    }
}

fn unix_now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|elapsed| elapsed.as_secs_f64()).unwrap_or(0.0)
}

fn header_u64(headers: &HeaderMap, name: &str) -> Option<u64> {
    headers.get(name)?.to_str().ok()?.trim().parse().ok()
}

fn invalid(message: String) -> ApiError {
    ApiError::Invalid { message, available_resolutions: Vec::new() }
}

/// `null` reads like a missing field, for which every struct has a default: one `null` must not
/// cost a whole page of pictures, or the batch id of a job that is already paid.
fn decode<T: DeserializeOwned>(bytes: &[u8], path: &str) -> Result<T, ApiError> {
    let wrong = |error: serde_json::Error| ApiError::Decode(format!("{path}: {error}"));
    let mut value: Value = serde_json::from_slice(bytes).map_err(wrong)?;
    drop_nulls(&mut value);
    serde_json::from_value(value).map_err(wrong)
}

fn drop_nulls(value: &mut Value) {
    match value {
        Value::Object(map) => {
            map.retain(|_, value| !value.is_null());
            map.values_mut().for_each(drop_nulls);
        }
        Value::Array(list) => {
            list.retain(|value| !value.is_null());
            list.iter_mut().for_each(drop_nulls);
        }
        _ => {}
    }
}

/// One object that the API may send bare or wrapped (`{"folder": {…}}`). The structs read every
/// field with a default, so a wrapped answer would otherwise decode silently as an empty object.
fn decode_single<T: DeserializeOwned>(bytes: &[u8], path: &str, wrappers: &[&str]) -> Result<T, ApiError> {
    let value: Value = decode(bytes, path)?;
    let inner = match &value {
        Value::Object(map) if !map.contains_key("id") => {
            wrappers.iter().find_map(|wrapper| map.get(*wrapper).filter(|inner| inner.is_object())).cloned().unwrap_or(value)
        }
        _ => value,
    };
    serde_json::from_value(inner).map_err(|error| ApiError::Decode(format!("{path}: {error}")))
}

/// A submission without a batch id cannot be followed; reporting it beats polling every image.
fn require_batch(submitted: Submitted, path: &str) -> Result<Submitted, ApiError> {
    if submitted.batch_id.is_empty() {
        return Err(ApiError::Decode(format!("{path}: the answer has no batch id to follow")));
    }
    Ok(submitted)
}

fn require_id(id: &RemoteId) -> Result<(), ApiError> {
    if id.is_empty() { Err(invalid("No id was given for this request.".into())) } else { Ok(()) }
}

/// `id` as one URL path segment. Ids come from the server and are plain letters and digits, but
/// a `/` or `?` in one must not change which endpoint is called.
fn segment(id: &RemoteId) -> Result<String, ApiError> {
    require_id(id)?;
    let mut out = String::with_capacity(id.0.len());
    for byte in id.0.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    Ok(out)
}

/// Turns a non-2xx answer into an error. `body` is the raw body (JSON error or anything else),
/// `what` names the request for a "not found" without a message.
pub(crate) fn error_from_response(status: u16, body: &str, retry_after_header: Option<u64>, what: &str) -> ApiError {
    let parsed: Option<Value> = serde_json::from_str(body).ok();
    let detail = parsed.as_ref().and_then(|value| value.get("error"));
    let code = detail.and_then(|detail| detail.get("code")).and_then(Value::as_str).unwrap_or_default();
    let message = detail
        .and_then(|detail| detail.get("message").or(Some(detail)))
        .and_then(Value::as_str)
        .or_else(|| parsed.as_ref().and_then(|value| value.get("message")).and_then(Value::as_str))
        .map(str::trim)
        .filter(|message| !message.is_empty())
        .map(str::to_owned);
    let reason = StatusCode::from_u16(status).ok().and_then(|status| status.canonical_reason()).unwrap_or("unexpected answer");
    let retry_after = || {
        let from_body = detail.and_then(|detail| detail.get("retryAfter")).and_then(Value::as_f64).filter(|secs| secs.is_finite() && *secs >= 0.0);
        // Whole seconds, like Retry-After; a fractional body value is rounded up.
        let from_body = from_body.map(|secs| secs.ceil() as u64);
        retry_after_header.or(from_body).unwrap_or(DEFAULT_RETRY_AFTER_SECS)
    };
    let resolutions = || {
        detail
            .and_then(|detail| detail.get("availableResolutions"))
            .and_then(Value::as_array)
            .map(|list| list.iter().map(|item| item.as_str().map_or_else(|| item.to_string(), str::to_owned)).collect())
            .unwrap_or_default()
    };
    match code {
        "UNAUTHORIZED" => return ApiError::Unauthorized,
        "FORBIDDEN" => return ApiError::Forbidden(message.unwrap_or_else(|| reason.to_owned())),
        "NOT_FOUND" => return ApiError::NotFound(message.unwrap_or_else(|| what.to_owned())),
        "VALIDATION_ERROR" | "INVALID_RESOLUTION" => {
            return ApiError::Invalid {
                message: message.unwrap_or_else(|| format!("Supermachine rejected the request (HTTP {status}).")),
                available_resolutions: resolutions(),
            };
        }
        "INSUFFICIENT_CREDITS" => return ApiError::InsufficientCredits(message.unwrap_or_else(|| "Not enough credits or gems for this job.".into())),
        "RATE_LIMITED" => return ApiError::RateLimited { retry_after_secs: retry_after() },
        _ => {}
    }
    match status {
        401 => ApiError::Unauthorized,
        402 => ApiError::InsufficientCredits(message.unwrap_or_else(|| "Not enough credits or gems for this job.".into())),
        403 => ApiError::Forbidden(message.unwrap_or_else(|| reason.to_owned())),
        404 | 410 => ApiError::NotFound(message.unwrap_or_else(|| what.to_owned())),
        413 => invalid("The request is too large for Supermachine; use a smaller image.".into()),
        429 => ApiError::RateLimited { retry_after_secs: retry_after() },
        400..=499 => invalid(message.unwrap_or_else(|| format!("Supermachine rejected the request (HTTP {status} {reason})."))),
        _ => ApiError::Server { status, message: message.unwrap_or_else(|| reason.to_owned()) },
    }
}

/// A transport failure in a short sentence: which part failed, not ureq's internals. A failure
/// while connecting is `Network` (nothing reached Supermachine, so a charged request may go
/// again); one while waiting for the answer is `NoAnswer` (it may have arrived and been charged).
pub(crate) fn transport_error(error: ureq::Error) -> ApiError {
    use std::io::ErrorKind;
    match error {
        ureq::Error::Timeout(ureq::Timeout::Connect | ureq::Timeout::Resolve) => ApiError::Network("connecting took too long".into()),
        // The request never got there whole, so nothing can have come of it.
        ureq::Error::Timeout(ureq::Timeout::SendRequest | ureq::Timeout::SendBody | ureq::Timeout::PerWrite) => {
            ApiError::Network("sending took too long".into())
        }
        ureq::Error::Timeout(_) => ApiError::NoAnswer("the answer took too long".into()),
        ureq::Error::HostNotFound => ApiError::Network("the server name could not be found".into()),
        ureq::Error::BodyExceedsLimit(limit) => ApiError::TooLarge(limit),
        ureq::Error::Json(error) => ApiError::Decode(error.to_string()),
        ureq::Error::Io(io) => match io.kind() {
            ErrorKind::ConnectionRefused => ApiError::Network("the connection was refused".into()),
            ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted | ErrorKind::UnexpectedEof | ErrorKind::BrokenPipe => {
                ApiError::NoAnswer("the connection was interrupted".into())
            }
            ErrorKind::PermissionDenied => ApiError::Network("the connection was blocked, perhaps by a firewall".into()),
            ErrorKind::TimedOut => ApiError::NoAnswer("the answer took too long".into()),
            // Certificate problems arrive as InvalidData wrapping a rustls error.
            ErrorKind::InvalidData => ApiError::Network("the secure connection failed (certificate problem)".into()),
            _ if is_dns_failure(&io) => ApiError::Network("the server name could not be found".into()),
            _ => ApiError::Network(io.to_string()),
        },
        ureq::Error::Rustls(_) | ureq::Error::Tls(_) | ureq::Error::Pem(_) | ureq::Error::TlsRequired => {
            ApiError::Network("the secure connection failed".into())
        }
        ureq::Error::ConnectionFailed | ureq::Error::ConnectProxyFailed(_) => ApiError::Network("the connection failed".into()),
        ureq::Error::Protocol(_) => ApiError::NoAnswer("the server sent a malformed answer".into()),
        ureq::Error::TooManyRedirects | ureq::Error::RedirectFailed => ApiError::Network("the server redirected the request too often".into()),
        ureq::Error::Http(_) | ureq::Error::BadUri(_) | ureq::Error::RequireHttpsOnly(_) => {
            invalid(format!("The request could not be sent: {error}."))
        }
        other => ApiError::Network(other.to_string()),
    }
}

/// [`transport_error`] for a request that changes something or costs money. Only what surely went
/// wrong before it was sent may count as `Network` and go out again; a failure this list does not
/// know may have come after Supermachine accepted it.
fn write_error(error: ureq::Error) -> ApiError {
    use std::io::ErrorKind;
    let nothing_sent = match &error {
        ureq::Error::Timeout(when) => {
            use ureq::Timeout::{Connect, PerWrite, Resolve, SendBody, SendRequest};
            matches!(when, Connect | Resolve | SendRequest | SendBody | PerWrite)
        }
        ureq::Error::Io(io) => {
            matches!(io.kind(), ErrorKind::ConnectionRefused | ErrorKind::PermissionDenied | ErrorKind::HostUnreachable | ErrorKind::NetworkUnreachable)
                || is_dns_failure(io)
                // rustls checks the certificate before anything is sent.
                || io.to_string().contains("invalid peer certificate")
        }
        ureq::Error::HostNotFound | ureq::Error::ConnectionFailed | ureq::Error::ConnectProxyFailed(_) | ureq::Error::TlsRequired => true,
        _ => false,
    };
    match transport_error(error) {
        ApiError::Network(why) if !nothing_sent => ApiError::NoAnswer(why),
        known => known,
    }
}

/// Name-resolution failures come back as plain I/O errors (ureq's own `HostNotFound` is rare):
/// WSAHOST_NOT_FOUND, WSATRY_AGAIN and WSANO_DATA on Windows, getaddrinfo's text elsewhere.
fn is_dns_failure(io: &std::io::Error) -> bool {
    if cfg!(windows) && matches!(io.raw_os_error(), Some(11001 | 11002 | 11004)) {
        return true;
    }
    let text = io.to_string().to_ascii_lowercase();
    text.contains("lookup address") || text.contains("name or service not known") || text.contains("nodename nor servname")
}

/// Which download addresses are acceptable.
pub(crate) struct UrlRules<'a> {
    /// Skips the https-only and public-host checks (tests against a local server).
    pub allow_insecure: bool,
    /// A further host check (the updater accepts only GitHub's hosts).
    pub host_allowed: &'a dyn Fn(&str) -> bool,
}

/// Refuses anything but `https://` to a named, non-local host, so a URL from an answer cannot
/// reach the user's own machine or network. The message names only scheme and host: signed
/// download URLs carry tokens in their query.
pub(crate) fn check_download_url(url: &str, rules: &UrlRules<'_>) -> Result<(), ApiError> {
    let uri: Uri = url.parse().map_err(|_| invalid("The download address is not a valid URL.".into()))?;
    let scheme = uri.scheme_str().unwrap_or_default().to_ascii_lowercase();
    let host = uri.host().unwrap_or_default().trim_start_matches('[').trim_end_matches(']').trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() || !matches!(scheme.as_str(), "https" | "http") {
        return Err(invalid("The download address is not a web address.".into()));
    }
    if !rules.allow_insecure {
        if scheme != "https" {
            return Err(invalid(format!("Refused to download from {scheme}://{host}: only https:// addresses are accepted.")));
        }
        if host.parse::<IpAddr>().is_ok() || host == "localhost" || host.ends_with(".localhost") {
            return Err(invalid(format!("Refused to download from {host}: only public server names are accepted.")));
        }
    }
    if !(rules.host_allowed)(&host) {
        return Err(invalid(format!("Refused to download from {host}: it is not where this file is published.")));
    }
    Ok(())
}

/// GETs `url` without credentials, following redirects by hand so every hop passes
/// [`check_download_url`] (ureq would follow a redirect to `http://` or a local address).
/// Returns the 2xx answer with its body still unread.
pub(crate) fn open_download(agent: &Agent, url: &str, rules: &UrlRules<'_>) -> Result<Response<ureq::Body>, ApiError> {
    let mut current = url.to_owned();
    for _ in 0..=MAX_DOWNLOAD_REDIRECTS {
        check_download_url(&current, rules)?;
        let mut response =
            agent.get(&current).config().timeout_global(Some(DOWNLOAD_TIMEOUT)).max_redirects(0).build().call().map_err(transport_error)?;
        let status = response.status();
        if status.is_success() {
            return Ok(response);
        }
        if status.is_redirection() {
            let location = response.headers().get("location").and_then(|value| value.to_str().ok()).map(str::to_owned);
            let Some(location) = location else {
                return Err(ApiError::Network("the server redirected the download to nowhere".into()));
            };
            current = resolve_location(&current, &location)?;
            continue;
        }
        let retry_after = header_u64(response.headers(), "retry-after");
        let body = response.body_mut().with_config().limit(MAX_ERROR_BYTES).lossy_utf8(true).read_to_string().unwrap_or_default();
        return Err(download_status_error(status.as_u16(), &body, retry_after));
    }
    Err(ApiError::Network("the server redirected the download too often".into()))
}

/// A CDN answers with plain statuses, not the API's JSON errors; "no API access" would mislead.
fn download_status_error(status: u16, body: &str, retry_after: Option<u64>) -> ApiError {
    match status {
        404 | 410 => ApiError::NotFound("the file is no longer available for download".into()),
        429 => error_from_response(status, body, retry_after, "download"),
        _ => {
            let reason = StatusCode::from_u16(status).ok().and_then(|status| status.canonical_reason()).unwrap_or("unexpected answer");
            ApiError::Server { status, message: format!("the download was refused ({reason})") }
        }
    }
}

/// The absolute address a `Location` header points to.
fn resolve_location(current: &str, location: &str) -> Result<String, ApiError> {
    let location = location.trim();
    if location.starts_with("https://") || location.starts_with("http://") {
        return Ok(location.to_owned());
    }
    let uri: Uri = current.parse().map_err(|_| invalid("The download address is not a valid URL.".into()))?;
    let scheme = uri.scheme_str().unwrap_or("https");
    if let Some(rest) = location.strip_prefix("//") {
        return Ok(format!("{scheme}://{rest}"));
    }
    if location.starts_with('/') {
        let authority = uri.authority().map(|authority| authority.as_str()).unwrap_or_default();
        return Ok(format!("{scheme}://{authority}{location}"));
    }
    Err(ApiError::Network("the server redirected the download to an address this app does not follow".into()))
}

/// Reads a download's body, refusing more than `max` bytes before or while reading.
pub(crate) fn read_capped(response: Response<ureq::Body>, max: u64) -> Result<Vec<u8>, ApiError> {
    let announced = response.body().content_length();
    if announced.is_some_and(|length| length > max) {
        return Err(ApiError::TooLarge(max));
    }
    // Reserve what the server announced (already known to be within the cap), else start small.
    let capacity = usize::try_from(announced.unwrap_or(64 * 1024)).unwrap_or(0);
    let mut bytes = Vec::with_capacity(capacity);
    let mut reader = response.into_body().into_with_config().limit(max).reader();
    reader.read_to_end(&mut bytes).map_err(|error| transport_error(ureq::Error::from(error)))?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn budget(limit: u32, remaining: u32, reset_at: i64) -> RateBudget {
        RateBudget { limit, remaining, reset_at }
    }

    #[test]
    fn a_failure_while_connecting_may_be_sent_again_and_one_while_waiting_may_not() {
        use std::io::{Error, ErrorKind};
        let before = [
            ureq::Error::Timeout(ureq::Timeout::Connect),
            ureq::Error::Timeout(ureq::Timeout::SendBody),
            ureq::Error::HostNotFound,
            ureq::Error::ConnectionFailed,
            ureq::Error::Io(Error::from(ErrorKind::ConnectionRefused)),
            ureq::Error::Io(Error::from(ErrorKind::PermissionDenied)),
        ];
        for error in before {
            let mapped = write_error(error);
            assert!(matches!(mapped, ApiError::Network(_)) && mapped.is_retryable(), "{mapped:?}");
        }
        let after = [
            ureq::Error::Timeout(ureq::Timeout::RecvResponse),
            ureq::Error::Timeout(ureq::Timeout::PerRead),
            ureq::Error::Timeout(ureq::Timeout::Global),
            ureq::Error::Io(Error::from(ErrorKind::ConnectionReset)),
            ureq::Error::Io(Error::from(ErrorKind::TimedOut)),
            // Nobody can say when these happened: a damaged record, a failure without a name.
            ureq::Error::Io(Error::new(ErrorKind::InvalidData, "cannot decrypt peer's message")),
            ureq::Error::Io(Error::other("something else")),
            ureq::Error::Tls("broken"),
        ];
        for error in after {
            let mapped = write_error(error);
            assert!(matches!(mapped, ApiError::NoAnswer(_)) && !mapped.is_retryable(), "{mapped:?}");
        }
    }

    #[test]
    fn only_a_used_up_budget_with_a_future_reset_waits_and_never_longer_than_the_cap() {
        let now = 1_800_000_000.25;
        let wait = budget_wait(&budget(10, 0, 1_800_000_010), now).unwrap();
        assert!((wait.as_secs_f64() - 10.25).abs() < 1e-6, "{wait:?}");
        assert_eq!(budget_wait(&budget(10, 0, 1_800_000_900), now), Some(Duration::from_secs_f64(MAX_BUDGET_WAIT_SECS)));
        assert_eq!(budget_wait(&budget(10, 1, 1_800_000_010), now), None);
        assert_eq!(budget_wait(&budget(10, 0, 1_799_999_990), now), None);
        // Nothing known yet: never wait.
        assert_eq!(budget_wait(&budget(0, 0, 1_800_000_010), now), None);
    }

    #[test]
    fn a_reset_header_reads_as_unix_seconds_or_as_seconds_from_now() {
        assert_eq!(reset_to_unix(1_800_000_060, 1_800_000_000.0), 1_800_000_060);
        assert_eq!(reset_to_unix(45, 1_800_000_000.7), 1_800_000_045);
    }

    #[test]
    fn redirects_resolve_against_the_current_address() {
        let here = "https://cdn.example.com/a/b.png?sig=1";
        assert_eq!(resolve_location(here, "/c.png").unwrap(), "https://cdn.example.com/c.png");
        assert_eq!(resolve_location(here, "//other.example.com/d").unwrap(), "https://other.example.com/d");
        assert_eq!(resolve_location(here, "http://x.example.com/e").unwrap(), "http://x.example.com/e");
        assert!(resolve_location(here, "relative.png").is_err());
    }
}
