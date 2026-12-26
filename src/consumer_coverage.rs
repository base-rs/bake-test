// Released under the MIT License.
// Copyright, 2026, by Samuel Williams.

//! Consumer coverage: the regions of this workspace's code that its own tests cover but no downstream repository's tests reach.

use bake::{Error, Result};
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Instant;

use crate::cargo;
use crate::exclusions::Exclusion;
use crate::external::Checkout;
use crate::metadata::Package;

mod report;

pub(crate) use report::ConsumerCoverage;
use report::Regions;

/// The Cargo arguments of a consumer's run when its entry gives none.
const DEFAULT_ARGUMENTS: [&str; 3] = ["--workspace", "--all-targets", "--all-features"];

/// The Cargo arguments of this workspace's own run: those of `test:coverage`, with every target and feature, so that it measures everything a consumer could build.
const WORKSPACE_ARGUMENTS: [&str; 4] =
    ["--workspace", "--locked", "--all-targets", "--all-features"];

/// The lines of a failed run's log that its error repeats.
const LOG_TAIL_LINES: usize = 20;

/// What to measure: this workspace, its packages, and the prepared consumer checkouts.
pub(crate) struct Measurement<'a> {
    pub root: &'a Path,
    pub target_directory: &'a Path,
    pub packages: &'a [Package],
    pub checkouts: &'a [Checkout<'a>],
    pub exclusions: &'a [Exclusion],
}

/// One workspace's coverage runs, made one after another, since they share a target directory.
#[derive(Debug)]
struct Job {
    /// `workspace` for this workspace, or the consumer's checkout name.
    name: String,
    /// Where Cargo runs.
    directory: PathBuf,
    /// The build directory, given as `CARGO_TARGET_DIR`, or `None` for Cargo's own choice.
    target_directory: Option<PathBuf>,
    /// The `cargo llvm-cov` arguments of each run, before `--json --output-path`.
    runs: Vec<Vec<String>>,
    /// Where the runs' log and JSON reports go.
    output: PathBuf,
}

/// Run this workspace's coverage and each consumer's, at most `parallelism` jobs at once, then compare them.
///
/// Each consumer builds in a target directory of its own, under the workspace's, so that no two runs share one: `cargo llvm-cov` removes the profiles it finds in its target directory before it runs.
pub(crate) fn measure(
    measurement: &Measurement<'_>,
    parallelism: usize,
) -> Result<ConsumerCoverage> {
    let output = measurement.target_directory.join("consumer-coverage");
    fs::create_dir_all(&output).map_err(|error| {
        Error::new(format!(
            "failed to create the consumer coverage directory {}: {error}",
            output.display()
        ))
    })?;
    let jobs = jobs(measurement, &output);

    let root = canonical(measurement.root);
    let excluded = [
        root.join("external"),
        canonical(measurement.target_directory),
    ];
    let include = |path: &Path| {
        path.starts_with(&root) && !excluded.iter().any(|directory| path.starts_with(directory))
    };
    let mut results = run_jobs(&jobs, parallelism, &include).into_iter();

    let mut failures = Vec::new();
    let workspace = results
        .next()
        .expect("the workspace's own job runs first")
        .unwrap_or_else(|error| {
            failures.push(error.to_string());
            Regions::default()
        });
    let mut consumers = Vec::with_capacity(jobs.len() - 1);
    for (job, result) in jobs.iter().skip(1).zip(results) {
        match result {
            Ok(regions) => consumers.push((job.name.clone(), regions)),
            Err(error) => failures.push(error.to_string()),
        }
    }
    if !failures.is_empty() {
        return Err(Error::new(failures.join("\n")));
    }

    report::compare(&root, workspace, consumers, measurement.exclusions, &output)
}

