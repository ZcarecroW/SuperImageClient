//! Calls to the real CLI with `--model haiku` (fractions of a cent). Ignored by default; run with
//! `cargo test -p superimage-claude -- --ignored --nocapture`. They need a signed-in Claude Code.

use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use superimage_claude::{Attachment, ClaudeCli, ClaudeRequest, ClaudeResponse, ClaudeRunner, StreamEvent};

fn report(label: &str, response: &ClaudeResponse, took: Duration) {
    println!(
        "{label}: model {}, {} input tokens (incl. cache), {} output tokens, ${:.5}, duration_ms {}, wall {:?}\n  structured: {}",
        response.model,
        response.input_tokens,
        response.output_tokens,
        response.cost_usd,
        response.duration_ms,
        took,
        response.structured.as_ref().map(Value::to_string).unwrap_or_default()
    );
}

#[test]
#[ignore = "calls the real Claude Code CLI (haiku, costs a fraction of a cent)"]
fn live_check_and_a_structured_text_answer() {
    let cli = ClaudeCli::new(None);
    let (path, version) = cli.check().unwrap();
    println!("claude: {} ({version})", path.display());

    let request = ClaudeRequest {
        model: "haiku".into(),
        effort: "low".into(),
        system: "You answer only through the JSON schema.".into(),
        prompt: "What colour is a ripe banana? One word. Keep this word in mind: Grüße.".into(),
        json_schema: Some(
            json!({"type": "object", "properties": {"colour": {"type": "string"}}, "required": ["colour"], "additionalProperties": false}),
        ),
        timeout: Duration::from_secs(120),
        ..ClaudeRequest::default()
    };
    let started = Instant::now();
    let response = cli.run(&request, &AtomicBool::new(false)).unwrap();
    report("text + schema", &response, started.elapsed());
    let colour = response.structured.as_ref().and_then(|value| value["colour"].as_str()).unwrap_or_default().to_lowercase();
    assert!(colour.contains("yellow"), "{response:?}");
    assert!(response.model.contains("haiku"));
    assert!(response.cost_usd > 0.0 && response.input_tokens > 0 && response.output_tokens > 0);
    // The lean flag set keeps a call small (about 1.5k tokens, not ~68k).
    assert!(response.input_tokens < 10_000, "{} input tokens: something leaks into the prompt", response.input_tokens);
}

#[test]
#[ignore = "calls the real Claude Code CLI with a tiny image (haiku, costs a fraction of a cent)"]
fn live_image_answer_streamed() {
    // 32×16: red left half, blue right half.
    let png = png(32, 16, |x, _| if x < 16 { [220, 20, 20] } else { [20, 40, 220] });
    let request = ClaudeRequest {
        model: "haiku".into(),
        effort: "low".into(),
        system: "You describe images. Answer only through the JSON schema.".into(),
        prompt: "Which colours does this image contain, left to right?".into(),
        images: vec![Attachment { media_type: "image/png".into(), base64: base64(&png) }],
        json_schema: Some(
            json!({"type": "object", "properties": {"colours": {"type": "array", "items": {"type": "string"}}}, "required": ["colours"], "additionalProperties": false}),
        ),
        timeout: Duration::from_secs(120),
        ..ClaudeRequest::default()
    };
    let mut events: Vec<StreamEvent> = Vec::new();
    let started = Instant::now();
    let response = ClaudeCli::new(None).run_streaming(&request, &AtomicBool::new(false), &mut |event| events.push(event)).unwrap();
    report("image + schema (stream-json)", &response, started.elapsed());
    println!("  events: {events:?}");
    let colours = response.structured.as_ref().map(|value| value["colours"].to_string().to_lowercase()).unwrap_or_default();
    assert!(colours.contains("red") && colours.contains("blue"), "{response:?}");
    assert!(events.iter().all(|event| !matches!(event, StreamEvent::ToolCall { name, .. } if name == "StructuredOutput")));
}

/// A truecolour PNG with stored (uncompressed) deflate blocks: enough for a test image.
fn png(width: u32, height: u32, pixel: impl Fn(u32, u32) -> [u8; 3]) -> Vec<u8> {
    let mut raw = Vec::new();
    for y in 0..height {
        raw.push(0); // filter: none
        for x in 0..width {
            raw.extend(pixel(x, y));
        }
    }
    let mut zlib = vec![0x78, 0x01];
    let blocks: Vec<&[u8]> = raw.chunks(65_535).collect();
    for (index, block) in blocks.iter().enumerate() {
        zlib.push(u8::from(index + 1 == blocks.len()));
        let len = u16::try_from(block.len()).unwrap();
        zlib.extend(len.to_le_bytes());
        zlib.extend((!len).to_le_bytes());
        zlib.extend_from_slice(block);
    }
    zlib.extend(adler32(&raw).to_be_bytes());
    let mut header = Vec::new();
    header.extend(width.to_be_bytes());
    header.extend(height.to_be_bytes());
    header.extend([8, 2, 0, 0, 0]); // 8-bit RGB
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    for (kind, data) in [(b"IHDR", header), (b"IDAT", zlib), (b"IEND", Vec::new())] {
        out.extend(u32::try_from(data.len()).unwrap().to_be_bytes());
        let mut checked = kind.to_vec();
        checked.extend(&data);
        out.extend(&checked);
        out.extend(crc32(&checked).to_be_bytes());
    }
    out
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

fn adler32(bytes: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for byte in bytes {
        a = (a + u32::from(*byte)) % 65_521;
        b = (b + a) % 65_521;
    }
    (b << 16) | a
}

fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16) | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8) | u32::from(*chunk.get(2).unwrap_or(&0));
        for (index, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            out.push(if index <= chunk.len() { TABLE[(n >> shift) as usize & 63] as char } else { '=' });
        }
    }
    out
}
