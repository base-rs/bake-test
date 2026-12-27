// Released under the MIT License.
// Copyright, 2026, by Samuel Williams.

//! Moving a reused checkout to the branch or tag its entry configures, when it is on another.

use bake::{Error, Result};
use std::path::Path;
use std::process::Command;
use toml_edit::{DocumentMut, Item};

/// Move the reused `checkout` to `configured`, a branch or tag, when it is on another, and otherwise leave it as it is.
///
/// Whether it is on `configured` is read locally, so a checkout already there is neither fetched nor changed. Moving it discards only the changes the tasks make themselves, the patch in the root `Cargo.toml` and the root `Cargo.lock`, which the task then makes again; it refuses, naming what is in the way, when the checkout has any other change, untracked files, or commits that are not on `origin`.
pub(super) fn follow(checkout: &Path, configured: &str) -> Result<()> {
    let at = position(checkout)?;
    if at.is(configured) {
        return Ok(());
    }
    let moving = || {
        format!(
            "{} is {}, but Cargo.toml lists {configured:?}",
            checkout.display(),
            at.describe()
        )
    };

    let changes = git(
        checkout,
        &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
    )?;
    let mut restore = Vec::new();
    let mut clean = None;
    let mut others = Vec::new();
    let mut entries = changes.split('\0').filter(|entry| !entry.is_empty());
    while let Some(entry) = entries.next() {
        let status = entry.get(..3).unwrap_or(entry);
        let path = entry.get(3..).unwrap_or_default();
        // A rename or copy is followed by the path it came from.
        if status.starts_with(['R', 'C']) {
            entries.next();
        }
        match (status, path) {
            (" M ", "Cargo.toml") if only_task_patches(checkout) => restore.push(path),
            (" M ", "Cargo.lock") => restore.push(path),
            ("?? ", "Cargo.lock") => clean = Some(path),
            _ => others.push(format!("{} {path:?}", status.trim())),
        }
    }
    if !others.is_empty() {
        return Err(Error::new(format!(
            "{}, and it has changes the task did not make: {}; commit or discard them, or move the directory, before running again",
            moving(),
            others.join(", ")
        )));
    }

    git(checkout, &["fetch", "--quiet", "--tags", "origin"]).map_err(|error| {
        Error::new(format!(
            "{}, and fetching it failed, so it cannot be moved there: {error}",
            moving()
        ))
    })?;
    let branch = format!("refs/remotes/origin/{configured}");
    let tag = format!("refs/tags/{configured}");
    let target = if exists(checkout, &branch) {
        Target::Branch(branch)
    } else if exists(checkout, &tag) {
        Target::Tag(tag)
    } else {
        return Err(Error::new(format!(
            "{}, which names no branch or tag on origin; to pin a commit, make a branch or tag for it",
            moving()
        )));
    };

    let local = format!("refs/heads/{configured}");
    let mut unpublished = vec!["HEAD"];
    if matches!(target, Target::Branch(_)) && exists(checkout, &local) {
        unpublished.push(&local);
    }
    for revision in unpublished {
        let commits = git(
            checkout,
            &[
                "rev-list",
                "--count",
                revision,
                "--not",
                "--remotes=origin",
                "--tags",
            ],
        )?;
        if commits.trim() != "0" {
            return Err(Error::new(format!(
                "{}, and {} has commits that are not on origin ({}); push or move them, or move the directory, before running again",
                moving(),
                revision.trim_start_matches("refs/heads/"),
                commits.trim()
            )));
        }
    }

    let mut commands = Vec::new();
    if !restore.is_empty() {
        commands.push([&["checkout", "--quiet", "HEAD", "--"][..], &restore].concat());
    }
    if let Some(path) = clean {
        commands.push(vec!["clean", "--quiet", "--force", "--", path]);
    }
    commands.push(match &target {
        Target::Branch(remote) => vec![
            "switch",
            "--quiet",
            "--force-create",
            configured,
            "--track",
            remote,
        ],
        Target::Tag(tag) => vec!["switch", "--quiet", "--detach", tag],
    });
    for arguments in commands {
        git(checkout, &arguments)?;
    }
    Ok(())
}

