use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};
use superimage_claude::invocation::{self, Format, Invocation};
use superimage_claude::{Attachment, ClaudeError, ClaudeRequest};

fn scratch() -> &'static Path {
    Path::new("/scratch/run-1")
}

fn text_request() -> ClaudeRequest {
    ClaudeRequest {
        model: "sonnet".into(),
        effort: "low".into(),
        system: "You write prompts.".into(),
        prompt: "A fox in the snow.\nKeep: Grüße".into(),
        json_schema: Some(json!({"type": "object", "properties": {"prompt": {"type": "string"}}, "required": ["prompt"]})),
        timeout: Duration::from_secs(30),
        ..ClaudeRequest::default()
    }
}

/// The value after `flag`, if the flag is there.
fn value_of<'a>(invocation: &'a Invocation, flag: &str) -> Option<&'a str> {
    let at = invocation.args.iter().position(|arg| arg == flag)?;
    invocation.args.get(at + 1).map(String::as_str)
}

fn has(invocation: &Invocation, flag: &str) -> bool {
    invocation.args.iter().any(|arg| arg == flag)
}

/// The isolation flags every call carries (see the claude-cli-headless skill).
fn assert_isolated(invocation: &Invocation) {
    assert_eq!(invocation.args.first().map(String::as_str), Some("-p"));
    for flag in ["--no-session-persistence", "--strict-mcp-config", "--disable-slash-commands"] {
        assert!(has(invocation, flag), "{flag} missing from {:?}", invocation.args);
    }
    assert_eq!(value_of(invocation, "--setting-sources"), Some(""));
    assert_eq!(value_of(invocation, "--tools"), Some(""), "built-in tools stay off");
    assert!(!has(invocation, "--bare"), "--bare ignores a subscription login");
}

#[test]
fn a_text_request_sends_the_prompt_on_stdin_and_reads_one_json_object() {
    let request = text_request();
    let invocation = invocation::build(&request, false, false, scratch()).unwrap();
    assert_isolated(&invocation);
    assert_eq!(invocation.format, Format::Json);
    assert_eq!(value_of(&invocation, "--output-format"), Some("json"));
    assert!(!has(&invocation, "--input-format") && !has(&invocation, "--verbose"));
    assert_eq!(invocation.stdin, request.prompt.as_bytes());
    assert_eq!(value_of(&invocation, "--model"), Some("sonnet"));
    assert_eq!(value_of(&invocation, "--effort"), Some("low"));
    assert_eq!(value_of(&invocation, "--system-prompt"), Some("You write prompts."));
    let schema = value_of(&invocation, "--json-schema").unwrap();
    assert!(!schema.contains('\n'), "the schema stays on one line");
    assert_eq!(serde_json::from_str::<Value>(schema).unwrap(), request.json_schema.unwrap());
    assert!(!has(&invocation, "--permission-mode") && !has(&invocation, "--mcp-config") && !has(&invocation, "--allowedTools"));
    assert!(invocation.files.is_empty());
    // The prompt never appears on the command line.
    assert!(!invocation.args.iter().any(|arg| arg.contains("fox")));
}

#[test]
fn an_image_request_sends_one_stream_json_message_with_images_before_the_text() {
    let mut request = text_request();
    request.effort.clear();
    request.images = vec![
        Attachment { media_type: "image/jpeg".into(), base64: "AAAA".into() },
        Attachment { media_type: "image/png".into(), base64: "iVBORw0K".into() },
    ];
    let invocation = invocation::build(&request, false, false, scratch()).unwrap();
    assert_isolated(&invocation);
    assert_eq!(invocation.format, Format::StreamJson);
    assert_eq!(value_of(&invocation, "--input-format"), Some("stream-json"));
    assert_eq!(value_of(&invocation, "--output-format"), Some("stream-json"));
    assert!(has(&invocation, "--verbose"), "stream-json output needs --verbose");
    assert!(!has(&invocation, "--effort"));

    let text = String::from_utf8(invocation.stdin.clone()).unwrap();
    assert!(text.ends_with('\n') && text.trim_end().lines().count() == 1, "exactly one line: {text}");
    let message: Value = serde_json::from_str(text.trim_end()).unwrap();
    assert_eq!(message["type"], "user");
    let content = message["message"]["content"].as_array().unwrap();
    assert_eq!(content.len(), 3);
    assert_eq!(content[0]["source"], json!({"type": "base64", "media_type": "image/jpeg", "data": "AAAA"}));
    assert_eq!(content[1]["source"]["media_type"], "image/png");
    assert_eq!(content[2], json!({"type": "text", "text": request.prompt}));
}

