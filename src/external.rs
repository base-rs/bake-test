// Released under the MIT License.
// Copyright, 2026, by Samuel Williams.

use bake::{Error, Result};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::metadata::{self, ExternalRepository, Package, Workspace};
use crate::{cargo, manifest};

#[path = "external/branch.rs"]
mod branch;

/// The repositories to test: the one with the checkout name `name`, or every repository when there is no name.
pub(crate) fn select<'a>(
    repositories: &'a [ExternalRepository],
    name: Option<&str>,
) -> Result<Vec<&'a ExternalRepository>> {
    let Some(name) = name else {
        return Ok(repositories.iter().collect());
    };
    let names: Vec<_> = repositories
        .iter()
        .map(|repository| format!("{:?}", repository.name))
        .collect();
    let selected: Vec<_> = repositories
        .iter()
        .filter(|repository| repository.name == name)
        .collect();
    if selected.is_empty() {
        let configured = if names.is_empty() {
            "no external repositories are configured".to_owned()
        } else {
            format!("the configured names are {}", names.join(", "))
        };
        return Err(Error::new(format!(
            "no external repository has the checkout name {name:?}; {configured}"
        )));
    }
    Ok(selected)
}

/// A downstream repository's checkout, patched to resolve to the local packages.
#[derive(Debug)]
pub(crate) struct Checkout<'a> {
    pub repository: &'a ExternalRepository,
    pub path: PathBuf,
    /// The names of its workspace members, the only packages its runs may select with `-p`.
    pub members: Vec<String>,
}

/// Check out `selected`, with the repositories they name in `patch`, and those name, then patch each selected checkout with this workspace's packages and those of every checkout it reaches so, update its lockfile, and check that the patches are selected.
///
/// Repositories reached only through `patch` are checked out, to be patched in, but not patched or updated themselves: Cargo applies a workspace's patches only where it is the root, so the selected checkout's table must cover its whole graph.
pub(crate) fn prepare<'a>(
    context: &bake::Context,
    workspace: &Workspace,
    selected: &[&'a ExternalRepository],
) -> Result<Vec<Checkout<'a>>> {
    let reached: Vec<Vec<&str>> = selected
        .iter()
        .map(|repository| reachable(workspace, repository))
        .collect();
    let needed: Vec<&str> = selected
        .iter()
        .map(|repository| repository.name.as_str())
        .chain(reached.iter().flatten().copied())
        .collect();

    let own: Vec<&str> = workspace
        .packages
        .iter()
        .map(|package| package.name.as_str())
        .collect();
    let mut paths = std::collections::HashMap::new();
    for repository in &workspace.external_repositories {
        if needed.contains(&repository.name.as_str()) {
            paths.insert(
                repository.name.as_str(),
                checkout(context, repository, &own)?,
            );
        }
    }

    let mut checkouts = Vec::with_capacity(selected.len());
    for (repository, reached) in selected.iter().zip(&reached) {
        let path = paths[repository.name.as_str()].clone();
        let mut packages = workspace.packages.clone();
        for name in reached {
            for package in metadata::parse_packages(&read_metadata(&paths[name])?)? {
                if packages.iter().any(|other| other.name == package.name) {
                    return Err(Error::new(format!(
                        "external repository {:?} patches in {name:?}, but this workspace or another checkout it patches in also publishes a package named {:?}",
                        repository.name, package.name
                    )));
                }
                packages.push(package);
            }
        }
        manifest::patch_checkout(&path, &packages)?;
        cargo::update_in(&path)?;
        let members = ensure_local_patches_are_selected(&path, &packages)?;
        checkouts.push(Checkout {
            repository,
            path,
            members,
        });
    }
    Ok(checkouts)
}

/// The checkout names `repository` reaches through `patch`, directly or through the repositories it names, in the order they are first reached, without itself.
fn reachable<'a>(workspace: &'a Workspace, repository: &ExternalRepository) -> Vec<&'a str> {
    let mut reached: Vec<&str> = Vec::new();
    let mut pending: Vec<&str> = repository.patch.iter().map(String::as_str).collect();
    pending.reverse();
    while let Some(name) = pending.pop() {
        if name == repository.name || reached.contains(&name) {
            continue;
        }
        let configured = configured(workspace, name);
        reached.push(configured.name.as_str());
        pending.extend(configured.patch.iter().rev().map(String::as_str));
    }
    reached
}

fn configured<'a>(workspace: &'a Workspace, name: &str) -> &'a ExternalRepository {
    workspace
        .external_repositories
        .iter()
        .find(|repository| repository.name == name)
        .expect("patch names a configured repository, as reading the metadata checks")
}

fn read_metadata(checkout: &Path) -> Result<Value> {
    serde_json::from_slice(&cargo::metadata_in(checkout, true)?).map_err(|error| {
        Error::new(format!(
            "could not parse Cargo metadata of {}: {error}",
            checkout.display()
        ))
    })
}

