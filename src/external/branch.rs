// Released under the MIT License.
// Copyright, 2026, by Samuel Williams.

//! Moving a reused checkout to the branch or tag its entry configures, when the entry has changed.

use bake::{Error, Result};
use std::path::{Component, Path};
use std::process::Output;
use toml_edit::{DocumentMut, Item};

/// The key in a checkout's Git configuration that records the entry's `branch` the checkout last followed.
const RECORD: &str = "bake-test.branch";

/// Follow a change to the entry's `branch` in the reused `checkout`: when `configured` is the branch or tag recorded at the last clone or move, leave the checkout as it is, wherever its user has switched it; otherwise, or when nothing is recorded, move it to `configured` unless it is already there, and record `configured`.
///
/// Both are read locally, so a checkout whose entry has not changed is neither fetched nor changed. Moving it discards only the changes the tasks make themselves, the patch in the root `Cargo.toml` and the root `Cargo.lock`, which the task then makes again; it refuses, naming what is in the way, when the checkout has any other change, untracked files, or commits that are not on `origin`. A checkout that records nothing, as one cloned by bake-test 0.4.0 or earlier, and cannot be moved is kept as it is, with a warning, as those versions kept every checkout. `own` names this workspace's packages, which the task patches in.
pub(super) fn follow(checkout: &Path, configured: &str, own: &[&str]) -> Result<()> {
    let recorded = recorded(checkout)?;
    if recorded.as_deref() == Some(configured) {
        return Ok(());
    }
    let at = position(checkout)?;
    if !at.is(configured)
        && let Err(error) = move_to(checkout, configured, &at, own, recorded.is_none())
    {
        if recorded.is_some() {
            return Err(error);
        }
        eprintln!(
            "warning: {error}; it records no branch, as a checkout cloned by bake-test 0.4.0 or earlier, so this run keeps it as it is"
        );
        return Ok(());
    }
    record(checkout, configured)
}

/// The entry's `branch` that `checkout` records it follows, if any, from its own configuration alone.
fn recorded(checkout: &Path) -> Result<Option<String>> {
    let value = optional(checkout, &["config", "--local", "--get", RECORD])?;
    Ok(value.map(|value| value.strip_suffix('\n').unwrap_or(&value).to_owned()))
}

/// Record `configured` as the entry's `branch` that `checkout` follows.
pub(super) fn record(checkout: &Path, configured: &str) -> Result<()> {
    git(
        checkout,
        &["config", "--local", "--replace-all", RECORD, configured],
    )
    .map(drop)
}

