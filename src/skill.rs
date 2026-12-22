//! The skill that teaches an agent this program, carried in the program so that
//! each version has its own. Copies are written into the folders that agents
//! read, and compared with the one here.
use crate::state_file::Directory;
use std::{
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

pub const NAME: &str = "subline-code";

macro_rules! files {
    ($($name:literal),+) => {
        [$(($name, include_str!(concat!("../skills/subline-code/", $name)))),+]
    };
}

/// Every file of the skill, the main one first.
pub const FILES: [(&str, &str); 3] =
    files!["SKILL.md", "references/browser.md", "references/lead.md"];

/// The program of an agent, the folder of its settings and the one it reads
/// skills from, below the user's folder.
const AGENTS: [(&str, &str, &str); 5] = [
    ("claude", ".claude", ".claude/skills"),
    ("codex", ".codex", SHARED),
    ("gemini", ".gemini", SHARED),
    ("copilot", ".copilot", SHARED),
    ("opencode", ".config/opencode", SHARED),
];
const SHARED: &str = ".agents/skills";
/// Where a copy can be besides.
const ELSEWHERE: [&str; 4] = [
    ".codex/skills",
    ".gemini/skills",
    ".copilot/skills",
    ".config/opencode/skills",
];

/// The user's folders, or a test's.
pub struct Home {
    home: PathBuf,
    claude: Option<PathBuf>,
    path: Option<std::ffi::OsString>,
}

#[derive(Debug, PartialEq)]
pub struct Copy {
    /// The folder of the skill itself.
    pub folder: PathBuf,
    /// What it leads to when it is a link. That belongs to somebody else.
    pub link: Option<PathBuf>,
    /// The files that differ from this version's or are missing.
    pub differs: Vec<&'static str>,
}

fn is_skill(folder: &Path) -> bool {
    let text = fs::read_to_string(folder.join("SKILL.md")).unwrap_or_default();
    let mut lines = text.lines();
    lines.next() == Some("---")
        && lines
            .take_while(|l| *l != "---")
            .any(|l| l.strip_prefix("name:").is_some_and(|n| n.trim() == NAME))
}

fn copy(folder: PathBuf) -> Option<Copy> {
    is_skill(&folder).then(|| {
        let same = |name: &str, text: &str| {
            fs::read_to_string(folder.join(name)).is_ok_and(|there| there == text)
        };
        let differs = FILES.iter().filter(|(name, text)| !same(name, text));
        // The skills folder can be the link as well, or each file.
        let files = FILES.iter().map(|(name, _)| folder.join(name));
        let places = files.chain([folder.clone(), folder.join("references")]);
        let link = places
            .chain(folder.parent().map(Path::to_owned))
            .find(|place| place.is_symlink())
            .map(|place| place.canonicalize().unwrap_or(place));
        Copy {
            differs: differs.map(|(name, _)| *name).collect(),
            link,
            folder,
        }
    })
}

/// Write the skill as `skills/subline-code`. Another skill of that name stays.
pub fn install(skills: &Path) -> Result<PathBuf, String> {
    let folder = skills.join(NAME);
    let failed = |e: io::Error| format!("{} · {e}", folder.display());
    let mut places = vec![folder.clone(), folder.join("references")];
    places.extend(FILES.iter().map(|(name, _)| folder.join(name)));
    if let Some(link) = places.iter().find(|place| place.is_symlink()) {
        return Err(format!(
            "{} is a link. Update what it leads to",
            link.display()
        ));
    }
    if folder.join("SKILL.md").exists() && !is_skill(&folder) {
        return Err(format!("{} holds another skill", folder.display()));
    }
    for (name, text) in FILES {
        let path = folder.join(name);
        let parent = path.parent().unwrap_or(&folder);
        let dir = Directory::config(parent).map_err(failed)?;
        let write = || -> io::Result<()> {
            use std::os::unix::fs::PermissionsExt;
            let mut temp = tempfile::NamedTempFile::new_in(dir.path())?;
            temp.write_all(text.as_bytes())?;
            temp.as_file()
                .set_permissions(fs::Permissions::from_mode(0o644))?;
            temp.persist(&path)?;
            Ok(())
        };
        write().map_err(failed)?;
    }
    Ok(folder)
}

impl Home {
    pub fn user() -> Result<Self, String> {
        let home = env::var_os("HOME").map(PathBuf::from);
        Ok(Self {
            home: home.filter(|h| h.is_absolute()).ok_or("HOME unavailable")?,
            claude: env::var_os("CLAUDE_CONFIG_DIR")
                .filter(|d| !d.is_empty())
                .map(PathBuf::from),
            path: env::var_os("PATH"),
        })
    }

    #[cfg(test)]
    pub fn at(home: &Path) -> Self {
        Self {
            home: home.to_owned(),
            claude: None,
            path: None,
        }
    }

    fn at_home(&self, folder: &str) -> PathBuf {
        match (&self.claude, folder.strip_prefix(".claude")) {
            (Some(moved), Some(rest)) => moved.join(rest.trim_start_matches('/')),
            _ => self.home.join(folder),
        }
    }

    /// The folders the agents found here read skills from.
    fn folders(&self) -> Vec<PathBuf> {
        let mut folders = vec![];
        for (program, settings, skills) in AGENTS {
            let which = subline_terminal_proto::program::which;
            let found = which(Path::new(program), self.path.as_deref()).is_some()
                || self.at_home(settings).is_dir();
            let skills = self.at_home(skills);
            if found && !folders.contains(&skills) {
                folders.push(skills);
            }
        }
        folders
    }

    /// The copies in every folder an agent reads. Reads the disk.
    pub fn copies(&self) -> Vec<Copy> {
        let mut folders: Vec<_> = AGENTS.iter().map(|(_, _, s)| self.at_home(s)).collect();
        folders.extend(ELSEWHERE.iter().map(|s| self.at_home(s)));
        folders.sort_unstable();
        folders.dedup();
        let copies = folders.into_iter().map(|f| f.join(NAME));
        copies.filter_map(copy).collect()
    }

    /// The folders of skills that lack it, of agents found here.
    pub fn lacking(&self) -> Result<Vec<PathBuf>, String> {
        let folders = self.folders();
        if folders.is_empty() {
            return Err(
                "No agent found. Name the folder that yours reads skills from: \
                        slc skill install DIR"
                    .into(),
            );
        }
        // A folder that has it already keeps its links.
        let have: Vec<_> = self.copies().into_iter().map(|c| c.folder).collect();
        let lacks = |f: &PathBuf| !have.contains(&f.join(NAME));
        Ok(folders.into_iter().filter(lacks).collect())
    }

    pub fn install_for_agents(&self) -> Result<Vec<PathBuf>, String> {
        self.lacking()?.iter().map(|f| install(f)).collect()
    }

    /// Replace the copies that differ. Links stay as they are.
    pub fn update(&self) -> Result<Vec<PathBuf>, String> {
        let old = self.copies().into_iter();
        let old = old.filter(|c| c.link.is_none() && !c.differs.is_empty());
        old.map(|c| install(c.folder.parent().unwrap_or(&c.folder)))
            .collect()
    }
}

/// The lines only one text has, `-` for the old one and `+` for the new one.
pub fn changed(old: &str, new: &str) -> Vec<String> {
    let (a, b): (Vec<_>, Vec<_>) = (old.lines().collect(), new.lines().collect());
    // The length of the longest common part of what follows each pair.
    let mut common = vec![vec![0u32; b.len() + 1]; a.len() + 1];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            common[i][j] = if a[i] == b[j] {
                common[i + 1][j + 1] + 1
            } else {
                common[i + 1][j].max(common[i][j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    let mut lines = vec![];
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && a[i] == b[j] {
            (i, j) = (i + 1, j + 1);
        } else if j == b.len() || i < a.len() && common[i + 1][j] >= common[i][j + 1] {
            lines.push(format!("- {}", a[i]));
            i += 1;
        } else {
            lines.push(format!("+ {}", b[j]));
            j += 1;
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_of_another_version_is_found_and_replaced_and_a_link_is_not() {
        let temp = tempfile::tempdir().unwrap();
        let root = &temp.path().canonicalize().unwrap();
        let home = Home::at(root);
        assert!(home.install_for_agents().unwrap_err().contains("No agent"));
        fs::create_dir(root.join(".claude")).unwrap();
        fs::create_dir(root.join(".codex")).unwrap();
        let made = home.install_for_agents().unwrap();
        assert_eq!(made.len(), 2);
        assert!(home.copies().iter().all(|c| c.differs.is_empty()));
        assert!(
            home.install_for_agents().unwrap().is_empty(),
            "both have it"
        );

        let claude = root.join(".claude/skills").join(NAME);
        let main = claude.join("SKILL.md");
        fs::write(&main, FILES[0].1.replace("# ", "# My ")).unwrap();
        fs::remove_file(claude.join("references/lead.md")).unwrap();
        let shared = root.join(".agents/skills").join(NAME);
        let real = root.join("checkout");
        fs::rename(&shared, &real).unwrap();
        fs::write(real.join("SKILL.md"), format!("{}\nmine", FILES[0].1)).unwrap();
        std::os::unix::fs::symlink(&real, &shared).unwrap();
        let copies = home.copies();
        let of = |folder: &Path| copies.iter().find(|c| c.folder == folder).unwrap();
        assert_eq!(of(&claude).differs, ["SKILL.md", "references/lead.md"]);
        assert_eq!(of(&shared).link.as_deref(), Some(real.as_path()));
        assert_eq!(home.update().unwrap(), std::slice::from_ref(&claude));
        assert_eq!(fs::read_to_string(main).unwrap(), FILES[0].1);
        let linked = fs::read_to_string(real.join("SKILL.md")).unwrap();
        assert!(linked.ends_with("mine"));

        // As tools that keep dotfiles do, each file is a link of its own.
        fs::rename(claude.join("SKILL.md"), root.join("kept")).unwrap();
        fs::write(root.join("kept"), format!("{}\nmine", FILES[0].1)).unwrap();
        std::os::unix::fs::symlink(root.join("kept"), claude.join("SKILL.md")).unwrap();
        assert!(home.update().unwrap().is_empty());
        let skills = claude.parent().unwrap();
        assert!(install(skills).unwrap_err().contains("is a link"));
        assert!(claude.join("SKILL.md").is_symlink());
    }

    #[test]
    fn another_skill_of_the_name_stays() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join(NAME).join("SKILL.md");
        fs::create_dir(temp.path().join(NAME)).unwrap();
        fs::write(&file, "---\nname: other\n---\n").unwrap();
        assert!(install(temp.path()).unwrap_err().contains("another skill"));
        assert!(fs::read_to_string(file).unwrap().contains("other"));
    }

    #[test]
    fn every_file_of_the_skill_is_carried() {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("skills/subline-code");
        let files = |dir: &Path| fs::read_dir(dir).unwrap().count();
        assert_eq!(
            files(&folder) - 1 + files(&folder.join("references")),
            FILES.len()
        );
        assert!(is_skill(&folder));
    }

    #[test]
    fn only_lines_that_differ_are_listed() {
        assert_eq!(changed("a\nb\nc", "a\nB\nc\nd"), ["- b", "+ B", "+ d"]);
        assert!(changed("a", "a").is_empty());
    }
}
