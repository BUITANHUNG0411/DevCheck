use super::{AiProvider, Outcome};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, BufReader};

const MAX_LINE: u64 = 128 * 1024;
const MAX_STREAM: usize = 32 * 1024 * 1024;

pub(super) async fn marker(reader: &mut (impl AsyncRead + Unpin)) -> bool {
    let mut ready = [0; 6];
    reader.read_exact(&mut ready).await.is_ok() && &ready == b"READY\n"
}

pub(super) async fn read(reader: impl AsyncRead + Unpin, provider: AiProvider) -> Outcome {
    let mut reader = BufReader::new(reader);
    let mut line = Vec::new();
    let mut bytes = 0;
    let mut terminal = None;
    let mut started = false;
    let mut turn = false;
    let mut denied = false;
    let mut failed = false;
    loop {
        line.clear();
        match (&mut reader)
            .take(MAX_LINE + 1)
            .read_until(b'\n', &mut line)
            .await
        {
            Ok(0) => break,
            Ok(size) if size as u64 <= MAX_LINE && line.ends_with(b"\n") => bytes += size,
            _ => return Outcome::InvalidStream,
        }
        if terminal.is_some() || bytes > MAX_STREAM {
            return Outcome::InvalidStream;
        }
        let Ok(event) = serde_json::from_slice::<Value>(&line) else {
            return Outcome::InvalidStream;
        };
        let Some(kind) = event["type"].as_str() else {
            return Outcome::InvalidStream;
        };
        let (action, result) = match provider {
            AiProvider::Codex => match kind {
                "thread.started" if !started && nonempty(&event["thread_id"]) => {
                    started = true;
                    (&Value::Null, None)
                }
                "turn.started" if started && !turn => {
                    turn = true;
                    (&Value::Null, None)
                }
                "item.started" | "item.updated" | "item.completed"
                    if turn
                        && nonempty(&event["item"]["id"])
                        && nonempty(&event["item"]["type"]) =>
                {
                    (&event["item"], None)
                }
                "turn.completed"
                    if turn
                        && ["input_tokens", "cached_input_tokens", "output_tokens"]
                            .iter()
                            .all(|key| event["usage"][key].as_u64().is_some()) =>
                {
                    (&Value::Null, Some(true))
                }
                "turn.failed" if turn && nonempty(&event["error"]["message"]) => {
                    (&event["error"], Some(false))
                }
                "error" if turn && nonempty(&event["message"]) => {
                    failed = true;
                    (&event, None)
                }
                _ => return Outcome::InvalidStream,
            },
            AiProvider::Antigravity => match kind {
                "init" if !started && nonempty(&event["session_id"]) => {
                    started = true;
                    (&Value::Null, None)
                }
                "system"
                    if !started && event["subtype"] == "init" && nonempty(&event["session_id"]) =>
                {
                    started = true;
                    (&Value::Null, None)
                }
                _ if !started => return Outcome::InvalidStream,
                "system" if nonempty(&event["subtype"]) && event["subtype"] != "init" => {
                    (&Value::Null, None)
                }
                "user" | "assistant" if event["message"].is_object() => (&event["message"], None),
                "message" if event["role"].is_string() && event["content"].is_string() => {
                    (&Value::Null, None)
                }
                "tool_use" if event["tool_name"].is_string() || event["name"].is_string() => {
                    (&Value::Null, None)
                }
                "tool_call" | "tool_result"
                    if event["status"].is_string()
                        || event["is_error"].is_boolean()
                        || event["error"].is_object()
                        || event["tool_name"].is_string() =>
                {
                    (&event, None)
                }
                "error" if event["message"].is_string() || event["error"].is_object() => {
                    failed = true;
                    (&event, None)
                }
                "result" => {
                    let success = match event["status"]
                        .as_str()
                        .or_else(|| event["subtype"].as_str())
                    {
                        Some("success") => event["is_error"].as_bool() != Some(true),
                        Some(
                            "error"
                            | "failed"
                            | "denied"
                            | "error_during_execution"
                            | "error_max_turns"
                            | "error_max_budget_usd",
                        ) => false,
                        _ => return Outcome::InvalidStream,
                    };
                    (&event, Some(success))
                }
                _ => return Outcome::InvalidStream,
            },
        };
        denied |= is_denied(action);
        terminal = result;
    }
    match terminal {
        None => Outcome::InvalidStream,
        Some(_) if denied => Outcome::Denied,
        Some(true) if !failed => Outcome::Succeeded,
        Some(_) => Outcome::Failed,
    }
}

fn nonempty(value: &Value) -> bool {
    value.as_str().is_some_and(|text| !text.is_empty())
}

fn is_denied(action: &Value) -> bool {
    if action["type"] == "agent_message" || action["type"] == "reasoning" {
        return false;
    }
    if action["content"]
        .as_array()
        .is_some_and(|parts| parts.iter().any(|part| part["type"] == "refusal"))
    {
        return true;
    }
    for field in [action, &action["error"], &action["result"]] {
        if ["status", "code", "type", "subtype"]
            .into_iter()
            .any(|key| {
                matches!(
                    field[key].as_str(),
                    Some(
                        "denied"
                            | "permission_denied"
                            | "permission-denied"
                            | "refused"
                            | "refusal"
                            | "rejected"
                            | "approval_required"
                            | "sandbox_denied"
                            | "tool_denied"
                    )
                )
            })
            || field["permission_denials"]
                .as_array()
                .is_some_and(|denials| !denials.is_empty())
        {
            return true;
        }
        if ["message", "reason", "aggregated_output"]
            .into_iter()
            .any(|key| {
                field[key].as_str().is_some_and(|message| {
                    let lower = message.to_ascii_lowercase();
                    [
                        "denied by policy",
                        "permission denied",
                        "approval required",
                        "sandbox denied",
                        "blocked by sandbox",
                        "operation not permitted",
                        "read-only file system",
                    ]
                    .iter()
                    .any(|phrase| lower.contains(phrase))
                })
            })
        {
            return true;
        }
    }
    false
}