/// Move `checkout` from `at` to `configured`, or refuse; `early` checks what its own refs can decide before fetching it, so that a checkout that records nothing, which is then kept as it is, is not fetched either.
fn move_to(
    checkout: &Path,
    configured: &str,
    at: &Position,
    own: &[&str],
    early: bool,
) -> Result<()> {
    let moving = || {
        format!(
            "{} is {}, but Cargo.toml lists {configured:?}",
            checkout.display(),
            at.describe()
        )
    };
    let failed =
        |error: Error| Error::new(format!("{}, and moving it there failed: {error}", moving()));
    let keep = format!(
        "move the directory, or run `git config bake-test.branch {}` in it to keep it where it is",
        quoted(configured)
    );
    let no_target = || {
        Error::new(format!(
            "{}, which names neither a branch on origin nor a tag; to pin a commit, make a branch or tag for it",
            moving()
        ))
    };
    if configured == "HEAD" {
        return Err(no_target());
    }

    let changes = git(
        checkout,
        // Submodules are compared whatever the configuration says, as a switch may move them.
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--ignore-submodules=none",
        ],
    )
    .map_err(failed)?;
    let mut restore = Vec::new();
    let mut others = Vec::new();
    let mut entries = changes.split('\0').filter(|entry| !entry.is_empty());
    while let Some(entry) = entries.next() {
        let status = entry.get(..3).unwrap_or(entry);
        let path = entry.get(3..).unwrap_or_default();
        // A rename or copy, staged or not, is followed by the path it came from.
        if status
            .get(..2)
            .is_some_and(|both| both.contains(['R', 'C']))
        {
            entries.next();
        }
        match (status, path) {
            (" M ", "Cargo.toml") if only_task_patches(checkout, own) => restore.push(path),
            (" M ", "Cargo.lock") => restore.push(path),
            ("?? ", "Cargo.lock") => {}
            _ => others.push(format!("{} {path:?}", status.trim())),
        }
    }
    if !others.is_empty() {
        return Err(Error::new(format!(
            "{}, and it has changes the task did not make: {}; commit or discard them, {keep}",
            moving(),
            listed(others)
        )));
    }

    let branch = format!("refs/remotes/origin/{configured}");
    let local = format!("refs/heads/{configured}");
    let local_label = format!("branch {configured:?}");
    let published = |revision: &str, label: &str, origin: &str| -> Result<()> {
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
        )
        .map_err(failed)?;
        if commits.trim() != "0" {
            return Err(Error::new(format!(
                "{}, and {label} has commits that no branch {origin} or tag holds ({}); push or move them, {keep}",
                moving(),
                commits.trim()
            )));
        }
        Ok(())
    };
    // `--track` needs origin's configured refspecs to map the branch, which a single-branch clone's do not.
    let trackable = || -> Result<()> {
        let mapped = format!("refs/heads/{configured}:refs/remotes/origin/{configured}");
        let refspecs =
            optional(checkout, &["config", "--get-all", "remote.origin.fetch"]).map_err(failed)?;
        if refspecs.unwrap_or_default().lines().any(|refspec| {
            let refspec = refspec.strip_prefix('+').unwrap_or(refspec);
            refspec == "refs/heads/*:refs/remotes/origin/*" || refspec == mapped
        }) {
            return Ok(());
        }
        Err(Error::new(format!(
            "{}, and its `remote.origin.fetch` does not map origin's branches to `refs/remotes/origin/`, as a single-branch clone's does not; run `git remote set-branches origin '*'` in it, {keep}",
            moving()
        )))
    };
    // A branch whose local branch, if any, is reset, and which is tracked.
    let branch_checks = |origin: &str| -> Result<()> {
        if exists(checkout, &local) {
            published(&local, &local_label, origin)?;
        }
        trackable()
    };
    let tag = format!("refs/tags/{configured}");

    // Everything the checkout's own refs can decide, checked before fetching. What `configured` is, a branch on origin, which makes the local branch and the refspecs matter, or a tag, is known before fetching only when the checkout already has origin's branch or the tag; otherwise only the checks below decide. A stale `refs/remotes/origin/<configured>`, for a branch origin no longer has, can make these checks keep a checkout that the fetch would have let move, but never lets one move that the checks below would refuse.
    if early {
        let fetched = "on origin, as last fetched,";
        published("HEAD", "HEAD", fetched)?;
        let known = if exists(checkout, &branch) {
            branch_checks(fetched)?;
            Some(&branch)
        } else {
            exists(checkout, &tag).then_some(&tag)
        };
        if let Some(known) = known {
            unignored(checkout, known).map_err(failed)?.map_or(Ok(()), |paths| {
                Err(Error::new(format!(
                    "{}, and it has files Git ignores here that {configured:?} tracks: {paths}; move or remove them, {keep}",
                    moving()
                )))
            })?;
        }
    }

    // Branches only, whatever the configured refspecs, so that pruning never removes a tag, which may be all that holds a commit, and every branch on origin is fetched.
    git(
        checkout,
        &[
            "fetch",
            "--quiet",
            "--prune",
            "--no-prune-tags",
            "--tags",
            "origin",
            "+refs/heads/*:refs/remotes/origin/*",
        ],
    )
    .map_err(|error| {
        Error::new(format!(
            "{}, and fetching it failed, so it cannot be moved there: {error}",
            moving()
        ))
    })?;
    let target = if exists(checkout, &branch) {
        Target::Branch(branch.clone())
    } else if exists(checkout, &tag) {
        Target::Tag(tag)
    } else {
        return Err(no_target());
    };

    // Again, or for the first time, as pruning may have removed a branch that held a commit, and origin's refs now say what `configured` is. A file Git ignores that the target tracks stops the switch below.
    published("HEAD", "HEAD", "on origin")?;
    if matches!(target, Target::Branch(_)) {
        branch_checks("on origin")?;
    }

    let mut commands = Vec::new();
    if !restore.is_empty() {
        commands.push([&["checkout", "--quiet", "HEAD", "--"][..], &restore].concat());
    }
    // An untracked or ignored root lockfile is the task's; the switch must not stop at it, or keep it.
    commands.push(vec![
        "clean",
        "--quiet",
        "--force",
        "-x",
        "--",
        "Cargo.lock",
    ]);
    // An ignored file that the target tracks stops the switch rather than being overwritten.
    commands.push(match &target {
        Target::Branch(remote) => vec![
            "switch",
            "--quiet",
            "--no-overwrite-ignore",
            "--force-create",
            configured,
            "--track",
            remote,
        ],
        Target::Tag(tag) => vec![
            "switch",
            "--quiet",
            "--no-overwrite-ignore",
            "--detach",
            tag,
        ],
    });
    for arguments in commands {
        git(checkout, &arguments).map_err(failed)?;
    }
    eprintln!(
        "{} was {}; moved it to {configured:?}, which Cargo.toml lists",
        checkout.display(),
        at.describe()
    );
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
    // In full, as `--short` would shorten `refs/heads/v1` to `heads/v1` when a tag `v1` exists too.
    match optional(checkout, &["symbolic-ref", "--quiet", "HEAD"])? {
        Some(reference) => {
            let reference = reference.trim();
            Ok(Position::Branch(
                reference
                    .strip_prefix("refs/heads/")
                    .unwrap_or(reference)
                    .to_owned(),
            ))
        }
        None => Ok(Position::Detached(
            git(
                checkout,
                &[
                    "for-each-ref",
                    "--points-at=HEAD",
                    "--format=%(refname:lstrip=2)",
                    "refs/tags/",
                ],
            )?
            .lines()
            .map(str::to_owned)
            .collect(),
        )),
    }
}