/// Where a checkout's `HEAD` is.
#[derive(Debug, PartialEq)]
enum Position {
    Branch(String),
    /// Detached, at these tags, which may be none.
    Detached(Vec<String>),
}

impl Position {
    fn is(&self, configured: &str) -> bool {
        match self {
            Self::Branch(branch) => branch == configured,
            Self::Detached(tags) => tags.iter().any(|tag| tag == configured),
        }
    }

    fn describe(&self) -> String {
        match self {
            Self::Branch(branch) => format!("on branch {branch:?}"),
            Self::Detached(tags) if tags.is_empty() => "at a detached commit".to_owned(),
            Self::Detached(tags) => format!("detached at {}", tags.join(", ")),
        }
    }
}

enum Target {
    Branch(String),
    Tag(String),
}

fn position(checkout: &Path) -> Result<Position> {
    match git(checkout, &["symbolic-ref", "--quiet", "--short", "HEAD"]) {
        Ok(branch) => Ok(Position::Branch(branch.trim().to_owned())),
        Err(_) => Ok(Position::Detached(
            git(checkout, &["tag", "--points-at", "HEAD"])?
                .lines()
                .map(str::to_owned)
                .collect(),
        )),
    }
}

fn exists(checkout: &Path, reference: &str) -> bool {
    git(checkout, &["show-ref", "--verify", "--quiet", reference]).is_ok()
}

/// Whether the root `Cargo.toml` differs from `HEAD`'s only by what the task's patch adds: `[patch.crates-io]` entries that give nothing but a `path`, and the `[patch]` tables holding them. A manifest that cannot be read counts as changed otherwise.
fn only_task_patches(checkout: &Path) -> bool {
    match (
        git(checkout, &["show", "HEAD:Cargo.toml"]),
        std::fs::read_to_string(checkout.join("Cargo.toml")),
    ) {
        (Ok(committed), Ok(current)) => differs_only_by_task_patches(&committed, &current),
        _ => false,
    }
}

pub(super) fn differs_only_by_task_patches(committed: &str, current: &str) -> bool {
    let (Ok(committed), Ok(mut current)) = (
        committed.parse::<DocumentMut>(),
        current.parse::<DocumentMut>(),
    ) else {
        return false;
    };
    let committed_patch = committed.get("patch");
    let committed_crates_io = committed_patch.and_then(|patch| patch.get("crates-io"));
    if let Some(patch) = current.get_mut("patch").and_then(Item::as_table_like_mut) {
        if let Some(crates_io) = patch.get_mut("crates-io").and_then(Item::as_table_like_mut) {
            let added: Vec<String> = crates_io
                .iter()
                .filter(|(name, item)| {
                    committed_crates_io.is_none_or(|committed| committed.get(name).is_none())
                        && item.as_inline_table().is_some_and(|table| {
                            table.len() == 1 && table.get("path").is_some_and(|path| path.is_str())
                        })
                })
                .map(|(name, _)| name.to_owned())
                .collect();
            for name in &added {
                crates_io.remove(name);
            }
            if crates_io.is_empty() && committed_crates_io.is_none() {
                patch.remove("crates-io");
            }
        }
        if patch.is_empty() && committed_patch.is_none() {
            current.remove("patch");
        }
    }
    current.to_string() == committed.to_string()
}

/// Run Git in `checkout` and return its output, or an error naming the command and what Git wrote to stderr.
fn git(checkout: &Path, arguments: &[&str]) -> Result<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(checkout)
        .args(arguments)
        .output()?;
    if !output.status.success() {
        return Err(Error::new(format!(
            "git {} failed in {}: {}",
            arguments.join(" "),
            checkout.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}