/// Refuses a `-p`/`--package` in a consumer's runs that could select a package outside the consumer's workspace: Cargo runs such a package's own tests too, which would count as the consumer reaching this workspace's code. A bare name must be a member, and Cargo refuses one that matches two packages as ambiguous; a pattern is let through, since Cargo matches patterns only against workspace members; and a qualified specification, such as `app@0.5`, is refused, since it can select a non-member that shares a member's name.
pub(crate) fn check_selections(checkouts: &[Checkout<'_>]) -> Result<()> {
    for checkout in checkouts {
        let name = &checkout.repository.name;
        for run in checkout.repository.coverage_runs.iter().flatten() {
            let mut options = run.iter().take_while(|argument| *argument != "--");
            while let Some(argument) = options.next() {
                let spec = match argument.split_once('=') {
                    Some(("--package", spec)) => spec,
                    // Reading the metadata refuses a `-p` without a value, so this is only a fallback.
                    _ if argument == "-p" || argument == "--package" => match options.next() {
                        Some(spec) => spec.as_str(),
                        None => continue,
                    },
                    _ => continue,
                };
                if spec.contains(['*', '?', '[']) {
                    continue;
                }
                if spec.contains(['@', ':', '#', '/']) {
                    return Err(Error::new(format!(
                        "external repository {name:?} selects the package {spec:?} by a qualified specification, which can name a package outside its workspace that shares a member's name; select it by its bare name"
                    )));
                }
                if checkout.members.iter().any(|member| member == spec) {
                    continue;
                }
                if checkout.members.is_empty() {
                    return Err(Error::new(format!(
                        "external repository {name:?} selects the package {spec:?}, but its Cargo metadata lists no workspace members"
                    )));
                }
                let members: Vec<String> = checkout
                    .members
                    .iter()
                    .map(|member| format!("{member:?}"))
                    .collect();
                return Err(Error::new(format!(
                    "external repository {name:?} selects the package {spec:?}, which is not a member of its workspace, whose members are {}; Cargo would run that package's own tests, which would count as the consumer's",
                    members.join(", ")
                )));
            }
        }
    }
    Ok(())
}

fn jobs(measurement: &Measurement<'_>, output: &Path) -> Vec<Job> {
    let packages = measurement
        .packages
        .iter()
        .map(|package| package.name.as_str())
        .collect::<Vec<_>>()
        .join(",");
    let mut jobs = vec![Job {
        name: "workspace".to_owned(),
        directory: measurement.root.to_owned(),
        target_directory: None,
        runs: vec![WORKSPACE_ARGUMENTS.map(str::to_owned).to_vec()],
        output: output.join("workspace"),
    }];
    for checkout in measurement.checkouts {
        let output = output.join("consumers").join(&checkout.repository.name);
        let runs = checkout
            .repository
            .coverage_runs
            .clone()
            .unwrap_or_else(|| vec![DEFAULT_ARGUMENTS.map(str::to_owned).to_vec()])
            .into_iter()
            .map(|mut arguments| {
                // Every crate in the graph is instrumented, so that this workspace's generic and inline code counts wherever it is code-generated, even inside a dependency of the consumer's that the default wrapper would leave uninstrumented.
                let separator = separator(&arguments);
                arguments.splice(
                    separator..separator,
                    [
                        "--no-rustc-wrapper".to_owned(),
                        "--dep-coverage".to_owned(),
                        packages.clone(),
                    ],
                );
                arguments
            })
            .collect();
        jobs.push(Job {
            name: checkout.repository.name.clone(),
            directory: checkout.path.clone(),
            target_directory: Some(output.join("target")),
            runs,
            output,
        });
    }
    jobs
}

/// Where the arguments for the test binaries begin: at the first `--`, or at the end. The task's own flags go before it, so that `cargo llvm-cov` reads them.
fn separator(arguments: &[String]) -> usize {
    arguments
        .iter()
        .position(|argument| argument == "--")
        .unwrap_or(arguments.len())
}

/// The environment that would override a consumer's own target directory or profile files, and so let parallel runs remove or overwrite each other's profiles.
const SHARED_DIRECTORY_VARIABLES: [&str; 3] = [
    "CARGO_LLVM_COV_TARGET_DIR",
    "CARGO_LLVM_COV_BUILD_DIR",
    "LLVM_PROFILE_FILE",
];

fn canonical(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or(path.to_owned())
}

/// Run the jobs on up to `parallelism` threads, returning their results in order. Reports are read one at a time, since a consumer's, which holds every instrumented crate's functions, can be large.
fn run_jobs(
    jobs: &[Job],
    parallelism: usize,
    include: &(dyn Fn(&Path) -> bool + Sync),
) -> Vec<Result<Regions>> {
    let next = AtomicUsize::new(0);
    let reading = Mutex::new(());
    let results: Vec<OnceLock<Result<Regions>>> = jobs.iter().map(|_| OnceLock::new()).collect();
    std::thread::scope(|scope| {
        for _ in 0..parallelism.clamp(1, jobs.len()) {
            scope.spawn(|| {
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(job) = jobs.get(index) else {
                        break;
                    };
                    let _ = results[index].set(run_job(job, include, &reading));
                }
            });
        }
    });
    results
        .into_iter()
        .map(|result| result.into_inner().expect("every job runs"))
        .collect()
}