fn exists(checkout: &Path, reference: &str) -> bool {
    git(checkout, &["show-ref", "--verify", "--quiet", reference]).is_ok()
}

/// Whether the root `Cargo.toml` differs from `HEAD`'s only by what the task's patch adds: `[patch.crates-io]` entries that give nothing but a `path`, and the `[patch]` tables holding them, where the entry names one of `own`, this workspace's packages, or its path leads into another directory of `external/`, as for a package of another checkout. A manifest that cannot be read counts as changed otherwise.
fn only_task_patches(checkout: &Path, own: &[&str]) -> bool {
    match (
        // With the conversions a checkout applies, such as line endings.
        git(checkout, &["cat-file", "--filters", "HEAD:Cargo.toml"]),
        std::fs::read_to_string(checkout.join("Cargo.toml")),
    ) {
        (Ok(committed), Ok(current)) => {
            differs_only_by_task_patches(&committed, &current, &|name, path| {
                own.contains(&name) || into_another_checkout(path)
            })
        }
        _ => false,
    }
}

/// Whether the relative `path`, from a checkout, leads into another directory beside it in `external/`.
fn into_another_checkout(path: &str) -> bool {
    let components: Vec<_> = Path::new(path).components().collect();
    matches!(
        components[..],
        [Component::ParentDir, Component::Normal(_), ..]
    )
}

