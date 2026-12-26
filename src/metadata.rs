// Released under the MIT License.
// Copyright, 2026, by Samuel Williams.

use bake::{Context, Error, Result};
use serde_json::Value;
use std::path::{Path, PathBuf};

use crate::cargo;

#[derive(Clone, Debug)]
pub(crate) struct Package {
    pub package_identifier: String,
    pub name: String,
    pub version: String,
    pub manifest_path: PathBuf,
}

#[derive(Clone, Debug)]
pub(crate) struct ExternalRepository {
    pub repository: String,
    pub branch: String,
    pub name: String,
    /// The checkout names of other configured repositories whose crates.io-publishable packages this checkout is also patched with, as a consumer that depends on one of them needs.
    pub patch: Vec<String>,
    /// Whether `test:coverage:consumers` measures this repository's tests.
    pub coverage: bool,
    /// The Cargo arguments of each of the repository's `test:coverage:consumers` runs, or `None` for the task's default.
    pub coverage_runs: Option<Vec<Vec<String>>>,
}

#[derive(Clone, Debug)]
pub(crate) struct Workspace {
    pub packages: Vec<Package>,
    pub external_repositories: Vec<ExternalRepository>,
}

pub(crate) fn read_workspace(context: &Context) -> Result<Workspace> {
    parse_workspace(&read_metadata(context)?)
}

/// The directory Cargo builds the workspace in, from its metadata, which accounts for `CARGO_TARGET_DIR` and the `build.target-dir` setting.
pub(crate) fn target_directory(metadata: &Value) -> Result<PathBuf> {
    metadata
        .get("target_directory")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .ok_or_else(|| Error::new("Cargo metadata did not contain a target directory"))
}

/// Reads the current workspace's Cargo metadata without dependencies.
pub(crate) fn read_metadata(context: &Context) -> Result<Value> {
    let output = cargo::metadata_in(context.root(), true)?;
    serde_json::from_slice(&output)
        .map_err(|error| Error::new(format!("could not parse Cargo metadata: {error}")))
}

/// Whether `cargo test --doc` is known to fail for the selection because it has no library to test.
///
/// `package` selects workspace members by exact name; otherwise every workspace member is selected. Cargo document-tests `lib`, `rlib`, and `proc-macro` targets, even with `doctest = false`, and fails with "no library targets found" when the selection has none, as in a workspace of binaries. Selections this cannot resolve, such as a package specification with a version or pattern, a dependency, or metadata without workspace or package lists, are not skipped, so Cargo decides.
pub(crate) fn can_skip_documentation_tests(metadata: &Value, package: Option<&str>) -> bool {
    let (Some(members), Some(packages)) = (
        metadata["workspace_members"].as_array(),
        metadata["packages"].as_array(),
    ) else {
        return false;
    };
    let mut selected = packages
        .iter()
        .filter(|candidate| members.contains(&candidate["id"]))
        .filter(|candidate| package.is_none_or(|name| candidate["name"] == name))
        .peekable();
    selected.peek().is_some() && selected.all(|candidate| !has_documentable_library(candidate))
}

fn has_documentable_library(package: &Value) -> bool {
    package["targets"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|target| target["kind"].as_array().into_iter().flatten())
        .any(|kind| matches!(kind.as_str(), Some("lib" | "rlib" | "proc-macro")))
}

pub(crate) fn parse_workspace(metadata: &Value) -> Result<Workspace> {
    let root = metadata
        .get("workspace_root")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .ok_or_else(|| Error::new("Cargo metadata did not contain a workspace root"))?;
    let packages = parse_packages(metadata)?;
    let external_repositories = read_external_repositories(metadata, &root)?;

    Ok(Workspace {
        packages,
        external_repositories,
    })
}

