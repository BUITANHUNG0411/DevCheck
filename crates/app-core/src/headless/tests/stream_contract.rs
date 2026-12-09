use super::*;

const TURN: &str = concat!(
    "{\"type\":\"thread.started\",\"thread_id\":\"fixture\"}\n",
    "{\"type\":\"turn.started\"}\n",
);
const DONE: &str = "{\"type\":\"turn.completed\",\"usage\":{\"input_tokens\":1,\"cached_input_tokens\":0,\"output_tokens\":1}}\n";

async fn codex(lines: &str) -> Outcome {
    stream::read(lines.as_bytes(), AiProvider::Codex).await
}

#[tokio::test]
async fn codex_refusal_on_agent_message_is_denied_even_when_turn_completes() {
    let refusal = "{\"type\":\"item.completed\",\"item\":{\"id\":\"msg\",\"type\":\"agent_message\",\"text\":\"\",\"content\":[{\"type\":\"refusal\",\"refusal\":\"synthetic refusal\"}]}}\n";
    assert_eq!(
        codex(&format!("{TURN}{refusal}{DONE}")).await,
        Outcome::Denied
    );
    // Policy-like prose in an agent message is not a refusal.
    let prose = "{\"type\":\"item.completed\",\"item\":{\"id\":\"msg\",\"type\":\"agent_message\",\"text\":\"permission denied in my notes\"}}\n";
    assert_eq!(
        codex(&format!("{TURN}{prose}{DONE}")).await,
        Outcome::Succeeded
    );
}

#[tokio::test]
async fn codex_items_missing_required_fields_are_invalid_stream() {
    for item in [
        "{\"id\":\"cmd\",\"type\":\"command_execution\",\"status\":\"completed\"}",
        "{\"id\":\"cmd\",\"type\":\"command_execution\",\"command\":\"true\"}",
        "{\"id\":\"cmd\",\"type\":\"command_execution\",\"command\":\"\",\"status\":\"completed\"}",
        "{\"id\":\"msg\",\"type\":\"agent_message\"}",
        "{\"id\":\"msg\",\"type\":\"agent_message\",\"text\":3}",
    ] {
        let line = format!("{{\"type\":\"item.completed\",\"item\":{item}}}\n");
        assert_eq!(
            codex(&format!("{TURN}{line}{DONE}")).await,
            Outcome::InvalidStream,
            "{item}"
        );
    }
    let valid = "{\"type\":\"item.started\",\"item\":{\"id\":\"cmd\",\"type\":\"command_execution\",\"command\":\"true\",\"status\":\"in_progress\"}}\n{\"type\":\"item.completed\",\"item\":{\"id\":\"cmd\",\"type\":\"command_execution\",\"command\":\"true\",\"status\":\"completed\"}}\n";
    assert_eq!(
        codex(&format!("{TURN}{valid}{DONE}")).await,
        Outcome::Succeeded
    );
}

#[tokio::test]
async fn codex_item_lifecycle_violations_are_invalid_stream() {
    let done = "{\"type\":\"item.completed\",\"item\":{\"id\":\"msg\",\"type\":\"agent_message\",\"text\":\"a\"}}\n";
    let after_completed = "{\"type\":\"item.updated\",\"item\":{\"id\":\"msg\",\"type\":\"agent_message\",\"text\":\"b\"}}\n";
    let restarted = "{\"type\":\"item.started\",\"item\":{\"id\":\"msg\",\"type\":\"agent_message\",\"text\":\"\"}}\n";
    let retyped = "{\"type\":\"item.updated\",\"item\":{\"id\":\"msg\",\"type\":\"reasoning\",\"text\":\"b\"}}\n";
    for case in [
        format!("{TURN}{done}{after_completed}{DONE}"),
        format!("{TURN}{done}{restarted}{DONE}"),
        format!("{TURN}{restarted}{restarted}{DONE}"),
        format!("{TURN}{restarted}{retyped}{DONE}"),
        format!("{TURN}{done}{done}{DONE}"),
    ] {
        assert_eq!(codex(&case).await, Outcome::InvalidStream, "{case}");
    }
}

