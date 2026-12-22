//! The quick commands a repository offers, as `[[quick]]` tables in the
//! `.slc.toml` of the main checkout. Other names in the file are not ours.
use super::{Quick, Run};
use std::{fs, io::Read, os::unix::fs::OpenOptionsExt, path::Path};
use toml_edit::{Document, Item};

const NAME: &str = ".slc.toml";
const LIMIT: u64 = 256 * 1024;

pub fn read(project: &Path) -> Result<Vec<Quick>, String> {
    let failed = |e: &dyn std::fmt::Display| format!("{NAME} · {e}");
    // A link could make an error message show part of something private.
    let file = match fs::File::options()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
        .open(project.join(NAME))
    {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(failed(&e)),
    };
    if !file.metadata().map_err(|e| failed(&e))?.is_file() {
        return Err(failed(&"expected a file"));
    }
    let mut text = String::new();
    file.take(LIMIT + 1)
        .read_to_string(&mut text)
        .map_err(|e| failed(&e))?;
    if text.len() as u64 > LIMIT {
        return Err(failed(&"larger than 256 KB"));
    }
    parse(&text).map_err(|e| failed(&e))
}

fn parse(text: &str) -> Result<Vec<Quick>, String> {
    let document = Document::parse(text).map_err(|e| e.message().to_owned())?;
    let tables = match document.get("quick") {
        None => return Ok(vec![]),
        Some(Item::ArrayOfTables(tables)) => tables,
        Some(_) => return Err("write quick commands as [[quick]] tables".into()),
    };
    let mut list = vec![];
    for table in tables {
        let word = |key: &str| match table.get(key) {
            None => Ok(None),
            Some(item) => item
                .as_str()
                .map(|s| Some(s.to_owned()))
                .ok_or_else(|| format!("quick · {key} needs text")),
        };
        let quick = Quick {
            name: word("name")?.unwrap_or_default(),
            text: word("text")?.unwrap_or_default(),
            run: match word("run")?.as_deref() {
                None | Some("tab") => Run::Tab,
                Some("insert") => Run::Insert,
                Some("send") => Run::Send,
                Some(_) => return Err("quick · run is tab, insert or send".into()),
            },
            project: None,
        };
        quick
            .check()
            .map_err(|e| format!("quick {:?} · {e}", quick.name))?;
        list.push(quick);
    }
    Ok(list)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tables_become_commands_and_other_settings_are_left_alone() {
        let list = parse(
            "base = \"main\"\n[[quick]]\nname = \"Test\"\ntext = '''\ncargo test\n'''\n[[quick]]\nname = \"Review\"\ntext = \"Review {branch}\"\nrun = \"send\"\n",
        )
        .unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!((list[0].run, list[0].text.trim()), (Run::Tab, "cargo test"));
        assert_eq!(list[1].run, Run::Send);
        assert!(parse("base = 1").unwrap().is_empty());
        for (text, message) in [
            ("quick = 1", "[[quick]]"),
            ("[[quick]]\nname = \"a\"", "Enter the text"),
            ("[[quick]]\nname = \"a\"\ntext = 3", "text needs text"),
            (
                "[[quick]]\nname = \"a\"\ntext = \"b\"\nrun = \"now\"",
                "tab, insert",
            ),
            ("[[quick]]\nname = \"a\"\ntext = \"b\\u001b[2J\"", "control"),
        ] {
            let error = parse(text).unwrap_err();
            assert!(error.contains(message), "{error}");
        }
    }

    #[test]
    fn a_link_is_not_followed() {
        let dir = tempfile::tempdir().unwrap();
        assert!(read(dir.path()).unwrap().is_empty());
        let other = dir.path().join("other");
        fs::write(&other, "secret").unwrap();
        std::os::unix::fs::symlink(&other, dir.path().join(NAME)).unwrap();
        assert!(!read(dir.path()).unwrap_err().contains("secret"));
    }
}
