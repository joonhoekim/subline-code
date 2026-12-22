//! Change a pull request on the service, after it was shown what is sent.
use super::{read, target};
use crate::{
    cli::terminal,
    forge::propose::{self, Hurdle},
    tasks::Options,
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::json;
use std::{
    fs::File,
    io::{self, Read},
    path::Path,
};
use subline_forge::{
    Act, Client, Programs, Pull, Sent, Subject,
    act::{Draft, Order},
    change::Outcome,
    pull::{Fate, Gate, Method},
};

pub const WORDS: [&str; 9] = [
    "create",
    "comment",
    "resolve",
    "unresolve",
    "rerun",
    "ready",
    "close",
    "reopen",
    "merge",
];

/// More than either service takes.
const BODY: u64 = 1024 * 1024;

fn body(options: &mut Options) -> Result<Option<String>> {
    let text = options.take("--body")?;
    let Some(file) = options.take("--body-file")? else {
        return Ok(text);
    };
    ensure!(text.is_none(), "use either --body or --body-file");
    let mut bytes = vec![];
    if file == "-" {
        io::stdin().lock().take(BODY + 1).read_to_end(&mut bytes)?;
    } else {
        let source = File::open(&file).with_context(|| file.clone())?;
        source.take(BODY + 1).read_to_end(&mut bytes)?;
    }
    ensure!(bytes.len() as u64 <= BODY, "the text is too long");
    Ok(Some(
        String::from_utf8(bytes).context("the text is not UTF-8")?,
    ))
}

/// What goes out: the change, a title for it, and the lines to approve.
struct Plan {
    client: Client,
    subject: Subject,
    act: Act,
    title: String,
    lines: Vec<String>,
}

pub fn run(word: &str, root: &Path, mut options: Options, as_json: bool) -> Result<()> {
    let yes = options.flag("--yes");
    let meant = matches!(word, "create" | "comment") && options.flag("--quick-actions");
    let plan = if word == "create" {
        create(root, options)?
    } else {
        change(word, root, options)?
    };
    eprintln!("{}", plan.title);
    plan.lines.iter().for_each(|l| terminal::quote(l));
    name_actions(&plan.act.quick_actions(plan.client.repo.kind), meant)?;
    if !yes {
        ensure!(
            terminal::present(),
            "Nothing was sent. Add --yes when the user has agreed to it"
        );
        if !terminal::agrees("Send this?")? {
            println!("Nothing was sent");
            return Ok(());
        }
    }
    let sent = plan.client.act(&plan.subject, &plan.act);
    if let Some(problem) = sent.message() {
        bail!(problem);
    }
    let number = match sent {
        Sent::Done(Some(number)) => number,
        _ => plan.subject.number,
    };
    if as_json {
        println!("{}", json!({"done": plan.act.done(), "number": number}));
    } else {
        let sign = plan.client.repo.kind.sign();
        println!("{}  {sign}{number}", plan.act.done());
    }
    Ok(())
}

/// Lines of the text that do something when they arrive need their own word.
pub(super) fn name_actions(actions: &[String], meant: bool) -> Result<()> {
    if actions.is_empty() {
        return Ok(());
    }
    eprintln!("GitLab carries out these lines instead of showing them:");
    actions.iter().for_each(|l| terminal::quote(l));
    ensure!(
        meant,
        "Nothing was sent. Add --quick-actions when the user wants these lines to act, \
         or put them in a block of code"
    );
    Ok(())
}

fn create(root: &Path, mut options: Options) -> Result<Plan> {
    let text = body(&mut options)?;
    let title = options.take("--title")?;
    let base = options.take("--base")?;
    let draft = options.flag("--draft");
    ensure!(options.0.is_empty(), super::super::invalid());
    let (here, _) = super::project(root)?;
    let proposal = match propose::propose(&here, base.as_deref(), &Programs::default()) {
        Ok(proposal) => proposal,
        Err(Hurdle::Push(text)) => bail!("{text}. Push it first"),
        Err(Hurdle::Other(text)) => bail!(text),
    };
    let draft = Draft {
        title: title.unwrap_or(proposal.title).trim().to_owned(),
        body: text.unwrap_or(proposal.body),
        base: proposal.base,
        branch: proposal.branch,
        source: proposal.source,
        draft,
    };
    ensure!(!draft.title.is_empty(), "the title is empty");
    let repo = &proposal.client.repo;
    let state = if draft.draft { " as a draft" } else { "" };
    let mut lines = proposal.notes;
    lines.push(format!("Title  {}", draft.title));
    lines.push(draft.body.clone());
    Ok(Plan {
        title: format!(
            "New {} in {repo}{state}: {}:{} into {}",
            repo.kind.pull(),
            draft.source,
            draft.branch,
            draft.base
        ),
        lines,
        client: proposal.client,
        subject: Subject::default(),
        act: Act::Create(draft),
    })
}

fn change(word: &str, root: &Path, mut options: Options) -> Result<Plan> {
    let thread = match word {
        "comment" | "resolve" | "unresolve" => options.take("--thread")?,
        _ => None,
    };
    let text = if word == "comment" {
        body(&mut options)?
    } else {
        None
    };
    let job = if word == "rerun" {
        options.take("--job")?
    } else {
        None
    };
    let merging = Merging::take(word, &mut options)?;
    super::super::no_flags(&options)?;
    ensure!(options.0.len() <= 1, "expected one pull request");
    let (client, number) = target(root, options.0.first())?;
    let pull = client.pull(number)?;
    let mut lines = vec![pull.change.title.clone()];
    let known = |id: String| -> Result<String> {
        let found = pull.threads.iter().any(|t| t.id == id);
        ensure!(found, "There is no thread {id}. slc pr view lists them");
        Ok(id)
    };
    let act = match word {
        "comment" => {
            let body = text.context("--body or --body-file is missing")?;
            let body = body.trim_end().to_owned();
            ensure!(!body.is_empty(), "the text is empty");
            lines.push(body.clone());
            match thread {
                Some(id) => Act::Reply {
                    thread: known(id)?,
                    body,
                },
                None => Act::Comment { body },
            }
        }
        "resolve" | "unresolve" => Act::Resolve {
            thread: known(thread.context("--thread is missing")?)?,
            resolved: word == "resolve",
        },
        "rerun" => rerun(&pull, &job.context("--job is missing")?, &mut lines)?,
        "ready" => Act::Ready,
        "close" => Act::Close,
        "reopen" => Act::Reopen,
        _ => merging.act(&pull, &mut lines)?,
    };
    let what = match &act {
        Act::Comment { .. } => "Comment on",
        Act::Reply { .. } => "Reply to a thread in",
        Act::Resolve { resolved: true, .. } => "Resolve a thread in",
        Act::Resolve { .. } => "Open a thread again in",
        Act::Rerun { .. } | Act::RerunFailed { .. } => "Run checks again in",
        Act::Ready => "Mark as ready",
        Act::Close => "Close without merging",
        Act::Reopen => "Open again",
        Act::CancelAuto { .. } => "Stop the automatic merge of",
        Act::Merge(_) => "Merge",
        Act::Auto(_) => "Merge once nothing is missing",
        Act::Create(_) => "Create",
    };
    let sign = client.repo.kind.sign();
    Ok(Plan {
        title: format!("{what} {}{sign}{number}", client.repo),
        lines,
        subject: Subject::of(&pull),
        client,
        act,
    })
}

fn rerun(pull: &Pull, name: &str, lines: &mut Vec<String>) -> Result<Act> {
    if name == "failed"
        && let Some((repo, run, names)) = crate::pages::request::failed_run(pull)
    {
        lines.extend(names);
        return Ok(Act::RerunFailed { repo, run });
    }
    let job = read::choose(pull, (name != "failed").then_some(name))?;
    ensure!(
        job.outcome == Outcome::Failed,
        "{} has not failed",
        job.name
    );
    let handle = job.handle.clone();
    let handle = handle.with_context(|| format!("The service cannot run {} again", job.name))?;
    lines.push(job.name.clone());
    Ok(Act::Rerun {
        repo: handle.repo,
        job: handle.job,
    })
}

#[derive(Default)]
struct Merging {
    method: Option<Method>,
    auto: bool,
    cancel: bool,
    head: Option<String>,
    delete: Option<bool>,
}

impl Merging {
    fn take(word: &str, options: &mut Options) -> Result<Self> {
        if word != "merge" {
            return Ok(Self::default());
        }
        let method = match options.take("--method")? {
            Some(name) => Some(Method::parse(&name).context("use merge, squash or rebase")?),
            None => None,
        };
        let (auto, cancel) = (options.flag("--auto"), options.flag("--cancel-auto"));
        ensure!(!(auto && cancel), "use either --auto or --cancel-auto");
        let delete = match (
            options.flag("--delete-branch"),
            options.flag("--keep-branch"),
        ) {
            (false, false) => None,
            (delete, keep) => {
                ensure!(
                    delete != keep,
                    "use either --delete-branch or --keep-branch"
                );
                Some(delete)
            }
        };
        Ok(Self {
            method,
            auto,
            cancel,
            head: options.take("--head")?,
            delete,
        })
    }

    fn act(self, pull: &Pull, lines: &mut Vec<String>) -> Result<Act> {
        let merge = &pull.merge;
        let change = &pull.change;
        ensure!(change.state.is_open(), "It is {}", change.state.word());
        if self.cancel {
            ensure!(merge.waiting, "It does not merge by itself");
            return Ok(Act::CancelAuto {
                queue: merge.queued,
            });
        }
        ensure!(
            !merge.waiting,
            "It already merges by itself or is in the queue"
        );
        if let Some(head) = &self.head {
            ensure!(
                head.len() >= 7 && change.head.starts_with(head.as_str()),
                "The newest commit is {}, not {head}",
                change.head
            );
        }
        let usual = merge.methods.first();
        let usual = usual.context("You may not merge into this repository")?;
        let method = self.method.unwrap_or(*usual);
        ensure!(
            merge.methods.contains(&method),
            "The repository does not allow {}",
            method.word()
        );
        let needs = merge.needs.join("; ");
        if self.auto {
            ensure!(
                merge.auto && merge.gate != Gate::Open,
                "An automatic merge is not possible now"
            );
        } else {
            ensure!(merge.gate != Gate::Shut, "It waits for: {needs}");
        }
        let delete = match merge.branch {
            Fate::Choice(usual) => Some(self.delete.unwrap_or(usual)),
            fate => {
                let gone = fate == Fate::Deleted;
                if self.delete.is_some_and(|d| d != gone) {
                    bail!("The settings of the repository decide about the branch, not one merge");
                }
                None
            }
        };
        let queue = merge.queue && !self.auto;
        lines.push(format!("{} into {}", change.branch, change.base));
        lines.push(if queue {
            "Method  the merge queue decides".into()
        } else {
            format!("Method  {}", method.word())
        });
        lines.push(format!("Commit  {}", change.head));
        if !needs.is_empty() {
            lines.push(format!("Waits for  {needs}"));
        }
        let gone = merge.branch == Fate::Deleted || delete == Some(true);
        lines.push(if gone {
            format!("The service deletes {} there afterwards", change.branch)
        } else {
            format!("{} stays on the service", change.branch)
        });
        let order = Order {
            method,
            head: change.head.clone(),
            delete_branch: delete,
            queue,
            base: change.base.clone(),
        };
        Ok(if self.auto {
            Act::Auto(order)
        } else {
            Act::Merge(order)
        })
    }
}