/// Whether `current` is `committed` with only `[patch.crates-io]` entries added that give nothing but a `path` and that `task` says the task makes, given the entry's name and path, and the `[patch]` tables holding them.
pub(super) fn differs_only_by_task_patches(
    committed: &str,
    current: &str,
    task: &dyn Fn(&str, &str) -> bool,
) -> bool {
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
                            table.len() == 1
                                && table
                                    .get("path")
                                    .and_then(|path| path.as_str())
                                    .is_some_and(|path| task(name, path))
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
        // Adding to a table that only sub-tables declared gives it a header of its own.
        if let (Some(table), Some(committed)) = (
            patch.get_mut("crates-io").and_then(Item::as_table_mut),
            committed_crates_io.and_then(Item::as_table),
        ) {
            table.set_implicit(committed.is_implicit());
        }
        if patch.is_empty() && committed_patch.is_none() {
            current.remove("patch");
        }
    }
    if let (Some(table), Some(committed)) = (
        current.get_mut("patch").and_then(Item::as_table_mut),
        committed_patch.and_then(Item::as_table),
    ) {
        table.set_implicit(committed.is_implicit());
    }
    current.to_string() == committed.to_string()
}

/// The paths that `target` adds to what `HEAD` tracks and that are in the checkout already, which Git therefore ignores here, listed as in [`listed`], or `None`: a file, or a directory holding files Git ignores, which Git cannot remove for the target's file, unlike one that holds only files `HEAD` tracks, or nothing; the task's own `Cargo.lock` is not counted.
fn unignored(checkout: &Path, target: &str) -> Result<Option<String>> {
    let changes = git(
        checkout,
        &[
            "diff",
            "--name-status",
            "--no-renames",
            "-z",
            "HEAD",
            target,
        ],
    )?;
    let fields: Vec<&str> = changes.split('\0').collect();
    let mut in_the_way = Vec::new();
    for [status, path] in fields.as_chunks::<2>().0 {
        if *status != "A" || *path == "Cargo.lock" {
            continue;
        }
        let Ok(metadata) = checkout.join(path).symlink_metadata() else {
            continue;
        };
        if !metadata.is_dir()
            || !git(
                checkout,
                &[
                    "ls-files",
                    "-z",
                    "--others",
                    "--ignored",
                    "--exclude-standard",
                    "--",
                    &format!("{path}/"),
                ],
            )?
            .is_empty()
        {
            in_the_way.push(format!("{path:?}"));
        }
    }
    Ok((!in_the_way.is_empty()).then(|| listed(in_the_way)))
}

/// `items` joined with commas, the first 10 of them and how many more.
fn listed(mut items: Vec<String>) -> String {
    let more = items.len().saturating_sub(10);
    items.truncate(10);
    if more > 0 {
        items.push(format!("and {more} more"));
    }
    items.join(", ")
}

/// `value` as one word for a POSIX shell, quoted unless it needs no quoting.
fn quoted(value: &str) -> String {
    if value
        .chars()
        .all(|character| character.is_ascii_alphanumeric() || "+-./@_".contains(character))
    {
        value.to_owned()
    } else {
        format!("'{}'", value.replace('\'', "'\\''"))
    }
}

/// Run Git in `checkout` and return its output, or `None` when it exits with 1, as `config --get` does for an unset key and `symbolic-ref --quiet` for a detached `HEAD`.
fn optional(checkout: &Path, arguments: &[&str]) -> Result<Option<String>> {
    let output = run(checkout, arguments)?;
    if output.status.code() == Some(1) {
        return Ok(None);
    }
    checked(checkout, arguments, output).map(Some)
}

/// Run Git in `checkout` and return its output, or an error naming the command and what Git wrote to stderr.
fn git(checkout: &Path, arguments: &[&str]) -> Result<String> {
    run(checkout, arguments).and_then(|output| checked(checkout, arguments, output))
}

/// Run Git in `checkout`, and in no repository that the environment names.
fn run(checkout: &Path, arguments: &[&str]) -> Result<Output> {
    super::git_in(checkout)
        .args(arguments)
        .output()
        .map_err(|error| {
            Error::new(format!(
                "could not run git {} in {}: {error}",
                arguments.join(" "),
                checkout.display()
            ))
        })
}

/// The standard output of Git's `output`, or an error naming the command and what Git wrote to stderr.
fn checked(checkout: &Path, arguments: &[&str], output: Output) -> Result<String> {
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
