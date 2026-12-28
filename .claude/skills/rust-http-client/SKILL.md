---
name: rust-http-client
description: Use when writing or reviewing blocking HTTP/JSON client code in Rust with ureq 3.x (Agent setup, timeouts, proxy, Bearer auth, JSON in/out, reading 4xx/5xx error bodies and rate-limit headers, error classification, size-limited downloads, TLS feature choice) or with base64 0.23, sha2 0.11 or semver 1. Contains verified Cargo.toml lines and licences, compiled and run snippets, and a list of APIs that changed since ureq 2.x, base64 0.21/0.22 and sha2 0.10.
---

# Blocking HTTP/JSON in Rust: ureq 3.5, base64 0.23, sha2 0.11, semver 1

**In use since 2026-12-28: ureq 3.6.1** (tests and a release build ran with it). Different from the text below:
- The feature `rustls` now brings **aws-lc-rs** instead of ring (hybrid post-quantum key exchange; builds on Windows
  without cmake or NASM). Its licence (see `cargo metadata`) fits the GPL-3.0.
- **For a paid POST only a list of surely-before-sending errors may be tried again** (`write_error` in
  `crates/api/src/http.rs`): a 2xx whose body breaks off (bad gzip, too short), a damaged TLS record and errors without a
  kind count as "no answer, maybe charged". `transport_error` alone called them "network", and the job was paid twice.
- `null` fields are dropped before an answer is read (`drop_nulls`): `#[serde(default)]` does not cover `null`.

Your training data probably describes ureq 2.x and sha2 0.10. Their APIs do **not compile**
against these versions (see "ureq 2.x idioms that no longer compile" below). Every snippet
here was compiled with `cargo clippy -- -D warnings` and run against https://api.github.com,
https://httpbin.org and a local test server.

## Cargo.toml

```toml
[dependencies]
ureq = { version = "3.5.2", default-features = false, features = ["rustls", "gzip", "json"] }
serde = { version = "1", features = ["derive"] }
serde_json = "1"
base64 = "0.23.1"
sha2 = "0.11.3"
semver = "1.0.28"
```

- `ureq`: `default-features = false` and the explicit list make the TLS choice visible. The list is the same as the default set plus `json`. `rustls` = rustls 0.23 + **ring** crypto + bundled Mozilla roots (`webpki-roots`). `gzip` adds decompression (`flate2` with the pure-Rust `miniz_oxide` backend). `json` adds `send_json` and `read_json`, which are **off by default** in 3.x.
- `serde` / `serde_json`: request and response structs, and `serde_json::Value` for error bodies.
- `base64 = "0.23.1"`: the same version ureq 3.5.2 uses internally, so no duplicate. Default features are `std` + `simd-unsafe` (see the base64 section).
- `sha2 = "0.11.3"`: 0.11.2 is **yanked**. MSRV 1.88. It has no `std` feature any more (features: `alloc`, `oid`, `zeroize`), so `features = ["std"]` fails to resolve.
- `semver = "1.0.28"`: tag parsing and comparison.

Optional, only if you want a crate for hex output (both verified, see the sha2 section):
`hex = "0.4.3"` or `base16ct = { version = "1.0.0", features = ["alloc"] }`.

### Licences (GPL-3.0-or-later project)

| Crate | Licence |
|---|---|
| ureq 3.5.2, ureq-proto 0.7.1, http 1.5, httparse, base64 0.23.1, sha2 0.11.3, digest 0.11.3, hybrid-array, semver 1.0.28, serde, serde_json, flate2, rustls-pki-types, log, percent-encoding, utf8-zero | MIT OR Apache-2.0 |
| rustls 0.23.46 | Apache-2.0 OR ISC OR MIT |
| ring 0.17.14 | Apache-2.0 AND ISC |
| rustls-webpki 0.103, untrusted | ISC |
| subtle | BSD-3-Clause |
| bytes, simd-adler32, zmij (serde_json dep) | MIT |
| miniz_oxide | MIT OR Zlib OR Apache-2.0 |
| unicode-ident (build only) | (MIT OR Apache-2.0) AND Unicode-3.0 |
| memchr | Unlicense OR MIT |
| everything else in the default tree (cfg-if, once_cell, zeroize, getrandom, crc32fast, adler2, itoa, typenum, cpufeatures, const-oid, crypto-common, block-buffer, windows-sys; cc/shlex/find-msvc-tools at build time) | MIT OR Apache-2.0 (adler2 also 0BSD) |
| **webpki-roots 1.0.12** (pulled in by feature `rustls`) | **CDLA-Permissive-2.0** |

All of these are on the allow-list except **webpki-roots**. Its licence is a permissive *data*
licence. Its only condition (section 2.1) is to "make available the text of this agreement
with the shared Data", and section 3 puts no restrictions on Results. It is **not** on the allow-list
(MIT/Apache/BSD/ISC/Zlib/Unicode/MPL-2.0), so either a human accepts it (cargo-deny: add
`CDLA-Permissive-2.0` to `allow`) or you use TLS variant C below, which removes the crate.
Check with `cargo tree -i webpki-roots`.

## TLS: features and crypto provider

What the features pull in (from ureq 3.5.2 `Cargo.toml`):
- `default = ["rustls", "gzip"]`
- `rustls = ["rustls-no-provider", "_ring", "rustls-webpki-roots"]`. `_ring` turns on `rustls?/ring`.
- `platform-verifier`: `rustls-platform-verifier` 0.7 (MIT OR Apache-2.0). It adds Security.framework crates on macOS and `rustls-native-certs` + `openssl-probe` on Linux. All are MIT/Apache/ISC, and none link OpenSSL.
- `native-tls`: OpenSSL on Linux. Avoid it: it needs system libs and is never picked automatically anyway.
- `win-system-proxy`: `winreg` 0.56 (MIT), Windows only.

