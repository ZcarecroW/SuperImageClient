use serde_json::json;
use superimage_claude::output::{self, StreamItem, StreamParser};
use superimage_claude::{ClaudeError, StreamEvent};

#[test]
fn a_successful_result_gives_text_structure_cost_tokens_and_the_main_model() {
    let result = json!({"type":"result","subtype":"success","is_error":false,"api_error_status":null,
        "result":"{\"title\":\"Red Fox\"}","structured_output":{"title":"Red Fox"},
        "total_cost_usd":0.0123,"duration_ms":1116,
        "usage":{"input_tokens":2,"cache_creation_input_tokens":1334,"cache_read_input_tokens":40,"output_tokens":113},
        "modelUsage":{"claude-haiku-5-5":{"costUSD":0.0003},"claude-sonnet-5":{"costUSD":0.012}}});
    let response = output::parse_result(&result).unwrap();
    assert_eq!(response.structured, Some(json!({"title": "Red Fox"})));
    assert_eq!(response.text, "{\"title\":\"Red Fox\"}");
    // Cache tokens are what the prompt really cost, so they count as input.
    assert_eq!(response.input_tokens, 2 + 1334 + 40);
    assert_eq!(response.output_tokens, 113);
    assert_eq!(response.duration_ms, 1116);
    assert!((response.cost_usd - 0.0123).abs() < 1e-12);
    assert_eq!(response.model, "claude-sonnet-5", "the model with the larger share did the work");
}

#[test]
fn a_result_without_structured_output_keeps_the_text_only() {
    for result in [
        json!({"type":"result","subtype":"success","is_error":false,"result":"Hello there."}),
        json!({"type":"result","subtype":"success","is_error":false,"result":"Hello there.","structured_output":null}),
    ] {
        let response = output::parse_result(&result).unwrap();
        assert_eq!(response.structured, None);
        assert_eq!(response.text, "Hello there.");
    }
}

#[test]
fn errors_are_read_from_is_error_even_when_the_subtype_says_success() {
    let not_logged_in = json!({"type":"result","subtype":"success","is_error":true,"api_error_status":null,
        "terminal_reason":"api_error","result":"Not logged in · Please run /login"});
    assert!(matches!(output::parse_result(&not_logged_in), Err(ClaudeError::NotLoggedIn(message)) if message.contains("Not logged in")));

    let bad_key =
        json!({"type":"result","subtype":"success","is_error":true,"api_error_status":401,"result":"Invalid API key · Fix external API key"});
    assert!(matches!(output::parse_result(&bad_key), Err(ClaudeError::NotLoggedIn(_))));

    let unknown_model = json!({"type":"result","subtype":"success","is_error":true,"api_error_status":404,
        "result":"There's an issue with the selected model (claude-nonsense)."});
    match output::parse_result(&unknown_model) {
        Err(ClaudeError::Failed(message)) => assert!(message.contains("claude-nonsense") && message.contains("404"), "{message}"),
        other => panic!("expected Failed, got {other:?}"),
    }

    let turns = json!({"type":"result","subtype":"error_max_turns","is_error":true,"errors":["Reached maximum number of turns (2)"]});
    assert!(matches!(output::parse_result(&turns), Err(ClaudeError::Failed(message)) if message.contains("maximum number of turns")));

    let silent = json!({"type":"result","subtype":"error_during_execution","is_error":true});
    assert!(matches!(output::parse_result(&silent), Err(ClaudeError::Failed(message)) if message.contains("error_during_execution")));
}

#[test]
fn the_result_is_found_after_warnings_and_events_and_not_invented() {
    let json_mode = "Warning: something odd\n{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\"A\"}\n";
    assert_eq!(output::find_result(json_mode).unwrap()["result"], "A");
    let stream = "{\"type\":\"system\",\"subtype\":\"init\"}\n{\"type\":\"result\",\"result\":\"B\"}\n{\"type\":\"rate_limit_event\"}\n";
    assert_eq!(output::find_result(stream).unwrap()["result"], "B");
    assert_eq!(output::find_result("{\"type\":\"assistant\"}\nnot json\n"), None);
    assert_eq!(output::find_result(""), None);
}

