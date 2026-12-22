use super::*;
use std::process::{Child, Command};

/// A shell with a child of its own, ended with the value.
struct Shell(Child);

impl Shell {
    fn new(script: &str) -> Self {
        let child = Command::new("sh").args(["-c", script]).spawn().unwrap();
        Self(child)
    }

    /// Its tree, once it has `count` processes and each `sleep` has replaced
    /// the shell that started it.
    fn tree(&self, count: usize) -> Vec<Process> {
        let start = Instant::now();
        loop {
            let tree = ports::tree(self.0.id());
            let started = |p: &Process| {
                *p == tree[0] || ports::below(*p).len() > 1 || p.name().as_deref() == Some("sleep")
            };
            if tree.len() == count && tree.iter().all(started) {
                return tree;
            }
            assert!(start.elapsed() < Duration::from_secs(60), "{tree:?}");
            thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        for p in ports::tree(self.0.id()) {
            let _ = end::process(p, "", true);
        }
        let _ = self.0.wait();
    }
}

fn session(id: u64) -> Owner {
    Owner::Session {
        id,
        name: format!("s{id}"),
        agent: None,
        worker: false,
        own: false,
    }
}

#[test]
fn a_program_with_a_row_of_its_own_leaves_the_session_it_runs_in() {
    let shell = Shell::new("sh -c 'sleep 60 & wait' & sleep 60 & wait");
    let tree = shell.tree(4);
    let below = |p: Process| ports::below(p);
    let inner = *tree.iter().find(|p| below(**p).len() == 2).unwrap();
    let trees = vec![(session(1), tree.clone()), (Owner::Window, below(inner))];
    let sample = Meter::default().measure(apart(trees));
    let [outer, window] = &sample.groups[..] else {
        panic!("{sample:?}")
    };
    assert_eq!(outer.programs[0].process, tree[0]);
    assert_eq!((outer.programs.len(), window.programs.len()), (2, 2));
    assert!(outer.memory().unwrap() > 0 && outer.cpu().is_none());
    assert!(window.programs.iter().any(|p| p.name == "sleep"));
}

#[test]
fn a_session_that_is_the_window_counts_once() {
    let shell = Shell::new("sleep 60 & wait");
    let tree = shell.tree(2);
    let trees = vec![(session(1), tree.clone()), (Owner::Window, tree)];
    let sample = Meter::default().measure(apart(trees));
    let [group] = &sample.groups[..] else {
        panic!("{sample:?}")
    };
    assert_eq!((&group.owner, group.programs.len()), (&Owner::Window, 2));
}

#[test]
fn processor_time_counts_from_the_look_before() {
    let shell = Shell::new("while :; do :; done");
    let tree = shell.tree(1);
    let mut meter = Meter::default();
    let mut look = || {
        meter
            .measure(vec![(session(1), tree.clone())])
            .groups
            .remove(0)
    };
    assert_eq!(look().cpu(), None);
    let start = Instant::now();
    while look().cpu().unwrap() < 5.0 {
        assert!(start.elapsed() < Duration::from_secs(60));
        thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn only_the_chosen_process_ends_and_force_is_a_choice_of_its_own() {
    let shell = Shell::new("trap '' TERM; while :; do sleep 0.05; done");
    let root = Process::read(shell.0.id()).unwrap();
    // Until the trap is set and the loop runs.
    let start = Instant::now();
    while ports::tree(shell.0.id()).len() < 2 {
        assert!(start.elapsed() < Duration::from_secs(60));
    }
    let refused = end::process(root, "loop", false).unwrap_err();
    assert!(refused.contains("still running"), "{refused}");
    let ended = end::process(root, "loop", true).unwrap();
    assert!(ended.starts_with("Ended loop ("), "{ended}");
    let gone = end::process(root, "loop", true).unwrap_err();
    assert!(gone.contains("had ended"), "{gone}");
}

#[test]
fn sizes_have_up_to_three_digits() {
    for (bytes, text) in [
        (0, "0 B"),
        (999, "999 B"),
        (1000, "1.0 KB"),
        (10 * 1024, "10 KB"),
        (1_500_000, "1.4 MB"),
        (1023 * 1024 * 1024, "1.0 GB"),
        (62 << 30, "62 GB"),
    ] {
        assert_eq!(size(bytes), text);
    }
}