Which crypto provider ureq uses (`tls/rustls.rs`, `build_config`), in order:
1. `TlsConfig::unversioned_rustls_crypto_provider(..)` if set;
2. the process default installed with `rustls::crypto::CryptoProvider::install_default`;
3. ring, if feature `rustls` (`_ring`) is on;
4. otherwise a **panic** at the first HTTPS request: `No CryptoProvider for Rustls. Either enable feature `rustls`, or set process default ...` (seen with `rustls-no-provider` and no provider set).

ureq never selects aws-lc-rs from feature flags. If another crate turns on rustls's default
`aws-lc-rs` feature, ureq still uses ring, but `aws-lc-sys` then gets built, which needs a heavier
C/asm toolchain than ring. Keep `cargo tree -i aws-lc-sys` empty.

**ring build requirements:** ring 0.17.14 from crates.io ships pre-generated assembly
(`pregenerated/*.S`) and, for Windows x86_64, pre-assembled `*-nasm.o` objects. It needs only a
C compiler: MSVC Build Tools on Windows (already required by the Rust MSVC toolchain), Apple clang
on macOS, gcc/clang on Ubuntu. **No cmake, nasm or perl.** Verified here only on Windows MSVC.
macOS x86_64/aarch64 and Ubuntu 22.04 builds were not run.

### Variant A (recommended): ring + bundled Mozilla roots

This is the dependency line above. No code is needed. The same roots on every OS give the same
behaviour everywhere. Drawback: the OS trust store is ignored, so users behind a corporate
TLS-inspecting proxy get `UnknownIssuer`. The roots also only update when you bump the crates.

### Variant B: OS trust store (still compiles webpki-roots)

```toml
ureq = { version = "3.5.2", default-features = false, features = ["rustls", "platform-verifier", "gzip", "json"] }
```
```rust
use std::time::Duration;
use ureq::Agent;
use ureq::tls::{RootCerts, TlsConfig};

let agent: Agent = Agent::config_builder()
    .tls_config(
        TlsConfig::builder()
            .root_certs(RootCerts::PlatformVerifier) // OS trust store (needs feature "platform-verifier")
            .build(),
    )
    .timeout_connect(Some(Duration::from_secs(10)))
    .build()
    .into();
```
Setting `RootCerts::PlatformVerifier` without the feature **panics** with
"Rustls + PlatformVerifier requires feature: platform-verifier".

### Variant C: no webpki-roots (no CDLA crate), ring + OS trust store

```toml
ureq = { version = "3.5.2", default-features = false, features = ["rustls-no-provider", "platform-verifier", "gzip", "json"] }
rustls = { version = "0.23.46", default-features = false, features = ["ring", "std", "tls12", "logging"] }
```
```rust
use std::sync::Arc;
use std::time::Duration;
use ureq::Agent;
use ureq::tls::{RootCerts, TlsConfig};

let agent: Agent = Agent::config_builder()
    .tls_config(
        TlsConfig::builder()
            .root_certs(RootCerts::PlatformVerifier)
            // unstable API: rustls types are not semver-guaranteed through ureq
            .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .build(),
    )
    .timeout_connect(Some(Duration::from_secs(10)))
    .build()
    .into();
```
Verified: `cargo tree -i webpki-roots` finds nothing, and HTTPS to api.github.com returns 200.
ureq marks `rustls-no-provider` and `unversioned_*` as unstable: a ureq minor release may bump
rustls, and your `rustls` line must stay on the same 0.23.x line. **Every** Agent must get this
TlsConfig. `Agent::new_with_defaults()` and the free functions `ureq::get(..)` would panic.

## Building the Agent (one per app, cloned everywhere)

```rust
use std::time::Duration;
use ureq::Agent;

/// Build ONE agent at startup and clone it wherever needed (clones share the pool).
pub fn build_agent() -> Agent {
    let config = Agent::config_builder()
        // 4xx/5xx come back as Ok(Response) so we can read the JSON error body.
        .http_status_as_error(false)
        // DNS of a proxy + TCP connect + TLS handshake.
        .timeout_connect(Some(Duration::from_secs(10)))
        // Waiting for the response head (server think time for /generate etc).
        .timeout_recv_response(Some(Duration::from_secs(120)))
        // Hard cap for the whole call incl. redirects and reading the body.
        .timeout_global(Some(Duration::from_secs(300)))
        .user_agent(concat!("SuperImageStudio/", env!("CARGO_PKG_VERSION")))
        // Proxy: Config::default()/config_builder() already read ALL_PROXY/HTTPS_PROXY/
        // HTTP_PROXY (+ lowercase) and NO_PROXY. Spelled out here for clarity:
        .proxy(ureq::Proxy::try_from_env())
        .build();
    config.new_agent() // or: Agent::new_with_config(config), or: let a: Agent = config.into();
}
```

Facts (from source, and checked with static asserts and threads):
- `Agent`: `Send + Sync + Clone`. A clone is an `Arc` bump and shares the connection pool. `ureq::Error`: `Send + Sync`. `ureq::Body`: `Send + Sync`. `http::Response<Body>`: `Send`. `Config`: `Clone + Send + Sync`, and cloning it does not allocate.
- `ureq::get(url)` and the other free functions build a **new Agent per call**, so there is no connection reuse and the defaults apply (status-as-error on, no timeouts).
- Config defaults: `http_status_as_error = true`, `max_redirects = 10`, `redirect_auth_headers = Never`, user agent `ureq/3.5.2`, `Accept: */*`, `Accept-Encoding: gzip` (with feature gzip), `https_only = false`, `max_response_header_size = 64 KiB`, pool 10 idle connections, 3 per host, idle age 15 s. **All timeouts are `None` (no limit) except `timeout_await_100` = 1 s.**
- Any config value can be overridden per request:
  `agent.get(url).config().timeout_global(Some(Duration::from_secs(2))).build().call()`.

### Timeouts (ureq 3.5)