#[test]
fn a_failed_start_reports_stderr_shortened_to_one_line() {
    let stderr = format!("Error: --json-schema is not valid JSON:\n  {}\n", "x".repeat(2000));
    match output::failure_without_result(Some(1), &stderr, true) {
        ClaudeError::Failed(message) => {
            assert!(message.starts_with("Error: --json-schema is not valid JSON:"));
            assert!(!message.contains('\n'));
            assert!(message.chars().count() <= output::ERROR_CHARS);
        }
        other => panic!("expected Failed, got {other:?}"),
    }
    assert!(matches!(output::failure_without_result(Some(1), "  ", true), ClaudeError::Failed(message) if message.contains("code 1")));
    assert!(matches!(output::failure_without_result(Some(0), "", true), ClaudeError::BadOutput(_)));
}

#[test]
fn stream_lines_become_text_tool_call_and_named_tool_result_events() {
    let mut parser = StreamParser::new();
    assert_eq!(parser.line(r#"{"type":"system","subtype":"init","tools":["mcp__superimage__generate"]}"#), StreamItem::Other);
    assert_eq!(parser.line("not json at all"), StreamItem::Other);

    let assistant = json!({"type":"assistant","message":{"role":"assistant","content":[
        {"type":"thinking","thinking":"hmm"},
        {"type":"text","text":"Let me make two images."},
        {"type":"tool_use","id":"toolu_1","name":"mcp__superimage__generate","input":{"prompt":"a fox","count":2}}]}});
    assert_eq!(
        parser.line(&assistant.to_string()),
        StreamItem::Events(vec![
            StreamEvent::Text { text: "Let me make two images.".into() },
            StreamEvent::ToolCall { name: "mcp__superimage__generate".into(), input: json!({"prompt":"a fox","count":2}) },
        ])
    );

    let long = "queued ".repeat(200);
    let results = json!({"type":"user","message":{"role":"user","content":[
        {"type":"tool_result","tool_use_id":"toolu_1","content":[{"type":"text","text":long},{"type":"image","source":{}}]},
        {"type":"tool_result","tool_use_id":"toolu_unknown","content":"Budget exceeded","is_error":true}]}});
    let StreamItem::Events(events) = parser.line(&results.to_string()) else { panic!("expected events") };
    let [StreamEvent::ToolResult { name, summary, is_error: false }, StreamEvent::ToolResult { name: other, summary: refused, is_error: true }] =
        events.as_slice()
    else {
        panic!("expected two tool results, got {events:?}")
    };
    assert_eq!(name, "mcp__superimage__generate");
    assert!(summary.starts_with("queued queued") && summary.ends_with('…') && summary.chars().count() <= output::SUMMARY_CHARS);
    assert_eq!((other.as_str(), refused.as_str()), ("tool", "Budget exceeded"));

    let result = parser.line(r#"{"type":"result","subtype":"success","is_error":false,"result":"Done."}"#);
    assert!(matches!(result, StreamItem::Result(value) if value["result"] == "Done."));
}

#[test]
fn the_structured_output_tool_is_bookkeeping_not_progress() {
    let mut parser = StreamParser::new();
    let call = json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"toolu_9","name":"StructuredOutput","input":{"title":"x"}}]}});
    assert_eq!(parser.line(&call.to_string()), StreamItem::Other);
    let answer = json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"toolu_9","content":"Structured output provided successfully"}]}});
    assert_eq!(parser.line(&answer.to_string()), StreamItem::Other);
}

#[test]
fn shortening_counts_characters_not_bytes() {
    let text = "Grüße aus Köln – 東京 ".repeat(40);
    let short = output::shorten(&text, 50);
    assert!((45..=50).contains(&short.chars().count()), "{short}");
    assert!(short.ends_with('…'));
    assert_eq!(output::shorten("  a\n\n b  ", 50), "a b");
}
