// Released under the MIT License.
// Copyright, 2026, by Samuel Williams.

use bake::{Error, Result};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::metadata::{self, ExternalRepository, Package, Workspace};
use crate::{cargo, manifest};

/// The repositories to test: the one with the checkout name `name`, or every repository when there is no name.
pub(crate) fn select(
    repositories: Vec<ExternalRepository>,
    name: Option<&str>,
) -> Result<Vec<ExternalRepository>> {
    let Some(name) = name else {
        return Ok(repositories);
    };
    let names: Vec<_> = repositories
        .iter()
        .map(|repository| format!("{:?}", repository.name))
        .collect();
    let selected: Vec<_> = repositories
        .into_iter()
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
}

/// Check out `selected`, with the repositories they name in `patch`, then patch each selected checkout with this workspace's packages and those of the checkouts it names, update its lockfile, and check that the patches are selected.
///
/// Repositories named only in another's `patch` are checked out, to be patched in, but not patched or updated themselves: Cargo applies a workspace's patches only where it is the root.
pub(crate) fn prepare<'a>(
    context: &bake::Context,
    workspace: &Workspace,
    selected: &[&'a ExternalRepository],
) -> Result<Vec<Checkout<'a>>> {
    let mut needed: Vec<&str> = Vec::new();
    let mut pending: Vec<&str> = selected
        .iter()
        .map(|repository| repository.name.as_str())
        .collect();
    while let Some(name) = pending.pop() {
        if needed.contains(&name) {
            continue;
        }
        needed.push(name);
        pending.extend(configured(workspace, name).patch.iter().map(String::as_str));
    }

    let mut paths = std::collections::HashMap::new();
    for repository in &workspace.external_repositories {
        if needed.contains(&repository.name.as_str()) {
            paths.insert(repository.name.as_str(), checkout(context, repository)?);
        }
    }

    let mut checkouts = Vec::with_capacity(selected.len());
    for repository in selected {
        let path = paths[repository.name.as_str()].clone();
        let mut packages = workspace.packages.clone();
        for name in &repository.patch {
            for package in metadata::parse_packages(&read_metadata(&paths[name.as_str()])?)? {
                if packages.iter().any(|other| other.name == package.name) {
                    return Err(Error::new(format!(
                        "external repository {:?} names {name:?} in patch, but this workspace or another checkout it names also publishes a package named {:?}",
                        repository.name, package.name
                    )));
                }
                packages.push(package);
            }
        }
        manifest::patch_checkout(&path, &packages)?;
        cargo::update_in(&path)?;
        ensure_local_patches_are_selected(&path, &packages)?;
        checkouts.push(Checkout { repository, path });
    }
    Ok(checkouts)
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

fn checkout(context: &bake::Context, repository: &ExternalRepository) -> Result<PathBuf> {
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
        return Ok(destination);
    }

    std::fs::create_dir_all(&external_root)?;
    let status = Command::new("git")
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

    Ok(destination)
}

fn ensure_origin(checkout: &Path, expected_repository: &str) -> Result<()> {
    let output = Command::new("git")
        .arg("-C")
        .arg(checkout)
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

pub(crate) fn ensure_local_patches_are_selected(
    checkout: &Path,
    local_packages: &[Package],
) -> Result<()> {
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
                    "downstream dependency {name:?} did not resolve to this workspace's local package {} v{}; update the dependency requirement in {} to accept the local package version",
                    expected_package.name,
                    expected_package.version,
                    checkout.display()
                )));
            }
        }
    }

    Ok(())
}

pub(crate) fn run_cargo(checkout: &Path, arguments: &[String]) -> Result<()> {
    cargo::run_in(checkout, arguments)
}

#[cfg(test)]
#[path = "external/tests.rs"]
mod tests;