| Builder method | Budget | Error |
|---|---|---|
| `timeout_global` | whole operation incl. redirects **and reading the body** (keeps running while you read) | `Timeout(Global)` |
| `timeout_per_call` | one HTTP exchange incl. body, reset per redirect | `Timeout(PerCall)` |
| `timeout_resolve` | local DNS of the target (spawns a thread when set) | `Timeout(Resolve)` |
| `timeout_connect` | proxy DNS + TCP connect (all addresses) + proxy negotiation + **TLS handshake** | `Timeout(Connect)` |
| `timeout_send_request` | sending request headers | `Timeout(SendRequest)` |
| `timeout_send_body` | sending the request body | `Timeout(SendBody)` |
| `timeout_recv_response` | from request sent until full response headers (server think time) | `Timeout(RecvResponse)` |
| `timeout_recv_body` | receiving the whole body, after headers | `Timeout(RecvBody)` |
| `timeout_per_read` / `timeout_per_write` | each socket read/write (stall detector), new in 3.5.0 | `Timeout(PerRead/PerWrite)` |

Measured: `/delay/5` with global 2 s gave `Timeout(Global)` after 2.0 s. recv_response 2 s gave
`Timeout(RecvResponse)`. per_call 2 s gave `Timeout(PerCall)`. A dropped SYN (`https://192.0.2.1/`)
with connect 2 s gave `Timeout(Connect)`. A 6 s drip body with recv_body 2 s gave
`Timeout(RecvBody)` from `read_to_vec()`. In ureq 2.x, `timeout_read`/`timeout_write` were
per-operation. In 3.x the plain names are *total* phase budgets, and per-operation limits are
`timeout_per_read`/`timeout_per_write`.

**Servers that hang** (what SuperImage Studio does, tested against a stuck local server):
- `timeout_global` alone is wrong for files: it ends a slow, healthy download and lets a dead one
  hang for minutes. Use `timeout_recv_response` (think time) + `timeout_per_read`/`per_write`
  (stall detector, 30 s) and a generous global as the backstop.
- A write gets more patience than a read, and is never repeated after silence: giving up leaves
  open whether it was accepted (and paid). `SendRequest`/`SendBody`/`PerWrite`/`Connect`/`Resolve`
  mean nothing arrived; `RecvResponse`, `PerRead`, `RecvBody` and `Global` mean nobody knows.
- A blocking call cannot be cancelled: never `join()` a thread that may sit in one when the app
  closes. Save the state first, set a flag, let the process end it.
- One worker for everything turns one stuck call into a stuck app: separate threads per job, and
  separate pools for local decoding and for downloads.
- Keep one "is the server there" state in the client (last call without an answer, longest call
  waiting now); pause the queue while it is down and probe with a growing pause (5 s to 60 s).
- What a page loads by itself each frame must remember its failure, or it asks without end.

### Proxy from the environment

`Config::default()` and `Agent::config_builder()` call `Proxy::try_from_env()`. It checks
`ALL_PROXY`, `all_proxy`, `HTTPS_PROXY`, `https_proxy`, `HTTP_PROXY`, `http_proxy` in that order.
**The first one found is used for every request, whatever the URL scheme.** `HTTP_PROXY` alone
also proxies `https://` URLs (verified). `NO_PROXY` (exact host, `*.example.com`, `.example.com`,
`*`) bypasses it (verified with `NO_PROXY=httpbin.org`). `.proxy(None)` disables proxying.
Supported forms: `http://user:pass@host:port` and `https://...`. `socks4/4a/5://` needs feature
`socks-proxy`. With feature `win-system-proxy` on Windows, if no env var is set, it reads
`HKCU\...\Internet Settings` `ProxyEnable`/`ProxyServer` and uses it as `http://{ProxyServer}`.
It does not read PAC/WPAD or `ProxyOverride`. That part comes from the source and was not run.
A proxy that refuses connections shows up as `Error::Io(ConnectionRefused)`.

## API client: GET with query/headers, POST JSON, error bodies