fn run_job(
    job: &Job,
    include: &(dyn Fn(&Path) -> bool + Sync),
    reading: &Mutex<()>,
) -> Result<Regions> {
    fs::create_dir_all(&job.output).map_err(|error| {
        Error::new(format!(
            "{}: failed to create {}: {error}",
            job.name,
            job.output.display()
        ))
    })?;
    // Every run appends to the log, which starts empty.
    let log_path = job.output.join("cargo.log");
    let _ = fs::remove_file(&log_path);
    // A report left by an earlier invocation would otherwise be read if its run wrote none, or stay in the reports directory if the entry no longer has its run.
    for entry in fs::read_dir(&job.output).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with("coverage-") && name.ends_with(".json") {
            let _ = fs::remove_file(entry.path());
        }
    }

    let mut regions = Regions::default();
    for (index, arguments) in job.runs.iter().enumerate() {
        let report = job.output.join(format!("coverage-{}.json", index + 1));
        let (stdout, stderr) = File::options()
            .create(true)
            .append(true)
            .open(&log_path)
            .and_then(|log| log.try_clone().map(|other| (log, other)))
            .map_err(|error| {
                Error::new(format!(
                    "{}: failed to open {}: {error}",
                    job.name,
                    log_path.display()
                ))
            })?;
        let separator = separator(arguments);
        let mut command = Command::new(cargo::executable());
        command
            .current_dir(&job.directory)
            .arg("llvm-cov")
            .args(&arguments[..separator])
            .arg("--json")
            .arg("--output-path")
            .arg(&report)
            .args(&arguments[separator..])
            .stdout(stdout)
            .stderr(stderr);
        if let Some(target_directory) = &job.target_directory {
            // Cargo's build directory defaults to the target directory, unless `build.build-dir` names a shared one.
            command
                .env("CARGO_TARGET_DIR", target_directory)
                .env("CARGO_BUILD_BUILD_DIR", target_directory);
            for variable in SHARED_DIRECTORY_VARIABLES {
                command.env_remove(variable);
            }
        }

        let description = format!("cargo llvm-cov {}", arguments.join(" "));
        eprintln!("{}: {description}", job.name);
        let started = Instant::now();
        let status = command.status().map_err(|error| {
            Error::new(format!(
                "{}: could not run {description} in {}: {error}",
                job.name,
                job.directory.display()
            ))
        })?;
        if !status.success() {
            let log = fs::read_to_string(&log_path).unwrap_or_default();
            let lines: Vec<_> = log.lines().collect();
            let tail = lines[lines.len().saturating_sub(LOG_TAIL_LINES)..].join("\n");
            return Err(Error::new(format!(
                "{}: {description} failed in {}: {status}; its output is in {}, ending:\n{tail}",
                job.name,
                job.directory.display(),
                log_path.display()
            )));
        }
        eprintln!(
            "{}: finished in {} s",
            job.name,
            started.elapsed().as_secs()
        );
        if !report.is_file() {
            return Err(Error::new(format!(
                "{}: {description} wrote no report to {}; a consumer's arguments must leave cargo llvm-cov to write its JSON report",
                job.name,
                report.display()
            )));
        }

        let _reading = reading.lock().unwrap_or_else(PoisonError::into_inner);
        regions.merge(report::read(&report, &job.directory, include)?);
    }
    Ok(regions)
}

#[cfg(test)]
#[path = "consumer_coverage/tests.rs"]
mod tests;
