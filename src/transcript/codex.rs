//! The records of Codex, `sessions/YEAR/MONTH/DAY/rollout-TIME-ID.jsonl`.
use super::{
    Decoded, Event, Format, TEXT_LIMIT, TOOL_LIMIT, arguments, cut, edits, parts, summary, text,
};
use serde_json::Value;

pub struct Codex;

/// Context the program adds in the user's name.
const ADDED: [&str; 8] = [
    "# AGENTS.md instructions",
    "<INSTRUCTIONS>",
    "<environment_context>",
    "<permissions",
    "<skill>",
    "<turn_aborted>",
    "<user_instructions>",
    "<user_shell_command>",
];

impl Format for Codex {
    fn decode(&self, record: &Value) -> Decoded {
        let payload = &record["payload"];
        let event = match text(&record["type"]) {
            "response_item" => return item(payload),
            "event_msg" => return event(payload),
            "turn_context" => payload["model"].as_str().map(|model| Event::Usage {
                answer: None,
                model: Some(model.into()),
                read: 0,
                wrote: 0,
            }),
            "compacted" => Some(Event::Note("Earlier messages were summarised".into())),
            "session_meta"
            | "world_state"
            | "inter_agent_communication"
            | "inter_agent_communication_metadata"
            | "token_usage_record"
            | "retained_context"
            | "security_risk_score"
            | "dynamic_tools_updated" => None,
            _ => return Decoded::Unknown,
        };
        event.map_or(Decoded::Hidden, |e| Decoded::Events(vec![e]))
    }
}

fn message(role: &str, words: &str) -> Option<Event> {
    let words = words.trim();
    if words.is_empty() {
        return None;
    }
    match role {
        "assistant" => Some(Event::Answer(cut(words, TEXT_LIMIT))),
        "user" if !ADDED.iter().any(|a| words.starts_with(a)) => {
            Some(Event::User(cut(words, TEXT_LIMIT)))
        }
        _ => None,
    }
}

fn item(payload: &Value) -> Decoded {
    let id = || text(&payload["call_id"]).to_owned();
    let event = match text(&payload["type"]) {
        "message" => message(text(&payload["role"]), &parts(&payload["content"])),
        "reasoning" => {
            let words = parts(&payload["summary"]);
            (!words.trim().is_empty()).then(|| Event::Thinking(cut(words.trim(), TEXT_LIMIT)))
        }
        "function_call" => {
            let input = text(&payload["arguments"]);
            let input = serde_json::from_str(input).unwrap_or_else(|_| input.into());
            Some(Event::Call {
                id: id(),
                name: text(&payload["name"]).into(),
                summary: summary(&input),
                input: arguments(&input),
                diff: "".into(),
            })
        }
        "custom_tool_call" => {
            let input = text(&payload["input"]);
            let patch = input.contains("*** Begin Patch");
            Some(Event::Call {
                id: id(),
                name: text(&payload["name"]).into(),
                summary: if patch {
                    changed(input)
                } else {
                    input
                        .lines()
                        .next()
                        .unwrap_or_default()
                        .chars()
                        .take(300)
                        .collect()
                },
                input: if patch {
                    "".into()
                } else {
                    cut(input, TOOL_LIMIT)
                },
                diff: if patch {
                    edits::proposed(input)
                } else {
                    "".into()
                },
            })
        }
        "local_shell_call" => Some(Event::Call {
            id: id(),
            name: "shell".into(),
            summary: summary(&payload["action"]),
            input: arguments(&payload["action"]),
            diff: "".into(),
        }),
        "web_search_call" => Some(Event::Call {
            id: id(),
            name: "web_search".into(),
            summary: summary(&payload["action"]),
            input: arguments(&payload["action"]),
            diff: "".into(),
        }),
        "function_call_output" | "custom_tool_call_output" => {
            let output = &payload["output"];
            let (words, failed) = match output.as_object() {
                Some(_) => (parts(&output["content"]), output["success"] == false),
                None => {
                    let words = parts(output);
                    let failed = failed(&words);
                    (words, failed)
                }
            };
            Some(Event::Result {
                id: id(),
                text: cut(&words, TOOL_LIMIT),
                failed,
                diff: "".into(),
            })
        }
        _ => None,
    };
    event.map_or(Decoded::Hidden, |e| Decoded::Events(vec![e]))
}

/// Whether the text a tool gave back says that it failed or was refused. The
/// record has no field for it.
fn failed(output: &str) -> bool {
    if output.starts_with('{')
        && let Ok(old) = serde_json::from_str::<Value>(output)
        && let Some(code) = old["metadata"]["exit_code"].as_i64()
    {
        return code != 0;
    }
    // A few lines about the run stand before the output itself.
    let code = output.lines().take(6).find_map(|line| {
        line.strip_prefix("Exit code: ")
            .or_else(|| line.strip_prefix("Process exited with code "))
    });
    if let Some(code) = code {
        return code.trim() != "0";
    }
    [
        "patch rejected",
        "apply_patch verification failed",
        "exec command rejected",
        "execution error:",
        "aborted by user",
    ]
    .iter()
    .any(|start| {
        let said = |line: &str| line.starts_with(start);
        output.lines().take(2).any(said)
    })
}

/// The files a patch touches.
fn changed(patch: &str) -> String {
    let files = patch.lines().filter_map(|line| {
        let (what, path) = line.strip_prefix("*** ")?.split_once(" File: ")?;
        matches!(what, "Add" | "Update" | "Delete").then_some(path)
    });
    files.take(10).collect::<Vec<_>>().join(", ")
}

/// What a patch changed: nothing when it failed or was refused.
fn landed(of: &Value, applied: bool) -> std::sync::Arc<str> {
    if applied {
        edits::applied(&of["changes"])
    } else {
        "".into()
    }
}

fn event(payload: &Value) -> Decoded {
    let event = match text(&payload["type"]) {
        "token_count" => {
            let last = &payload["info"]["last_token_usage"];
            last.is_object().then(|| Event::Usage {
                answer: None,
                model: None,
                read: last["input_tokens"].as_u64().unwrap_or(0),
                wrote: last["output_tokens"].as_u64().unwrap_or(0),
            })
        }
        "turn_aborted" => Some(Event::Note("Interrupted".into())),
        "error" => Some(Event::Error(
            text(&payload["message"]).chars().take(2000).collect(),
        )),
        // The patch that was applied, with the numbers of its lines.
        "patch_apply_end" => Some(Event::Edit {
            id: text(&payload["call_id"]).into(),
            diff: landed(payload, payload["success"] != false),
        }),
        // Some records hold finished items in place of messages. A message
        // found in both is shown once.
        "item_completed" => {
            let item = &payload["item"];
            let words = parts(&item["content"]);
            match text(&item["type"]) {
                "UserMessage" => message("user", &words),
                "AgentMessage" => message("assistant", &words),
                "FileChange" => Some(Event::Edit {
                    id: text(&item["id"]).into(),
                    diff: landed(
                        item,
                        item["status"] != "failed" && item["status"] != "declined",
                    ),
                }),
                _ => None,
            }
        }
        _ => None,
    };
    event.map_or(Decoded::Hidden, |e| Decoded::Events(vec![e]))
}