```rust
use std::fmt;
use std::io;
use std::time::Duration;

use serde::Serialize;
use serde::de::DeserializeOwned;
use ureq::Agent;
use ureq::http::HeaderMap;

#[derive(Debug)]
pub enum ApiError {
    /// Server answered with a non-2xx status. `body` is the raw body (JSON error or text).
    Status { status: u16, body: String, retry_after: Option<Duration> },
    Timeout(ureq::Timeout),
    /// DNS failure, connection refused/reset, network unreachable, proxy failure.
    Network(String),
    /// Certificate / handshake problems.
    Tls(String),
    /// 2xx but the body was not the JSON we expected.
    Decode(String),
    /// Response body larger than the limit we set.
    TooLarge(u64),
    Other(String),
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ApiError::Status { status, body, .. } => write!(f, "HTTP {status}: {body}"),
            ApiError::Timeout(t) => write!(f, "timeout ({t})"),
            ApiError::Network(s) => write!(f, "network: {s}"),
            ApiError::Tls(s) => write!(f, "tls: {s}"),
            ApiError::Decode(s) => write!(f, "decode: {s}"),
            ApiError::TooLarge(n) => write!(f, "response larger than {n} bytes"),
            ApiError::Other(s) => write!(f, "{s}"),
        }
    }
}

impl std::error::Error for ApiError {}

impl From<ureq::Error> for ApiError {
    fn from(e: ureq::Error) -> Self {
        use ureq::Error as E;
        match e {
            E::Timeout(t) => ApiError::Timeout(t),
            E::HostNotFound | E::ConnectionFailed | E::ConnectProxyFailed(_) => {
                ApiError::Network(e.to_string())
            }
            // Certificate errors (unknown issuer, expired, wrong host) arrive as
            // Io(kind = InvalidData) wrapping a rustls::Error, NOT as Error::Rustls.
            E::Io(io) if io.kind() == io::ErrorKind::InvalidData => ApiError::Tls(io.to_string()),
            // DNS errors from the OS resolver and refused/reset connections arrive as Io.
            E::Io(io) => ApiError::Network(io.to_string()),
            E::Rustls(_) | E::Tls(_) | E::TlsRequired => ApiError::Tls(e.to_string()),
            E::BodyExceedsLimit(n) => ApiError::TooLarge(n),
            E::Json(j) => ApiError::Decode(j.to_string()),
            // Only reachable if http_status_as_error is left at its default `true`.
            E::StatusCode(s) => ApiError::Status { status: s, body: String::new(), retry_after: None },
            other => ApiError::Other(other.to_string()), // Error is #[non_exhaustive]
        }
    }
}

impl From<io::Error> for ApiError {
    fn from(e: io::Error) -> Self {
        // BodyReader io errors wrap a ureq::Error (limit, timeout); this unwraps them again.
        ureq::Error::from(e).into()
    }
}

/// Retry-After as delta-seconds (the HTTP-date form is ignored here).
pub fn retry_after(headers: &HeaderMap) -> Option<Duration> {
    headers.get("retry-after")?.to_str().ok()?.trim().parse::<u64>().ok().map(Duration::from_secs)
}

/// Any integer header, e.g. X-RateLimit-Remaining (header names are case-insensitive).
pub fn header_u64(headers: &HeaderMap, name: &str) -> Option<u64> {
    headers.get(name)?.to_str().ok()?.trim().parse().ok()
}

const MAX_JSON: u64 = 8 * 1024 * 1024;
const MAX_ERROR_BODY: u64 = 64 * 1024;

/// Turn a response into T on 2xx, or ApiError::Status with the error body otherwise.
pub fn read_json_or_error<T: DeserializeOwned>(
    mut resp: ureq::http::Response<ureq::Body>,
) -> Result<T, ApiError> {
    let status = resp.status();
    if status.is_success() {
        return Ok(resp.body_mut().with_config().limit(MAX_JSON).read_json::<T>()?);
    }
    let retry_after = retry_after(resp.headers());
    let body = resp
        .body_mut()
        .with_config()
        .limit(MAX_ERROR_BODY)
        .lossy_utf8(true)
        .read_to_string()
        .unwrap_or_default();
    Err(ApiError::Status { status: status.as_u16(), body, retry_after })
}

pub struct Client {
    agent: Agent,
    base: String,
    token: String,
}

impl Client {
    pub fn new(agent: Agent, base: &str, token: &str) -> Self {
        Self { agent, base: base.trim_end_matches('/').to_owned(), token: token.to_owned() }
    }

    pub fn get_json<T: DeserializeOwned>(&self, path: &str, query: &[(&str, &str)]) -> Result<T, ApiError> {
        let resp = self
            .agent
            .get(format!("{}{}", self.base, path))
            .header("Authorization", format!("Bearer {}", self.token))
            .header("Accept", "application/json")
            .query_pairs(query.iter().copied())
            .call()?;
        read_json_or_error(resp)
    }

    pub fn post_json<B: Serialize, T: DeserializeOwned>(&self, path: &str, body: &B) -> Result<T, ApiError> {
        let resp = self
            .agent
            .post(format!("{}{}", self.base, path))
            .header("Authorization", format!("Bearer {}", self.token))
            .header("Accept", "application/json")
            .send_json(body)?;
        read_json_or_error(resp)
    }
}
```

Usage, decoding an error envelope from a 402/429:
```rust
#[derive(serde::Deserialize, Debug)]
struct ErrEnvelope { error: ErrDetail }
#[derive(serde::Deserialize, Debug)]
struct ErrDetail { code: String, message: String }

let client = Client::new(build_agent(), "https://dev.supermachine.art/v1", &token);
match client.get_json::<serde_json::Value>("/me", &[]) {
    Ok(v) => println!("{v}"),
    Err(ApiError::Status { status: 429, body, retry_after }) => {
        let env: Option<ErrEnvelope> = serde_json::from_str(&body).ok();
        let wait = retry_after.unwrap_or(Duration::from_secs(5));
        eprintln!("rate limited {:?}, retry in {wait:?}", env.map(|e| (e.error.code, e.error.message)));
        // ureq 3 never retries by itself: sleep `wait` on the worker thread, then call again
    }
    Err(e) => eprintln!("{e}"),
}
```

Request-building details (verified):
- `.query(k, v)` / `.query_pairs(iter)` percent-encode and **append** to any query already in the URL. `?fixed=1` + `q="a b&c/ä"` became `?fixed=1&q=a%20b%26c%2F%C3%A4`. `query_raw` skips the encoding.
- `.header(k, v)` appends and does not replace. An invalid value (e.g. a token containing `\n`) does **not** fail at `.header()`. It fails at `.call()`/`.send*()` as `Error::Http(InvalidHeaderValue)`.
- Typestate: `get/delete/head/options` return `RequestBuilder<WithoutBody>`, which has only `.call()`. `post/put/patch` return `WithBody`, with `.send(body)`, `.send_json(&t)`, `.send_form(pairs)` and `.send_empty()`. For DELETE with a body, use `.force_send_body().send(..)`.
- `send_json` serializes with **`serde_json::to_vec_pretty`** (verified: the body httpbin received was `"{\n  \"prompt\": ..."`). It sets `Content-Type: application/json; charset=utf-8` and `Content-Length`. For compact JSON or a different content type:
  `agent.post(url).content_type("application/json").send(&serde_json::to_vec(&body)?)?`
- URL errors: `"not a url"` gives `Error::Http(InvalidUri(InvalidUriChar))`. A URL without a scheme gives `Http(InvalidUri(InvalidFormat))`. `https_only(true)` with an `http://` URL gives `Error::RequireHttpsOnly(url)`.
- Use `ureq::http::{StatusCode, HeaderMap, header}`. The `http` 1.x crate is re-exported, so there is no need for your own `http` dependency.

## Responses: status, headers, JSON