/// The crates.io-publishable workspace members in a workspace's metadata, sorted by name.
pub(crate) fn parse_packages(metadata: &Value) -> Result<Vec<Package>> {
    let workspace_members = metadata
        .get("workspace_members")
        .and_then(Value::as_array)
        .ok_or_else(|| Error::new("Cargo metadata did not contain workspace members"))?;
    let workspace_member_package_identifiers: Vec<_> = workspace_members
        .iter()
        .map(|member| {
            member
                .as_str()
                .ok_or_else(|| Error::new("Cargo metadata workspace member was not a string"))
        })
        .collect::<Result<_>>()?;
    let package_values = metadata
        .get("packages")
        .and_then(Value::as_array)
        .ok_or_else(|| Error::new("Cargo metadata did not contain packages"))?;

    let mut packages = Vec::new();
    for package in package_values {
        let package_identifier = required_string(package, "id", "Cargo package")?;
        if !workspace_member_package_identifiers.contains(&package_identifier.as_str())
            || !publishable_to_crates_io(package)
        {
            continue;
        }
        packages.push(Package {
            package_identifier,
            name: required_string(package, "name", "Cargo package")?,
            version: required_string(package, "version", "Cargo package")?,
            manifest_path: PathBuf::from(required_string(
                package,
                "manifest_path",
                "Cargo package",
            )?),
        });
    }
    packages.sort_by(|left, right| left.name.cmp(&right.name));
    for pair in packages.windows(2) {
        if pair[0].name == pair[1].name {
            return Err(Error::new(format!(
                "workspace contains more than one crates.io package named {:?}; external tests need one local package per crates.io name",
                pair[0].name
            )));
        }
    }

    Ok(packages)
}

pub(crate) fn read_external_repositories(
    metadata: &Value,
    workspace_root: &Path,
) -> Result<Vec<ExternalRepository>> {
    let external = metadata
        .get("metadata")
        .and_then(|value| value.get("bake"))
        .and_then(|value| value.get("test"))
        .and_then(|value| value.get("external"))
        .or_else(|| root_package_metadata(metadata, workspace_root));

    let Some(external) = external else {
        return Ok(Vec::new());
    };
    let entries = external
        .as_array()
        .ok_or_else(|| Error::new("Cargo metadata bake.test.external must be an array"))?;

    let mut repositories = Vec::with_capacity(entries.len());
    for entry in entries {
        if let Some(key) = entry.as_object().and_then(|table| {
            table
                .keys()
                .find(|key| !EXTERNAL_KEYS.contains(&key.as_str()))
        }) {
            return Err(Error::new(format!(
                "Cargo metadata external test entry has unknown key {key:?}; expected {}",
                EXTERNAL_KEYS.join(", ")
            )));
        }
        let repository = required_string(entry, "repository", "external test entry")?;
        let branch = entry
            .get("branch")
            .map(|branch| {
                branch.as_str().map(str::to_owned).ok_or_else(|| {
                    Error::new("Cargo metadata external test branch must be a string")
                })
            })
            .transpose()?
            .unwrap_or_else(|| "main".to_owned());
        validate_branch(&branch)?;

        let derived_name = repository_name(&repository)?;
        let name = entry
            .get("name")
            .map(|name| {
                name.as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| Error::new("Cargo metadata external test name must be a string"))
            })
            .transpose()?
            .unwrap_or(derived_name);
        validate_checkout_name(&name)?;

        repositories.push(ExternalRepository {
            repository: clone_url(&repository)?,
            branch,
            name,
            patch: read_patch(entry)?,
            coverage: read_coverage(entry)?,
            coverage_runs: read_coverage_runs(entry)?,
        });
    }

    repositories.sort_by(|left, right| left.name.cmp(&right.name));
    for pair in repositories.windows(2) {
        if pair[0].name == pair[1].name {
            return Err(Error::new(format!(
                "external repositories use the same checkout name {:?}; set distinct name values in Cargo.toml",
                pair[0].name
            )));
        }
    }
    for repository in &repositories {
        for name in &repository.patch {
            if *name == repository.name {
                return Err(Error::new(format!(
                    "external repository {:?} names itself in patch; list the other checkouts it depends on",
                    repository.name
                )));
            }
            if repository
                .patch
                .iter()
                .filter(|other| *other == name)
                .count()
                > 1
            {
                return Err(Error::new(format!(
                    "external repository {:?} names {name:?} in patch more than once",
                    repository.name
                )));
            }
            if !repositories.iter().any(|other| other.name == *name) {
                return Err(Error::new(format!(
                    "external repository {:?} names {name:?} in patch, which is not the checkout name of a configured external repository",
                    repository.name
                )));
            }
        }
    }

    Ok(repositories)
}