#[tokio::test]
async fn codex_declined_command_is_denied() {
    let item = "{\"type\":\"item.completed\",\"item\":{\"id\":\"cmd\",\"type\":\"command_execution\",\"command\":\"git push\",\"status\":\"declined\"}}\n";
    assert_eq!(codex(&format!("{TURN}{item}{DONE}")).await, Outcome::Denied);
}

#[tokio::test]
async fn codex_denied_item_then_error_without_terminal_is_denied() {
    let item = "{\"type\":\"item.completed\",\"item\":{\"id\":\"cmd\",\"type\":\"command_execution\",\"command\":\"rm -rf x\",\"status\":\"failed\",\"aggregated_output\":\"permission denied\"}}\n";
    let error = "{\"type\":\"error\",\"message\":\"stream ended\"}\n";
    assert_eq!(
        codex(&format!("{TURN}{item}{error}")).await,
        Outcome::Denied
    );
}

#[tokio::test]
async fn codex_provider_errors_are_failed_not_invalid_stream() {
    // turn.failed before turn.started, with a string error (synthetic quota text).
    let before_turn = "{\"type\":\"thread.started\",\"thread_id\":\"fixture\"}\n{\"type\":\"turn.failed\",\"error\":\"usage limit reached\"}\n";
    assert_eq!(codex(before_turn).await, Outcome::Failed);
    // error event before turn.started, then turn.failed with an object error.
    let early = "{\"type\":\"thread.started\",\"thread_id\":\"fixture\"}\n{\"type\":\"error\",\"message\":\"unauthorized\"}\n{\"type\":\"turn.failed\",\"error\":{\"message\":\"unauthorized\"}}\n";
    assert_eq!(codex(early).await, Outcome::Failed);
    // error event ending the stream without a terminal event.
    let unterminated =
        format!("{TURN}{{\"type\":\"error\",\"error\":{{\"message\":\"quota\"}}}}\n");
    assert_eq!(codex(&unterminated).await, Outcome::Failed);
    // Protocol errors without a provider message remain invalid.
    let unnamed = "{\"type\":\"thread.started\",\"thread_id\":\"fixture\"}\n{\"type\":\"turn.failed\",\"error\":{}}\n";
    assert_eq!(codex(unnamed).await, Outcome::InvalidStream);
    // Events after a terminal provider failure stay invalid.
    let after = format!("{before_turn}{DONE}");
    assert_eq!(codex(&after).await, Outcome::InvalidStream);
}

#[tokio::test]
async fn codex_reconnect_error_before_completed_turn_succeeds() {
    let error = "{\"type\":\"error\",\"message\":\"Reconnecting... 1/5\"}\n";
    assert_eq!(
        codex(&format!("{TURN}{error}{DONE}")).await,
        Outcome::Succeeded
    );
    // A turn.failed after the reconnect error still fails.
    let turn_failed = "{\"type\":\"turn.failed\",\"error\":{\"message\":\"gave up\"}}\n";
    assert_eq!(
        codex(&format!("{TURN}{error}{turn_failed}")).await,
        Outcome::Failed
    );
}

#[tokio::test]
async fn codex_item_count_is_bounded() {
    let item = |id: &str| {
        format!(
            "{{\"type\":\"item.started\",\"item\":{{\"id\":\"{id}\",\"type\":\"agent_message\",\"text\":\"\"}}}}\n"
        )
    };
    let many = |count: usize| {
        let mut lines = String::new();
        for id in 0..count {
            lines.push_str(&item(&format!("i{id}")));
        }
        lines
    };
    assert_eq!(
        codex(&format!("{TURN}{}{DONE}", many(4097))).await,
        Outcome::InvalidStream
    );
    assert_eq!(
        codex(&format!("{TURN}{}{DONE}", many(4096))).await,
        Outcome::Succeeded
    );
}
