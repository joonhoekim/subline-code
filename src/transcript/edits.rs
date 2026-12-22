//! Edits as the patches Git writes, so that the diff view can read them. The
//! records of the agents hold them in different forms.
use super::{TOOL_LIMIT, text};
use serde_json::Value;
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq)]
pub enum What {
    Added,
    Deleted,
    Changed,
}

/// The lines that start the patch of one file.
fn header(path: &str, what: What) -> String {
    let path: String = path
        .chars()
        .map(|c| if c.is_control() { '?' } else { c })
        .collect();
    let mode = match what {
        What::Added => "new file mode 100644\n",
        What::Deleted => "deleted file mode 100644\n",
        What::Changed => "",
    };
    format!("diff --git a/{path} b/{path}\n{mode}")
}

/// Cut at the end of a line, since a patch has no room for a remark.
pub fn cut(mut patch: String) -> Arc<str> {
    if patch.len() > TOOL_LIMIT {
        let end = patch.as_bytes()[..TOOL_LIMIT]
            .iter()
            .rposition(|&b| b == b'\n');
        patch.truncate(end.map_or(0, |i| i + 1));
    }
    patch.into()
}

/// A whole file that appeared or went away.
pub fn file(path: &str, what: What, content: &str) -> String {
    let mut patch = header(path, what);
    let count = content.lines().count();
    if count == 0 {
        return patch;
    }
    let mark = if what == What::Added {
        patch += &format!("@@ -0,0 +1,{count} @@\n");
        '+'
    } else {
        patch += &format!("@@ -1,{count} +0,0 @@\n");
        '-'
    };
    for line in content.lines() {
        patch.push(mark);
        patch += line;
        patch.push('\n');
    }
    if !content.ends_with('\n') {
        patch += "\\ No newline at end of file\n";
    }
    patch
}

/// The hunks of a unified diff below a header of our own.
pub fn unified(path: &str, what: What, diff: &str) -> String {
    let mut patch = header(path, what);
    let start = if diff.starts_with("@@") {
        Some(0)
    } else {
        diff.find("\n@@").map(|i| i + 1)
    };
    if let Some(start) = start {
        patch += diff[start..].trim_end_matches('\n');
        patch.push('\n');
    }
    patch
}

/// The hunks Claude Code saved with the result of an edit.
pub fn claude(result: &Value) -> Arc<str> {
    let path = text(&result["filePath"]);
    let hunks = result["structuredPatch"].as_array();
    let mut patch = String::new();
    for hunk in hunks.into_iter().flatten() {
        let number = |key: &str| hunk[key].as_u64().unwrap_or(0);
        patch += &format!(
            "@@ -{},{} +{},{} @@\n",
            number("oldStart"),
            number("oldLines"),
            number("newStart"),
            number("newLines")
        );
        for line in hunk["lines"].as_array().into_iter().flatten() {
            patch += text(line);
            patch.push('\n');
        }
    }
    if patch.is_empty() {
        let created = result["type"] == "create" && !path.is_empty();
        return match result["content"].as_str().filter(|_| created) {
            Some(content) => cut(file(path, What::Added, content)),
            None => "".into(),
        };
    }
    cut(header(if path.is_empty() { "file" } else { path }, What::Changed) + &patch)
}

/// The changes Codex applied, by path.
pub fn applied(changes: &Value) -> Arc<str> {
    let mut patch = String::new();
    for (path, change) in changes.as_object().into_iter().flatten() {
        // Either {"add": {…}} or {"type": "add", …}.
        let kinds = [
            ("add", What::Added),
            ("delete", What::Deleted),
            ("update", What::Changed),
        ];
        for (name, what) in kinds {
            let change = if change["type"] == name {
                change
            } else {
                &change[name]
            };
            if !change.is_object() {
                continue;
            }
            patch += &match what {
                What::Changed => {
                    let path = change["move_path"].as_str().unwrap_or(path);
                    unified(path, what, text(&change["unified_diff"]))
                }
                _ => file(path, what, text(&change["content"])),
            };
        }
    }
    cut(patch)
}

/// The patch language of Codex. It names no lines, and a range that starts at
/// line 0 says so.
pub fn proposed(input: &str) -> Arc<str> {
    let mut patch = String::new();
    let mut whole: Option<(&str, String)> = None;
    let mut hunk: Vec<&str> = vec![];
    let finish = |patch: &mut String, hunk: &mut Vec<&str>| {
        let count = |mark: char| hunk.iter().filter(|l| !l.starts_with(mark)).count();
        if hunk.iter().any(|l| l.starts_with(['+', '-'])) {
            *patch += &format!("@@ -0,{} +0,{} @@\n", count('+'), count('-'));
            for line in hunk.iter() {
                *patch += if line.is_empty() { " " } else { line };
                patch.push('\n');
            }
        }
        hunk.clear();
    };
    for line in input.lines() {
        if let Some(rest) = line.strip_prefix("*** ") {
            finish(&mut patch, &mut hunk);
            if let Some((path, content)) = whole.take() {
                patch += &file(path, What::Added, &content);
            }
            match rest.split_once(" File: ") {
                Some(("Add", path)) => whole = Some((path, String::new())),
                Some(("Delete", path)) => patch += &header(path, What::Deleted),
                Some(("Update", path)) => patch += &header(path, What::Changed),
                _ => {}
            }
        } else if let Some((_, content)) = &mut whole {
            *content += line.strip_prefix('+').unwrap_or(line);
            content.push('\n');
        } else if line.starts_with("@@") {
            finish(&mut patch, &mut hunk);
        } else if line.is_empty() || line.starts_with([' ', '+', '-']) {
            hunk.push(line);
        }
    }
    finish(&mut patch, &mut hunk);
    if let Some((path, content)) = whole {
        patch += &file(path, What::Added, &content);
    }
    cut(patch)
}

/// The files of a patch for one line of text.
pub fn names(patch: &str) -> String {
    let files = patch.lines().filter_map(|line| {
        let (_, path) = line.strip_prefix("diff --git a/")?.split_once(" b/")?;
        Some(path)
    });
    files.take(10).collect::<Vec<_>>().join(", ")
}