fn read_patch(entry: &Value) -> Result<Vec<String>> {
    let Some(patch) = entry.get("patch") else {
        return Ok(Vec::new());
    };
    patch
        .as_array()
        .and_then(|names| strings(names))
        .ok_or_else(|| {
            Error::new("Cargo metadata external test patch must be an array of checkout names")
        })
}

fn read_coverage(entry: &Value) -> Result<bool> {
    let Some(coverage) = entry.get("coverage") else {
        return Ok(true);
    };
    coverage
        .as_bool()
        .ok_or_else(|| Error::new("Cargo metadata external test coverage must be a boolean"))
}

/// The keys of an external entry, which rejects others so that a mistyped key, such as `patches`, fails rather than being ignored.
const EXTERNAL_KEYS: [&str; 6] = [
    "repository",
    "branch",
    "name",
    "patch",
    "coverage",
    "arguments",
];

/// The cargo-llvm-cov flags that `test:coverage:consumers` sets itself, or that would stop a run from testing and writing the full JSON report it reads.
const RESERVED_ARGUMENTS: [&str; 19] = [
    "--no-run",
    "--no-report",
    "--summary-only",
    "--skip-functions",
    "--json",
    "--lcov",
    "--cobertura",
    "--codecov",
    "--text",
    "--html",
    "--open",
    "--output-path",
    "--output-dir",
    "--dep-coverage",
    "--no-rustc-wrapper",
    "--ignore-filename-regex",
    "--remap-path-prefix",
    // Keeps the profiles of earlier runs, in the consumer's kept target directory.
    "--no-clean",
    // Overrides the consumer's own target directory.
    "--target-dir",
];

/// Prefixes of cargo-llvm-cov's coverage thresholds, which would let a consumer's coverage fail the task, which only reports.
const RESERVED_PREFIXES: [&str; 2] = ["--fail-under-", "--fail-uncovered-"];

/// The cargo-llvm-cov subcommands that do not run tests, and so would report profiles left by an earlier run. cargo-llvm-cov reads the first value that is not an option's as its subcommand, wherever it is.
const RESERVED_SUBCOMMANDS: [&str; 4] = ["report", "clean", "show-env", "nextest-archive"];

/// The cargo-llvm-cov options whose value is the next argument, when not given with `=`.
const VALUE_OPTIONS: [&str; 22] = [
    "-p",
    "--package",
    "--exclude",
    "--exclude-from-test",
    "--exclude-from-report",
    "-F",
    "--features",
    "--target",
    "--profile",
    "--cargo-profile",
    "--manifest-path",
    "-j",
    "--jobs",
    "--color",
    "--bin",
    "--example",
    "--test",
    "--bench",
    "--failure-mode",
    "-Z",
    "--config",
    "--target-dir",
];

/// One run for an array of strings, and one run for each array in an array of arrays of strings.
fn read_coverage_runs(entry: &Value) -> Result<Option<Vec<Vec<String>>>> {
    let runs = read_coverage_arguments(entry)?;
    for run in runs.iter().flatten() {
        let options: Vec<_> = run
            .iter()
            .take_while(|argument| *argument != "--")
            .collect();
        for (index, argument) in options.iter().enumerate() {
            let value = index > 0 && VALUE_OPTIONS.contains(&options[index - 1].as_str());
            if !value && RESERVED_SUBCOMMANDS.contains(&argument.as_str()) {
                return Err(Error::new(format!(
                    "Cargo metadata external test arguments cannot name the cargo llvm-cov subcommand {argument}: test:coverage:consumers needs every run to run the tests"
                )));
            }
            let flag = argument.split('=').next().unwrap_or(argument);
            if RESERVED_PREFIXES
                .iter()
                .any(|prefix| flag.starts_with(prefix))
            {
                return Err(Error::new(format!(
                    "Cargo metadata external test arguments cannot include {flag}: test:coverage:consumers reports and does not gate on coverage"
                )));
            }
            if RESERVED_ARGUMENTS.contains(&flag) {
                return Err(Error::new(format!(
                    "Cargo metadata external test arguments cannot include {flag}: test:coverage:consumers sets the report options itself, and needs every run to test and write a full JSON report"
                )));
            }
        }
    }
    Ok(runs)
}

