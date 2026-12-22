//! What the end of a record says about the room that is left: how full the
//! context is, and whether the last turn ended at a usage limit. Only figures
//! the agent wrote down count. Nothing is estimated.
use super::{
    Kind,
    reader::{Id, Record, STEP},
    text,
};
use serde_json::Value;
use std::{io, path::Path};

/// Looked through when the last part has no figure, as after a few pictures.
const FAR: u64 = 16 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Context {
    pub tokens: u64,
    /// How many fit, when the record says so.
    pub size: Option<u64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct End {
    pub context: Option<Context>,
    /// When the usage limit resets at which the last turn ended, in seconds
    /// since the Unix epoch.
    pub resets: Option<u64>,
}

/// Another one means that the file has new lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp(Id, u64);

/// Whether the records of this agent tell what is read here.
pub fn tells(kind: Kind) -> bool {
    matches!(kind, Kind::Claude | Kind::Codex)
}

/// None when the file is still as it was at `seen`.
pub fn read(path: &Path, kind: Kind, seen: Option<Stamp>) -> io::Result<Option<(Stamp, End)>> {
    let mut record = Record::open(path)?;
    let stamp = Stamp(record.id, record.len);
    if seen == Some(stamp) {
        return Ok(None);
    }
    let mut end = decode(&record.tail(STEP)?, kind);
    if end.context.is_none() && record.len > STEP {
        end = decode(&record.tail(FAR)?, kind);
    }
    Ok(Some((stamp, end)))
}

/// The first line may be cut, and the last one may not be written yet.
fn decode(bytes: &[u8], kind: Kind) -> End {
    let lines = bytes.rsplit(|b| *b == b'\n');
    let records = lines.filter_map(|l| serde_json::from_slice(l).ok());
    match kind {
        Kind::Claude => claude(records),
        Kind::Codex => codex(records),
        Kind::Gemini | Kind::OpenCode => End::default(),
    }
}

/// Whether the record starts a turn, by the user or by the program itself. Commands
/// that the program answers alone do not.
fn starts(record: &Value) -> bool {
    let content = &record["message"]["content"];
    let words = content
        .as_str()
        .unwrap_or_else(|| text(&content[0]["text"]));
    let own = ["<command-", "<local-command-"];
    !own.iter().any(|tag| words.starts_with(tag))
}

fn claude(newest_first: impl Iterator<Item = Value>) -> End {
    let mut end = End::default();
    let mut last = true;
    for record in newest_first {
        // The work of an agent below it has a context of its own.
        if record["isSidechain"] == true {
            continue;
        }
        let message = &record["message"];
        match text(&record["type"]) {
            "user" if starts(&record) => last = false,
            "assistant" if text(&message["model"]) == "<synthetic>" => {
                let quota = &record["quotaLimits"];
                let limited = record["isApiErrorMessage"] == true
                    && text(&record["error"]) == "rate_limit"
                    && text(&quota["status"]) == "rejected";
                if last && limited {
                    end.resets = quota["resetsAt"].as_u64();
                }
                last = false;
            }
            "assistant" if message["usage"].is_object() => {
                let count = |key: &str| message["usage"][key].as_u64().unwrap_or(0);
                let tokens = count("input_tokens")
                    + count("cache_creation_input_tokens")
                    + count("cache_read_input_tokens");
                end.context = Some(Context { tokens, size: None });
                break;
            }
            // The figures before a summary are no longer true.
            "system" if text(&record["subtype"]) == "compact_boundary" => break,
            _ => {}
        }
    }
    end
}

fn codex(newest_first: impl Iterator<Item = Value>) -> End {
    let mut end = End::default();
    let mut last = true;
    // The turn ended at a limit, and which one stands in an earlier line.
    let mut limited = false;
    for record in newest_first {
        let payload = &record["payload"];
        if text(&record["type"]) == "compacted" {
            break;
        }
        if text(&record["type"]) != "event_msg" {
            continue;
        }
        match text(&payload["type"]) {
            "task_complete" if last => {
                last = false;
                limited = text(&payload["error"]["codex_error_info"]) == "usage_limit_exceeded";
            }
            "task_started" | "user_message" => {
                last = false;
                limited = false;
            }
            "token_count" => {
                if std::mem::take(&mut limited) {
                    let windows = ["primary", "secondary"].map(|w| &payload["rate_limits"][w]);
                    let full = windows
                        .iter()
                        .filter(|w| w["used_percent"].as_f64().is_some_and(|used| used >= 100.0));
                    end.resets = full.filter_map(|w| w["resets_at"].as_u64()).max();
                }
                let info = &payload["info"];
                if let Some(tokens) = info["last_token_usage"]["total_tokens"].as_u64() {
                    let size = info["model_context_window"].as_u64();
                    end.context = Some(Context { tokens, size });
                    break;
                }
            }
            _ => {}
        }
    }
    end
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn end(kind: Kind, records: &[Value]) -> End {
        let lines: String = records.iter().map(|r| format!("{r}\n")).collect();
        decode(format!("cut off\"}}\n{lines}{{\"half").as_bytes(), kind)
    }

    fn answer(input: u64) -> Value {
        json!({"type": "assistant", "message": {"model": "m", "usage":
            {"input_tokens": input, "cache_read_input_tokens": 90, "output_tokens": 7}}})
    }

    fn user(words: &str) -> Value {
        json!({"type": "user", "message": {"content": words}})
    }

    fn claude_limit() -> Value {
        json!({"type": "assistant", "isApiErrorMessage": true, "error": "rate_limit",
            "quotaLimits": {"status": "rejected", "resetsAt": 500},
            "message": {"model": "<synthetic>", "usage": {"input_tokens": 0}}})
    }

    #[test]
    fn a_claude_record_waits_only_while_the_limit_is_its_last_word() {
        let side = json!({"type": "assistant", "isSidechain": true,
            "message": {"model": "m", "usage": {"input_tokens": 9999}}});
        let after = json!({"type": "last-prompt"});
        let command = user("<command-name>/usage</command-name>");
        let limited = [
            user("go"),
            answer(10),
            user("on"),
            claude_limit(),
            side,
            after,
            command,
        ];
        let found = end(Kind::Claude, &limited);
        assert_eq!(found.resets, Some(500));
        let context = Context {
            tokens: 100,
            size: None,
        };
        assert_eq!(found.context, Some(context));
        // Or went on by itself, which the record marks as no message of the user.
        let mut went_on = limited.to_vec();
        let mut again = user("The limit has reset");
        again["isMeta"] = true.into();
        went_on.push(again);
        assert_eq!(end(Kind::Claude, &went_on).resets, None);
        // Another error, or a rate limit without a time.
        let mut other = claude_limit();
        other["quotaLimits"] = Value::Null;
        assert_eq!(end(Kind::Claude, &[answer(1), other]).resets, None);
        let summary = json!({"type": "system", "subtype": "compact_boundary"});
        assert_eq!(end(Kind::Claude, &[answer(1), summary]), End::default());
    }

    #[test]
    fn a_codex_record_names_the_limit_that_is_used_up() {
        let event = |payload: Value| json!({"type": "event_msg", "payload": payload});
        let count = event(json!({"type": "token_count", "info":
            {"last_token_usage": {"total_tokens": 50}, "model_context_window": 200}}));
        let full = event(json!({"type": "token_count", "info": null, "rate_limits": {
            "primary": {"used_percent": 100.0, "resets_at": 500},
            "secondary": {"used_percent": 40.0, "resets_at": 900}}}));
        let failed = event(json!({"type": "task_complete",
            "error": {"codex_error_info": "usage_limit_exceeded"}}));
        let started = event(json!({"type": "task_started"}));
        let limited = [count, started.clone(), full, failed];
        let found = end(Kind::Codex, &limited);
        assert_eq!(found.resets, Some(500));
        let context = Context {
            tokens: 50,
            size: Some(200),
        };
        assert_eq!(found.context, Some(context));
        let mut went_on = limited.to_vec();
        went_on.push(started);
        let found = end(Kind::Codex, &went_on);
        assert_eq!((found.resets, found.context), (None, Some(context)));
    }

    #[test]
    fn a_file_without_new_lines_is_not_read_again() {
        let temp = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(temp.path(), format!("{}\n", answer(10))).unwrap();
        let (stamp, _) = read(temp.path(), Kind::Claude, None).unwrap().unwrap();
        assert!(
            read(temp.path(), Kind::Claude, Some(stamp))
                .unwrap()
                .is_none()
        );
        std::fs::write(temp.path(), format!("{}\n\n", answer(20))).unwrap();
        let again = read(temp.path(), Kind::Claude, Some(stamp)).unwrap();
        assert_eq!(again.unwrap().1.context.unwrap().tokens, 110);
    }
}