`call()`/`send*()` return `ureq::http::Response<ureq::Body>`, the `http` crate type:
```rust
let mut resp = agent
    .get("https://api.github.com/repos/rust-lang/rust/releases/latest")
    .header("Accept", "application/vnd.github+json")
    .header("X-GitHub-Api-Version", "2022-11-28")
    .call()?;
let status: ureq::http::StatusCode = resp.status();          // resp.status().as_u16() == 200
let remaining = header_u64(resp.headers(), "X-RateLimit-Remaining"); // Some(59)
let ctype = resp.headers().get(ureq::http::header::CONTENT_TYPE).and_then(|v| v.to_str().ok());
for (name, value) in resp.headers() { /* name: &HeaderName (lowercase), value: &HeaderValue */ }
let rel: Release = resp.body_mut().read_json()?;              // needs `mut resp` + feature "json"
```
- Header lookups are case-insensitive. `HeaderValue::to_str()` fails on non-ASCII bytes.
- With `gzip` on, the request carries `Accept-Encoding: gzip`, decompression is automatic, and **`Content-Encoding` and `Content-Length` are removed** from the response headers. `resp.body().content_length()` is then `None` (verified on httpbin `/gzip`).
- `ureq::ResponseExt` adds `resp.get_uri()` (the final URL after redirects) and `get_redirect_history()` (needs `save_redirect_history(true)`).

## How non-2xx statuses surface

- **Default (`http_status_as_error = true`):** 4xx/5xx gives `Err(ureq::Error::StatusCode(u16))`. The **body and headers are dropped**, so a JSON error message or Retry-After cannot be read. Verified: `/status/429` gave `Err(StatusCode(429))`.
- **`.http_status_as_error(false)`** on the Agent (shown in `build_agent`), or per request with `.config().http_status_as_error(false).build()`, makes every status come back as `Ok(Response)`. Check `resp.status()` yourself. Verified for 400, 402, 429, 500 and 503: a JSON body like `{"error":{"code":"insufficient_credits",...}}` on 402, and `Retry-After: 7` + `X-RateLimit-Remaining: 0` + JSON body on 429, were all readable. GitHub's 404 body `{"message":"Not Found",...}` was readable too.
- 3xx: followed automatically, up to 10 times (`max_redirects`). With `max_redirects(0)` you get the 3xx response itself, for example `302` with `Location: /get`. A POST that gets a 307/308 returns `Error::RedirectFailed`, because ureq does not resend the body.

### Redirects drop `Authorization` by default

`redirect_auth_headers` defaults to `RedirectAuthHeaders::Never`. Verified: GET with
`Authorization: Bearer ...` to `/redirect-to?url=https://httpbin.org/bearer` ended in **401**. With
`.config().redirect_auth_headers(ureq::config::RedirectAuthHeaders::SameHost).build()` it ended
in 200. `SameHost` keeps the header only for the same host with the same or upgraded scheme. Keep
`Never` for download URLs that redirect to a CDN.

## Error classification (observed on Windows 11, ureq 3.5.2, rustls+ring)

| Situation | `ureq::Error` value observed |
|---|---|
| DNS name does not exist | `Io(Os { code: 11001, kind: Uncategorized, "No such host is known." })`. **Not** `HostNotFound`, which only appears when resolution returns zero usable addresses (e.g. an `ip_family` filter). Linux text/kind not verified. |
| Port closed | `Io(kind: ConnectionRefused, os 10061)` |
| Local firewall blocks the connect | `Io(kind: PermissionDenied, os 10013)` (WSAEACCES), returned immediately |
| SYN dropped / host unreachable within budget | `Timeout(Connect)` |
| Self-signed / expired / wrong-host certificate | `Io(Custom { kind: InvalidData, error: rustls::Error::InvalidCertificate(UnknownIssuer / ExpiredContext{..} / NotValidForNameContext{..}) })`. **Not** `Error::Rustls`. |
| Any timeout budget | `Timeout(ureq::Timeout::{Global, PerCall, Connect, RecvResponse, RecvBody, ...})` |
| Body larger than limit | `BodyExceedsLimit(limit)` (Display: "the response body is larger than request limit: N") |
| Bad JSON in `read_json` | `Json(serde_json::Error)` |
| Request to a clone of a shut-down agent | `Io(kind: NotConnected, "Agent is shut down")` |

