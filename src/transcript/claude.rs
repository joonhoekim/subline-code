//! The records of Claude Code, `projects/FOLDER/ID.jsonl`.
use super::{Decoded, Event, Format, TEXT_LIMIT, TOOL_LIMIT, arguments, cut, parts, summary, text};
use serde_json::Value;

pub struct Claude;

/// Bookkeeping of the program, without anything said in the conversation.
const HIDDEN: [&str; 19] = [
    "agent-color",
    "agent-name",
    "agent-setting",
    "ai-title",
    "attribution-snapshot",
    "bridge-session",
    "custom-title",
    "file-history-delta",
    "file-history-snapshot",
    "last-prompt",
    "mode",
    "permission-mode",
    "pr-link",
    "progress",
    "queue-operation",
    "relocated",
    "summary",
    "tag",
    "worktree-state",
];

impl Format for Claude {
    fn decode(&self, record: &Value) -> Decoded {
        // Messages between a helper agent and the main one.
        if record["isSidechain"] == true {
            return Decoded::Hidden;
        }
        let events = match text(&record["type"]) {
            "user" if record["isCompactSummary"] == true => return Decoded::Hidden,
            "user" if record["isMeta"] == true => return Decoded::Hidden,
            "user" => user(record),
            "assistant" => assistant(record),
            "system" if record["subtype"] == "compact_boundary" => {
                vec![Event::Note("Earlier messages were summarised".into())]
            }
            "system" => return Decoded::Hidden,
            "attachment" => queued(&record["attachment"]),
            kind if HIDDEN.contains(&kind) => return Decoded::Hidden,
            _ => return Decoded::Unknown,
        };
        if events.is_empty() {
            Decoded::Hidden
        } else {
            Decoded::Events(events)
        }
    }
}

/// A prompt typed while the agent worked.
fn queued(attachment: &Value) -> Vec<Event> {
    let human = matches!(&attachment["origin"]["kind"], Value::Null)
        || attachment["origin"]["kind"] == "human";
    let prompt = attachment["type"] == "queued_command" && attachment["commandMode"] == "prompt";
    if !(human && prompt) {
        return vec![];
    }
    said(&parts(&attachment["prompt"])).into_iter().collect()
}

fn between<'a>(all: &'a str, tag: &str) -> Option<&'a str> {
    let (_, rest) = all.split_once(&format!("<{tag}>"))?;
    Some(rest.split_once(&format!("</{tag}>"))?.0.trim())
}

/// What the user wrote, or what a wrapper around it stands for.
fn said(all: &str) -> Option<Event> {
    let all = all.trim();
    if all.is_empty()
        || all.starts_with("<system-reminder>")
        || all.starts_with("<task-notification>")
    {
        return None;
    }
    if all.starts_with("[Request interrupted") {
        return Some(Event::Note("Interrupted".into()));
    }
    if all.starts_with("<command-") {
        let name = between(all, "command-name")?;
        let args = between(all, "command-args").unwrap_or_default();
        let line = format!("{name} {args}");
        return Some(Event::User(cut(line.trim(), TEXT_LIMIT)));
    }
    if all.starts_with("<local-command-") {
        let output = between(all, "local-command-stdout")?;
        let line = output.lines().next().unwrap_or_default();
        return (!line.is_empty()).then(|| Event::Note(line.chars().take(300).collect()));
    }
    Some(Event::User(cut(all, TEXT_LIMIT)))
}

fn user(record: &Value) -> Vec<Event> {
    let content = &record["message"]["content"];
    let Some(blocks) = content.as_array() else {
        return said(text(content)).into_iter().collect();
    };
    let mut events = vec![];
    let mut prompt = vec![];
    for block in blocks {
        match text(&block["type"]) {
            "tool_result" => events.push(Event::Result {
                id: text(&block["tool_use_id"]).into(),
                text: cut(&parts(&block["content"]), TOOL_LIMIT),
                failed: block["is_error"] == true,
                diff: cut(&patch(&record["toolUseResult"]), TOOL_LIMIT),
            }),
            "text" if !text(&block["text"]).starts_with("<system-reminder>") => {
                prompt.push(text(&block["text"]));
            }
            "image" => prompt.push("[image]"),
            _ => {}
        }
    }
    events.extend(said(&prompt.join("\n")));
    events
}

/// The lines an edit changed, from the hunks the program saved.
fn patch(result: &Value) -> String {
    let mut all = String::new();
    for hunk in result["structuredPatch"].as_array().into_iter().flatten() {
        let number = |key: &str| hunk[key].as_u64().unwrap_or(0);
        all += &format!(
            "@@ -{},{} +{},{} @@\n",
            number("oldStart"),
            number("oldLines"),
            number("newStart"),
            number("newLines")
        );
        for line in hunk["lines"].as_array().into_iter().flatten() {
            all += text(line);
            all.push('\n');
        }
    }
    all
}

fn assistant(record: &Value) -> Vec<Event> {
    let message = &record["message"];
    let mut events = vec![];
    for block in message["content"].as_array().into_iter().flatten() {
        match text(&block["type"]) {
            "text" => {
                let words = text(&block["text"]).trim();
                if record["isApiErrorMessage"] == true {
                    events.push(Event::Error(words.chars().take(2000).collect()));
                } else if !words.is_empty() {
                    events.push(Event::Answer(cut(words, TEXT_LIMIT)));
                }
            }
            "thinking" => {
                let words = text(&block["thinking"]).trim();
                if !words.is_empty() {
                    events.push(Event::Thinking(cut(words, TEXT_LIMIT)));
                }
            }
            "tool_use" => events.push(Event::Call {
                id: text(&block["id"]).into(),
                name: text(&block["name"]).into(),
                summary: summary(&block["input"]),
                input: arguments(&block["input"]),
                diff: "".into(),
            }),
            _ => {}
        }
    }
    let usage = &message["usage"];
    let model = text(&message["model"]);
    if usage.is_object() && model != "<synthetic>" {
        let count = |key: &str| usage[key].as_u64().unwrap_or(0);
        events.push(Event::Usage {
            answer: message["id"].as_str().map(Into::into),
            model: (!model.is_empty()).then(|| model.into()),
            read: count("input_tokens")
                + count("cache_creation_input_tokens")
                + count("cache_read_input_tokens"),
            wrote: count("output_tokens"),
        });
    }
    events
}
