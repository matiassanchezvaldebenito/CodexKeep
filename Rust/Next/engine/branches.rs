//! At most one filesystem scan at a time. Results belong to the exact
//! visible routes and folders from which they were requested.
use crate::{
    desk::Desk,
    repo::{self, Branch},
};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    thread,
    time::{Duration, Instant},
};

type Route = (usize, String);
type Labels = HashMap<Route, (String, bool)>;
#[derive(Clone, PartialEq)]
struct Target {
    route: Route,
    automatic: bool,
    folders: Vec<String>,
}

fn targets(d: &Desk) -> Vec<Target> {
    d.routes
        .iter()
        .enumerate()
        .filter_map(|(slot, route)| {
            if !d.enabled(slot) {
                return None;
            }
            let mut folders = d.repositories(slot);
            let automatic = folders.is_empty();
            if automatic {
                let cwd = d.metadata(slot)?.1;
                if cwd.is_empty() {
                    return None;
                }
                folders.push(cwd.to_owned());
            }
            Some(Target {
                route: route.clone(),
                automatic,
                folders,
            })
        })
        .collect()
}

fn labels(items: &[Target], mut inspect: impl FnMut(&str) -> Option<Branch>) -> Labels {
    let mut cache = HashMap::new();
    let mut owners = HashMap::new();
    let mut result = Labels::new();
    for item in items {
        let mut seen = HashSet::new();
        let mut parts = Vec::new();
        let mut shared = false;
        for folder in &item.folders {
            let branch = cache
                .entry(folder.to_lowercase())
                .or_insert_with(|| inspect(folder));
            if let Some(b) = branch {
                if !seen.insert(b.root.clone()) {
                    continue;
                }
                parts.push(format!("{} / {}", b.name, b.branch));
                if let Some(other) = owners.insert(b.root.clone(), item.route.clone()) {
                    if let Some(entry) = result.get_mut(&other) {
                        entry.1 = true;
                    }
                    shared = true;
                }
            } else if !item.automatic {
                let name = Path::new(folder)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or(folder);
                parts.push(format!("{name} / No disponible"));
            }
        }
        if !parts.is_empty() {
            result.insert(item.route.clone(), (parts.join("   ·   "), shared));
        }
    }
    result
}

#[derive(Default)]
pub struct Monitor {
    current: Vec<Target>,
    pending: Option<thread::JoinHandle<(Vec<Target>, Labels)>>,
    next: Option<Instant>,
}

impl Monitor {
    pub fn refresh(&mut self, d: &mut Desk) -> bool {
        let mut repaint = false;
        let requested = targets(d);
        if self.current != requested {
            self.current = requested;
            self.next = None;
            repaint = !d.branches.is_empty();
            d.branches.clear();
        }
        if let Some(job) = &self.pending {
            if !job.is_finished() {
                return repaint;
            }
            if let Ok((items, new)) = self.pending.take().unwrap().join() {
                if items == self.current && d.branches != new {
                    d.branches = new;
                    repaint = true;
                }
            }
        }
        let now = Instant::now();
        if !self.current.is_empty() && self.next.is_none_or(|t| now >= t) {
            let copy = self.current.clone();
            self.next = Some(now + Duration::from_secs(15));
            self.pending = thread::Builder::new()
                .name("git-context".into())
                .spawn(move || {
                    let result = labels(&copy, repo::inspect);
                    (copy, result)
                })
                .ok();
        }
        repaint
    }
}

#[test]
fn shared_checkout_is_distinct_from_worktree_and_unavailable_folder() {
    let target = |i, automatic, paths: &[&str]| Target {
        route: (i, "thread".into()),
        automatic,
        folders: paths.iter().map(|s| s.to_string()).collect(),
    };
    let mut reads = 0;
    let data = labels(
        &[
            target(0, false, &["A", "nested", "unknown"]),
            target(1, true, &["A"]),
            target(2, true, &["linked"]),
            target(3, true, &["unknown"]),
        ],
        |path| {
            reads += 1;
            (path != "unknown").then(|| Branch {
                root: if path == "linked" { "worktree" } else { "main" }.into(),
                name: "project".into(),
                branch: "dev".into(),
            })
        },
    );
    assert_eq!(reads, 4);
    assert_eq!(
        data[&(0, "thread".into())],
        ("project / dev   ·   unknown / No disponible".into(), true)
    );
    assert!(data[&(1, "thread".into())].1);
    assert!(!data[&(2, "thread".into())].1);
    assert_eq!(data.len(), 3);
}