For an exact TLS check instead of `kind() == InvalidData`, add a direct
`rustls = { version = "0.23.46", default-features = false }` dependency (it unifies with ureq's)
and downcast:
```rust
let is_tls = matches!(&err, ureq::Error::Io(io)
    if io.get_ref().and_then(|inner| inner.downcast_ref::<rustls::Error>()).is_some());
```
`ureq::Error` is `#[non_exhaustive]`, so every `match` needs a `_` arm. `ureq::Error::from(io_err)`
unwraps an `io::Error` that came out of a `BodyReader` back into the original `ureq::Error`
(verified: `BodyExceedsLimit(1000)`). `err.into_io()` converts the other way. ureq 3 has **no
automatic retries**. ureq 2 retried idempotent requests.

## Response size limits and downloads

- `body.read_to_vec()`, `read_to_string()` and `read_json()` have a **10 MiB default limit** (`10 * 1024 * 1024`). 10 MiB + 1 gives `BodyExceedsLimit(10485760)`. Exactly 10 MiB is OK, as of 3.5.2 "accept bodies exactly at the size limit".
- `body.with_config()` / `into_with_config()` start **unlimited** (`u64::MAX`). Always call `.limit(n)`.
- **`as_reader()` / `into_reader()` are unlimited** (a 10 MiB + 1 body read fully). Use `into_with_config().limit(n).reader()` instead.
- The limit counts bytes **after** gzip decoding (3.5.2), which protects against gzip bombs.
- `content_length()` is `None` for chunked responses (verified on `/stream-bytes`) and for gzip-decoded ones. The limit is still enforced while reading.

```rust
use std::io::{Read, Write};
use ureq::http::StatusCode;

/// Download into memory, refusing anything over `max` bytes.
pub fn download_to_vec(agent: &Agent, url: &str, max: u64) -> Result<Vec<u8>, ApiError> {
    let mut resp = agent.get(url).call()?;
    if !resp.status().is_success() {
        return Err(ApiError::Status {
            status: resp.status().as_u16(),
            body: String::new(),
            retry_after: retry_after(resp.headers()),
        });
    }
    // Early reject when the server announces the size (not present for chunked bodies).
    if let Some(len) = resp.body().content_length()
        && len > max
    {
        return Err(ApiError::TooLarge(max));
    }
    Ok(resp.body_mut().with_config().limit(max).read_to_vec()?)
}

/// Stream to a file with a limit and a progress callback; returns bytes written.
/// Writes to `<dest>.part` and renames on success.
pub fn download_to_file(
    agent: &Agent,
    url: &str,
    dest: &std::path::Path,
    max: u64,
    mut progress: impl FnMut(u64, Option<u64>),
) -> Result<u64, ApiError> {
    let resp = agent.get(url).call()?;
    let status = resp.status();
    if status != StatusCode::OK {
        return Err(ApiError::Status { status: status.as_u16(), body: String::new(), retry_after: None });
    }
    let total = resp.body().content_length();
    let mut reader = resp.into_body().into_with_config().limit(max).reader();
    let part = dest.with_extension("part");
    let mut file = std::fs::File::create(&part)?;
    let mut buf = vec![0u8; 64 * 1024];
    let mut done = 0u64;
    loop {
        let n = match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) => {
                drop(file);
                let _ = std::fs::remove_file(&part);
                return Err(e.into()); // io::Error -> ureq::Error (BodyExceedsLimit, Timeout) -> ApiError
            }
        };
        file.write_all(&buf[..n])?;
        done += n as u64;
        progress(done, total);
    }
    file.sync_all()?;
    drop(file);
    std::fs::rename(&part, dest)?;
    Ok(done)
}
```
Verified: a 1000-byte body with limit 1000 was OK. Content-Length 4096 with limit 1000 gave
`TooLarge` before reading. A chunked 5000 bytes with limit 1000 gave `BodyExceedsLimit(1000)`.
A PNG streamed to a file was byte-exact, and over the limit the `.part` file was removed.
`std::io::copy(&mut reader, &mut file)` also works. Its error is an `io::Error`, so convert it
with `ureq::Error::from`. The connection only goes back to the pool if the body is read to
the end.

## Request body size / uploads

ureq has no client-side request size limit. A 20 MiB `Vec<u8>` POST was sent with
`content-length: 20971520`. `Content-Length` is set for `&[u8]`, `&[u8; N]`, `Vec<u8>`, `&str`,
`String`, `File` (from metadata since 3.1) and `send_json`. Readers
(`SendBody::from_reader`/`from_owned_reader`) use `Transfer-Encoding: chunked`. Bound slow
uploads with `timeout_send_body` or `timeout_per_write`. JSON with a base64 image inside is
~4/3 of the image size, plus the whitespace from `send_json`'s pretty printing (none inside
strings).

## Threads, GUI (egui) and cancelling

```rust
use std::sync::mpsc;

let client = std::sync::Arc::new(Client::new(build_agent(), "https://httpbin.org", "test-token"));
let (tx, rx) = mpsc::channel::<Result<serde_json::Value, ApiError>>();
{
    let client = client.clone();
    std::thread::spawn(move || {
        let result = client.get_json::<serde_json::Value>("/bearer", &[]);
        let _ = tx.send(result); // in egui: then ctx.request_repaint()
    });
}
// each frame:
match rx.try_recv() {
    Ok(Ok(v)) => { /* show v */ }
    Ok(Err(e)) => { /* show e */ }
    Err(mpsc::TryRecvError::Empty) => { /* still running */ }
    Err(mpsc::TryRecvError::Disconnected) => { /* worker died */ }
}
```
- Never call ureq on the UI thread. It blocks.
- Four threads each using `agent.clone()` concurrently all got 200.
- **Cancel:** `agent.shutdown()` (new in 3.5.0) consumes the agent and **permanently** kills it and every clone. An in-flight `/delay/8` call returned `Err(Io(UnexpectedEof, "Peer disconnected"))` at once, and later calls on any clone fail with `NotConnected`. To cancel a single job, give that job its own `Agent::new_with_config(config.clone())` and shut that one down. DNS resolution and a TCP connect already in progress are not interrupted.

## base64 0.23

```rust
use base64::Engine as _; // trait must be in scope for .encode()/.decode()
use base64::engine::general_purpose::STANDARD;

pub fn b64_encode(bytes: &[u8]) -> String {
    STANDARD.encode(bytes)
}

pub fn b64_decode(s: &str) -> Result<Vec<u8>, base64::DecodeError> {
    STANDARD.decode(s.trim())
}

/// `data:image/png;base64,iVBOR...` -> (Some("image/png"), bytes).
/// Also accepts a bare base64 string (returns mime None).
pub fn decode_data_uri(input: &str) -> Result<(Option<String>, Vec<u8>), String> {
    let input = input.trim();
    let (mime, payload) = match input.strip_prefix("data:") {
        Some(rest) => {
            let (meta, payload) = rest.split_once(',').ok_or("data URI without ','")?;
            let mut parts = meta.split(';');
            let mime = parts.next().unwrap_or("").to_owned();
            if !parts.any(|p| p.eq_ignore_ascii_case("base64")) {
                return Err("data URI is not ;base64".into());
            }
            (Some(mime).filter(|m| !m.is_empty()), payload)
        }
        None => (None, input),
    };
    // The engine rejects whitespace/newlines (InvalidByte), so strip them first.
    let cleaned: String = payload.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    let bytes = STANDARD.decode(cleaned).map_err(|e| e.to_string())?;
    Ok((mime, bytes))
}

pub fn to_data_uri(mime: &str, bytes: &[u8]) -> String {
    let mut s = format!("data:{mime};base64,");
    STANDARD.encode_string(bytes, &mut s); // appends, no extra allocation for the prefix
    s
}
```
Verified: `to_data_uri("image/png", PNG_SIGNATURE)` gives `"data:image/png;base64,iVBORw0KGgo="`
and round-trips. A bare base64 string with `\r\n` inside decodes. Passing the whole data URI to
`decode` fails with `Invalid symbol 58, offset 4.` (the `:`).