fn read_coverage_arguments(entry: &Value) -> Result<Option<Vec<Vec<String>>>> {
    let Some(arguments) = entry.get("arguments") else {
        return Ok(None);
    };
    let invalid = || {
        Error::new(
            "Cargo metadata external test arguments must be a nonempty array of strings, the Cargo arguments of one coverage run, or of arrays of strings, one for each run",
        )
    };
    let items = arguments
        .as_array()
        .filter(|items| !items.is_empty())
        .ok_or_else(invalid)?;
    if let Some(run) = strings(items) {
        return Ok(Some(vec![run]));
    }
    items
        .iter()
        .map(|run| {
            run.as_array()
                .and_then(|run| strings(run))
                .ok_or_else(invalid)
        })
        .collect::<Result<_>>()
        .map(Some)
}

fn strings(items: &[Value]) -> Option<Vec<String>> {
    items
        .iter()
        .map(|item| item.as_str().map(str::to_owned))
        .collect()
}

fn root_package_metadata<'a>(metadata: &'a Value, workspace_root: &Path) -> Option<&'a Value> {
    let root_manifest = workspace_root.join("Cargo.toml");
    metadata
        .get("packages")?
        .as_array()?
        .iter()
        .find(|package| {
            package
                .get("manifest_path")
                .and_then(Value::as_str)
                .is_some_and(|manifest_path| Path::new(manifest_path) == root_manifest)
        })?
        .get("metadata")?
        .get("bake")?
        .get("test")?
        .get("external")
}

fn publishable_to_crates_io(package: &Value) -> bool {
    match package.get("publish") {
        None | Some(Value::Null) | Some(Value::Bool(true)) => true,
        Some(Value::Bool(false)) => false,
        Some(Value::Array(registries)) => registries
            .iter()
            .any(|registry| registry.as_str() == Some("crates-io")),
        Some(_) => false,
    }
}

pub(crate) fn required_string(value: &Value, key: &str, description: &str) -> Result<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| Error::new(format!("{description} must contain a nonempty {key}")))
}

fn clone_url(repository: &str) -> Result<String> {
    if repository.starts_with("https://")
        || repository.starts_with("http://")
        || repository.starts_with("ssh://")
        || repository.starts_with("git://")
        || repository.starts_with("git@")
        || repository.starts_with("file://")
    {
        return Ok(repository.to_owned());
    }

    let Some((owner, name)) = repository.split_once('/') else {
        return Err(Error::new(
            "external repository must be a Git URL or use owner/repository format",
        ));
    };
    if owner.is_empty() || name.is_empty() || name.contains('/') || owner.starts_with('-') {
        return Err(Error::new(
            "external repository has an invalid owner/repository name",
        ));
    }
    Ok(format!("https://github.com/{owner}/{name}"))
}

fn repository_name(repository: &str) -> Result<String> {
    let trimmed = repository.trim_end_matches('/').trim_end_matches(".git");
    let name = trimmed
        .rsplit(['/', ':'])
        .next()
        .filter(|name| !name.is_empty())
        .ok_or_else(|| Error::new("could not derive a checkout name from repository URL"))?;
    validate_checkout_name(name)?;
    Ok(name.to_owned())
}

fn validate_checkout_name(name: &str) -> Result<()> {
    // A leading hyphen would read as an option in `test:external --name NAME`.
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.starts_with('-')
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
    {
        return Err(Error::new(
            "external checkout names may contain only letters, numbers, dots, underscores, and hyphens, and cannot start with a hyphen",
        ));
    }
    Ok(())
}

fn validate_branch(branch: &str) -> Result<()> {
    if branch.is_empty() || branch.starts_with('-') || branch.chars().any(char::is_control) {
        return Err(Error::new(
            "external test branch must be nonempty and cannot start with a hyphen or contain control characters",
        ));
    }
    Ok(())
}

#[cfg(test)]
#[path = "metadata/tests.rs"]
mod tests;