/// Clone `repository` into `external/<name>/`, or reuse its checkout there, following a change to its `branch`; `own` names this workspace's packages.
fn checkout(
    context: &bake::Context,
    repository: &ExternalRepository,
    own: &[&str],
) -> Result<PathBuf> {
    let external_root = context.root().join("external");
    let destination = external_root.join(&repository.name);
    if destination.exists() {
        if !destination.join(".git").exists() {
            return Err(Error::new(format!(
                "{} exists but is not a Git checkout; move it before running external tests",
                destination.display()
            )));
        }
        ensure_origin(&destination, &repository.repository)?;
        branch::follow(&destination, &repository.branch, own)?;
        return Ok(destination);
    }

    std::fs::create_dir_all(&external_root)?;
    let status = git()
        .arg("clone")
        .arg(format!("--branch={}", repository.branch))
        .arg("--")
        .arg(&repository.repository)
        .arg(&destination)
        .status()?;
    if !status.success() {
        return Err(Error::new(format!(
            "git clone failed for {} at branch {:?}: {status}",
            repository.repository, repository.branch
        )));
    }

    branch::record(&destination, &repository.branch).map(|()| destination)
}

/// Git, without the variables that point it at a repository or its objects, such as those a hook sets, which would turn its commands on another repository than the checkout: those `git rev-parse --local-env-vars` lists, but for the ones that set configuration.
fn git() -> Command {
    let mut command = Command::new("git");
    for variable in [
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_OBJECT_DIRECTORY",
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_IMPLICIT_WORK_TREE",
        "GIT_GRAFT_FILE",
        "GIT_INDEX_FILE",
        "GIT_NO_REPLACE_OBJECTS",
        "GIT_REPLACE_REF_BASE",
        "GIT_PREFIX",
        "GIT_SHALLOW_FILE",
        "GIT_COMMON_DIR",
    ] {
        command.env_remove(variable);
    }
    command
}

/// [`git`], run in `directory`.
fn git_in(directory: &Path) -> Command {
    let mut command = git();
    command.arg("-C").arg(directory);
    command
}

fn ensure_origin(checkout: &Path, expected_repository: &str) -> Result<()> {
    let output = git_in(checkout)
        .args(["remote", "get-url", "origin"])
        .output()?;
    if !output.status.success() {
        return Err(Error::new(format!(
            "could not read origin for {}: {}",
            checkout.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }

    let actual_repository = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if normalize_repository(&actual_repository) != normalize_repository(expected_repository) {
        return Err(Error::new(format!(
            "{} is a checkout of {actual_repository:?}, but Cargo.toml lists {expected_repository:?}; choose another checkout name or move the existing directory",
            checkout.display()
        )));
    }

    Ok(())
}

fn normalize_repository(repository: &str) -> String {
    let repository = repository.trim_end_matches('/');
    let repository = repository.strip_suffix(".git").unwrap_or(repository);
    let github_path = repository
        .strip_prefix("https://github.com/")
        .or_else(|| repository.strip_prefix("http://github.com/"))
        .or_else(|| repository.strip_prefix("ssh://git@github.com/"))
        .or_else(|| repository.strip_prefix("git@github.com:"));

    if let Some(github_path) = github_path {
        format!("github.com/{github_path}")
    } else {
        repository.to_owned()
    }
}

/// Checks that every dependency on one of `local_packages` in the checkout resolves to the local package, and returns the names of the checkout's workspace members.
pub(crate) fn ensure_local_patches_are_selected(
    checkout: &Path,
    local_packages: &[Package],
) -> Result<Vec<String>> {
    let bytes = cargo::metadata_in(checkout, false)?;
    let metadata: Value = serde_json::from_slice(&bytes).map_err(|error| {
        Error::new(format!(
            "could not parse downstream Cargo metadata: {error}"
        ))
    })?;
    let packages = metadata
        .get("packages")
        .and_then(Value::as_array)
        .ok_or_else(|| Error::new("downstream Cargo metadata did not contain packages"))?;
    let package_names: std::collections::HashMap<_, _> = packages
        .iter()
        .filter_map(|package| {
            Some((
                package.get("id")?.as_str()?.to_owned(),
                package.get("name")?.as_str()?.to_owned(),
            ))
        })
        .collect();
    let local_package_identifiers: std::collections::HashMap<_, _> = local_packages
        .iter()
        .map(|package| (package.name.as_str(), package))
        .collect();
    let nodes = metadata
        .get("resolve")
        .and_then(|resolve| resolve.get("nodes"))
        .and_then(Value::as_array)
        .ok_or_else(|| Error::new("downstream Cargo metadata did not contain resolved nodes"))?;

    for node in nodes {
        let dependencies = node
            .get("deps")
            .and_then(Value::as_array)
            .into_iter()
            .flatten();
        for dependency in dependencies {
            let package_id = dependency
                .get("pkg")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    Error::new("Cargo dependency metadata did not contain a package identifier")
                })?;
            let Some(name) = package_names.get(package_id) else {
                continue;
            };
            if let Some(expected_package) = local_package_identifiers.get(name.as_str())
                && package_id != expected_package.package_identifier.as_str()
            {
                return Err(Error::new(format!(
                    "downstream dependency {name:?} did not resolve to the local package {} v{} at {}; update the dependency requirement in {} to accept the local package version",
                    expected_package.name,
                    expected_package.version,
                    expected_package
                        .manifest_path
                        .parent()
                        .unwrap_or(&expected_package.manifest_path)
                        .display(),
                    checkout.display()
                )));
            }
        }
    }

    // The workspace members' names, which a consumer's runs may select with `-p`.
    Ok(metadata
        .get("workspace_members")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|member| package_names.get(member.as_str()?).cloned())
        .collect())
}

pub(crate) fn run_cargo(checkout: &Path, arguments: &[String]) -> Result<()> {
    cargo::run_in(checkout, arguments)
}

#[cfg(test)]
#[path = "external/tests.rs"]
mod tests;