Changes vs 0.22 / older:
- User-facing `Engine` API is **unchanged since 0.21/0.22**: `use base64::Engine as _;` plus the `STANDARD`, `STANDARD_NO_PAD`, `URL_SAFE` and `URL_SAFE_NO_PAD` consts (also `base64::prelude::BASE64_STANDARD` etc.) with `encode`, `encode_string`, `encode_slice`, `decode`, `decode_vec` and `decode_slice`. Forgetting the trait import gives `no method named encode found for struct GeneralPurpose`.
- `DecodeError::InvalidLastSymbol` changed from tuple `(usize, u8)` (0.22) to struct variant `{ offset, symbol, symbol_value }`. Matches on it must be updated. `InvalidByte(usize, u8)` and `InvalidLength(usize)` are unchanged.
- `Engine` gained a required `fn padding(&self) -> Symbol`. This only matters if you implement `Engine` yourself.
- New consts `STANDARD_PAD_INDIFFERENT`, `STANDARD_NO_PAD_INDIFFERENT`, `URL_SAFE_PAD_INDIFFERENT` and `URL_SAFE_NO_PAD_INDIFFERENT`. `STANDARD` **requires** padding (`"aGVsbG8"` fails), and `STANDARD_PAD_INDIFFERENT` accepts it with or without.
- New default feature `simd-unsafe` adds `base64::engine::Simd` (runtime AVX2/NEON detection, not `const`), `Avx2` and `Neon`. `STANDARD` stays the scalar `GeneralPurpose`. With the feature on, the crate is `deny(unsafe_code)` instead of `forbid`. To avoid it: `base64 = { version = "0.23.1", default-features = false, features = ["std"] }`. ureq itself uses that form, but features unify with yours. Simd usage (verified, same output as STANDARD):
  ```rust
  static SIMD: std::sync::LazyLock<base64::engine::Simd> = std::sync::LazyLock::new(|| {
      base64::engine::Simd::standard(base64::engine::general_purpose::PAD)
  });
  let s = SIMD.encode(&bytes);
  ```
- `base64::encode` / `base64::decode` free functions still exist but are `#[deprecated]` since 0.21, so they fail under `-D warnings`.

## sha2 0.11

```rust
use std::fmt::Write as _;
use std::io::Read;
use sha2::{Digest, Sha256};

/// Lowercase hex without extra crates (sha2 0.11 output does NOT implement LowerHex).
pub fn to_hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(s, "{b:02x}");
    }
    s
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes); // hybrid_array::Array<u8, U32>
    to_hex(&digest)
}

/// Streaming hash of any reader (file, ureq BodyReader...). sha2 0.11 hashers are not io::Write.
pub fn sha256_reader(mut r: impl Read) -> std::io::Result<[u8; 32]> {
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = r.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize().into()) // Array<u8, U32> -> [u8; 32]
}
```
Incremental: `let mut h = Sha256::new(); h.update(b"hello "); h.update("world"); let out = h.finalize();`
(`update` takes `impl AsRef<[u8]>`). `Sha256::new().chain_update(data).finalize()` also works.
Verified against `b94d27b9...efcde9` for `"hello world"`. Hashing a download stream:
`sha256_reader(resp.into_body().into_with_config().limit(max).reader())`.

Changes vs 0.10 (each verified to fail to compile):
- `format!("{:x}", Sha256::digest(..))` **does not compile**: `the trait bound Array<u8, ...>: LowerHex is not satisfied`. digest 0.11 replaced `generic-array` with `hybrid-array`, which has no hex formatting. Options: the `to_hex` above (no dependency), `hex::encode(out)` with `hex = "0.4.3"`, or `base16ct::lower::encode_string(&out)` with `base16ct = { version = "1.0.0", features = ["alloc"] }`. All three gave identical output.
- `std::io::copy(&mut reader, &mut hasher)` **does not compile**: `Sha256: std::io::Write is not satisfied`. The `std` feature and the `io::Write` impl are gone. Use the read loop above. The crate `digest-io` 0.1.0 exists for io wrappers, but it was not tested here.
- The output type is `hybrid_array::Array<u8, U32>`. It implements `Deref<Target=[u8]>`, `AsRef<[u8]>`, `.as_slice()`, `IntoIterator`, `Into<[u8; 32]>` and `PartialEq` with arrays. `.len() == 32`.
- `sha2::Sha256` is now a newtype, not a type alias. `compress256` moved to `sha2::block_api`. The `asm`, `soft`, `force-soft-compact` and `std` features were removed. Backends are now chosen with `--cfg sha2_backend="soft"` etc.

## semver 1

```rust
/// Parse release tags like "v1.2.3", "V1.2.3", "1.2.3", " v1.2.3-beta.1 ".
pub fn parse_tag(tag: &str) -> Result<semver::Version, semver::Error> {
    let t = tag.trim();
    let t = t.strip_prefix(['v', 'V']).unwrap_or(t);
    semver::Version::parse(t)
}

/// True if `remote_tag` is a newer release than the running build.
pub fn is_update_available(remote_tag: &str) -> bool {
    let current = semver::Version::parse(env!("CARGO_PKG_VERSION")).expect("valid crate version");
    match parse_tag(remote_tag) {
        // cmp_precedence ignores +build metadata, as SemVer specifies.
        Ok(remote) => remote.cmp_precedence(&current).is_gt(),
        Err(_) => false,
    }
}
```
Verified behaviour:
- `Version::parse("v1.2.3")` fails: `unexpected character 'v' while parsing major version number`. Leading whitespace fails too, and `"1.2"` fails with `unexpected end of input while parsing minor version number`. Strip and trim yourself. Use `strip_prefix`, not `trim_start_matches('v')`.
- `2.0.0-rc.1 < 2.0.0` and `1.10.0 > 1.9.9` (numeric, not lexical).
- `Ord`/`<` **includes build metadata** (`1.2.3+build.5 > 1.2.3`). `cmp_precedence` ignores it (`is_eq`). Use `cmp_precedence` for "is newer".
- `VersionReq::parse(">=1.2, <2")` does not match pre-releases such as `1.3.0-beta.1`.
- GitHub's `rust-lang/rust` latest release tag is `1.100.1` (no `v`). Other projects use `v1.2.3`, which `parse_tag` handles.
- Fields: `v.major`, `v.minor`, `v.patch` (`u64`), `v.pre`, `v.build`. Optional feature `serde`.