#[test]
fn an_agent_request_gets_its_mcp_config_file_and_only_the_allowed_tools() {
    let mut request = text_request();
    request.json_schema = None;
    request.mcp_config = Some(json!({"mcpServers": {"superimage": {"command": "C:/Apps/superimage-cli.exe", "args": ["mcp", "--bridge"]}}}));
    request.allowed_tools = vec!["mcp__superimage".into(), " mcp__other__echo ".into(), String::new()];
    let invocation = invocation::build(&request, true, false, scratch()).unwrap();
    assert_isolated(&invocation);
    assert_eq!(invocation.format, Format::StreamJson, "agent progress is streamed");

    let config_path = value_of(&invocation, "--mcp-config").unwrap();
    assert!(config_path.ends_with(invocation::MCP_CONFIG_FILE));
    let (file, bytes) = invocation.files.iter().find(|(path, _)| path.to_string_lossy() == config_path).unwrap();
    assert!(file.starts_with(scratch()));
    assert_eq!(serde_json::from_slice::<Value>(bytes).unwrap(), request.mcp_config.unwrap());

    assert_eq!(value_of(&invocation, "--allowedTools"), Some("mcp__superimage,mcp__other__echo"));
    assert_eq!(value_of(&invocation, "--permission-mode"), Some("dontAsk"));
}

#[test]
fn a_multi_line_system_prompt_goes_through_a_file_only_where_it_must() {
    let mut request = text_request();
    request.system = "You write prompts.\nModel:\n{\n  \"id\": \"flux\"\n}".into();

    // claude.exe takes line breaks in arguments.
    let exe = invocation::build(&request, false, false, scratch()).unwrap();
    assert_eq!(value_of(&exe, "--system-prompt"), Some(request.system.as_str()));
    assert!(exe.files.is_empty());

    // A .cmd shim (cmd.exe) does not.
    assert!(invocation::is_batch(Path::new(r"C:\Users\me\AppData\Roaming\npm\claude.CMD")));
    let shim = invocation::build(&request, false, true, scratch()).unwrap();
    assert!(!has(&shim, "--system-prompt"));
    let path = value_of(&shim, "--system-prompt-file").unwrap();
    let (_, bytes) = shim.files.iter().find(|(file, _)| file.to_string_lossy() == path).unwrap();
    assert_eq!(bytes, request.system.as_bytes());
    assert!(shim.args.iter().all(|arg| !arg.contains('\n')));

    // A very long one goes through a file for any executable.
    request.system = "Describe the model. ".repeat(2000);
    let long = invocation::build(&request, false, false, scratch()).unwrap();
    assert!(has(&long, "--system-prompt-file") && !has(&long, "--system-prompt"));
}

#[test]
fn the_log_line_leaves_out_the_system_prompt() {
    let mut request = text_request();
    request.system = "Secret house style: neon pink".into();
    let invocation = invocation::build(&request, false, false, scratch()).unwrap();
    let line = invocation.loggable_args();
    assert!(!line.contains("neon pink") && line.contains("--system-prompt <29 chars>"), "{line}");
}

#[test]
fn requests_that_cannot_be_sent_safely_are_refused() {
    let refused = |request: ClaudeRequest| matches!(invocation::build(&request, false, false, scratch()), Err(ClaudeError::Failed(_)));
    assert!(refused(ClaudeRequest { model: "--dangerously-skip-permissions".into(), ..text_request() }));
    assert!(refused(ClaudeRequest { effort: "low high".into(), ..text_request() }));
    assert!(refused(ClaudeRequest { prompt: "  ".into(), ..text_request() }));
    assert!(refused(ClaudeRequest { images: vec![Attachment { media_type: "image/tiff".into(), base64: "AAAA".into() }], ..text_request() }));
    assert!(refused(ClaudeRequest { allowed_tools: vec!["--tools".into()], mcp_config: Some(json!({"mcpServers": {}})), ..text_request() }));
    assert!(refused(ClaudeRequest { mcp_config: Some(json!({"servers": {}})), ..text_request() }));
    // A full model id is fine.
    assert!(invocation::build(&ClaudeRequest { model: "claude-haiku-5-5".into(), ..text_request() }, false, false, scratch()).is_ok());
}