## ureq 2.x idioms that no longer compile (verified compiler errors on 3.5.2)

| ureq 2.x | ureq 3.5 |
|---|---|
| `ureq::AgentBuilder::new().timeout(..).build()` | `Agent::config_builder().timeout_global(Some(..)).build().new_agent()` (or `.into()`) |
| `.set("Header", "v")` | `.header("Header", "v")` |
| `.timeout(d)` on a request | `.config().timeout_global(Some(d)).build()` |
| `resp.into_json::<T>()` | `resp.body_mut().read_json::<T>()` (feature `json`) |
| `resp.into_string()` | `resp.body_mut().read_to_string()` (10 MiB limit, lossy UTF-8) |
| `resp.into_reader()` | `resp.into_body().into_reader()`, or better `.into_body().into_with_config().limit(n).reader()` |
| `resp.header("x")` returns `Option<&str>` | `resp.headers().get("x").and_then(\|v\| v.to_str().ok())` |
| `resp.status()` returns `u16` | `resp.status()` returns `http::StatusCode`. Use `.as_u16()` / `.is_success()` |
| `Err(ureq::Error::Status(code, response))` | `Err(Error::StatusCode(code))` without the response. Or set `http_status_as_error(false)` and inspect `Ok(resp)` |
| `Error::Transport(t)` with `t.kind()` | flat enum: `Io`, `Timeout(Timeout)`, `HostNotFound`, `Http`, `BadUri`, `Protocol`, `Rustls`, `BodyExceedsLimit`, `Json`, ... (`#[non_exhaustive]`) |
| `.send_string("..")` / `.send_bytes(&b)` | `.send("..")` / `.send(&b)` (anything `AsSendBody`) |
| `.send_json(ureq::json!({..}))` | `ureq::json!` removed. Use `serde_json::json!` |
| `get(..).send_json(..)` | GET has no body methods (`RequestBuilder<WithoutBody>`). Use `.force_send_body()` if you really need one |
| feature `proxy-from-env` + `try_proxy_from_env(true)` | env proxy is always read by the default config |
| feature `native-certs` | `TlsConfig::builder().root_certs(RootCerts::PlatformVerifier)` + feature `platform-verifier` |
| automatic retry of GET/HEAD on connection errors | none. Retry yourself |
| `timeout_read` / `timeout_write` (per operation) | `timeout_per_read` / `timeout_per_write`. `timeout_recv_body` / `timeout_send_body` are totals |
| re-exported `rustls` config types | `ureq::tls::TlsConfig` / `RootCerts` / `TlsProvider` |

## Pitfalls checklist

1. `json` is not a default feature. Without it, `send_json`/`read_json` don't exist.
2. Default `http_status_as_error = true` discards 4xx/5xx bodies and headers. Turn it off for any API with JSON errors or Retry-After.
3. No timeouts by default. A stalled server blocks the thread forever. Set at least `timeout_connect` and `timeout_global` (or `timeout_recv_response` + `timeout_per_read`).
4. `timeout_global` and `timeout_per_call` keep running while you read the body. Size them for the largest download, or override per request.
5. `read_to_*`/`read_json` cap at 10 MiB. `with_config()`, `as_reader()` and `into_reader()` are unlimited until you call `.limit()`.
6. `content_length()` is `None` for chunked and gzip responses. Don't rely on it for progress totals or size checks.
7. Certificate failures are `Error::Io(kind InvalidData)`, not `Error::Rustls`. DNS failures are `Error::Io`, usually not `HostNotFound`.
8. `Authorization` is dropped on redirects (`RedirectAuthHeaders::Never`). That is good for CDN downloads, but a 401 after a redirect is the symptom.
9. Invalid header values surface at `.call()` as `Error::Http(InvalidHeaderValue)`, not at `.header()`.
10. `ureq::get()` and the other free functions create a fresh agent each time: no pooling, default config. Use one shared `Agent`.
11. `agent.shutdown()` kills all clones forever. Use a separate agent per cancellable job.
12. `send_json` pretty-prints. Send `serde_json::to_vec` yourself if size matters.
13. One env proxy is used for all schemes. `HTTP_PROXY` also proxies HTTPS.
14. On Windows, a firewall that blocks the program shows up as `Io(PermissionDenied, os error 10013)` or a connect timeout. Retry once after a few seconds before reporting.
15. base64: import `Engine`. Strip whitespace and the `data:...;base64,` prefix before decoding. `STANDARD` requires `=` padding.
16. sha2 0.11: no `{:x}`, no `io::Write`. Use a hex helper and a read loop.
17. semver: strip `v`, trim, and use `cmp_precedence` for "newer than".
18. `resp.headers().get(..)?.to_str()` borrows `resp`. Copy the value (`.map(str::to_owned)`, or parse it to a number) before `resp.body_mut()` or `resp.into_body()`, or you get E0505/E0502.

Verified on: rustc 1.100.1 (20ddd0171 2026-11-25), cargo 1.100.1, edition 2024, host x86_64-pc-windows-msvc, Windows 11 Pro 10.0.26300, 2026-12-01. ureq 3.5.2 (ureq-proto 0.7.1, rustls 0.23.46, ring 0.17.14, webpki-roots 1.0.12, rustls-platform-verifier 0.7.1), base64 0.23.1, sha2 0.11.3 (digest 0.11.3, hybrid-array 0.4.15), semver 1.0.28, serde 1.0.229, serde_json 1.0.154. Live targets: api.github.com, httpbin.org, badssl.com, plus a local HTTP/1.1 test server. Every ```rust block in this file was extracted verbatim into one harness (the API and download blocks share one module; the statement fragments were wrapped in functions). It passed `cargo clippy -- -D warnings` (with `unused_variables` and `dead_code` allowed for the fragments) and the live parts ran. The TLS variant B and C blocks also ran in crates with exactly the Cargo lines shown. Not run here: macOS/Linux builds, Linux DNS error shape, `win-system-proxy`.
