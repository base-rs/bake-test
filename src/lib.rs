// Released under the MIT License.
// Copyright, 2026, by Samuel Williams.

//! Shared test tasks for Rust projects using Bake.
//!
//! The crate provides `test`, `test:coverage`, `test:external`, `test:external:list`, and `test:coverage:consumers`. Each test task calls the optional project task `test:before` before running Cargo tests.
mod cargo;
mod consumer_coverage;
mod coverage;
mod exclusions;
mod external;
mod manifest;
mod metadata;
#[cfg(test)]
#[path = "tests/support.rs"]
mod test_support;

use bake::{Context, Error, Result, Value};

fn run_before_test_hook(context: &mut Context) -> Result<()> {
    context.call_if_registered("test:before", &[])?;
    Ok(())
}

/// Run the current Cargo workspace tests with the lockfile enforced.
#[bake::task(name = "test")]
fn run(
    context: &mut Context,
    #[bake(named, default = false, help = "Also test examples and benchmarks.")] all_targets: bool,
) -> Result<String> {
    run_before_test_hook(context)?;

    let mut arguments = vec![
        "test".to_owned(),
        "--workspace".to_owned(),
        "--locked".to_owned(),
    ];
    if all_targets {
        arguments.push("--all-targets".to_owned());
    }

    cargo::run(context, &arguments)?;
    Ok("Cargo workspace tests passed".to_owned())
}

/// Run workspace tests and require complete source-region coverage.
///
/// Documentation tests run through Cargo because `cargo-llvm-cov` does not
/// currently support stable doctest coverage; they are skipped when the
/// selected workspace packages have no `lib`, `rlib`, or `proc-macro` target to
/// test. The remaining test targets run under `cargo-llvm-cov`; source regions
/// inside `unreachable!()` calls, and files that workspace packages list with a
/// reason under `package.metadata.bake.test.coverage.exclude`, are excluded
/// from the coverage gate. The result always lists each excluded file and its
/// size. With `--nextest true`, the test targets run under `cargo llvm-cov
/// nextest` instead, which runs test binaries in parallel; the project's
/// `.config/nextest.toml` and `NEXTEST_PROFILE` select its profile.
#[bake::task(name = "test:coverage")]
fn run_coverage(
    context: &mut Context,
    #[bake(named, default = false, help = "Test every feature together.")] all_features: bool,
    #[bake(help = "Repeat to select features.")] features: Vec<String>,
    #[bake(help = "Limit coverage to one workspace package.")] package: Option<String>,
    #[bake(named, default = false, help = "Also include examples and benchmarks.")]
    all_targets: bool,
    #[bake(
        named,
        default = false,
        help = "Run the tests with cargo-nextest, one process per test."
    )]
    nextest: bool,
) -> Result<String> {
    if all_features && !features.is_empty() {
        return Err(Error::new(
            "choose either --all-features true or one or more --features values",
        ));
    }

    let metadata = metadata::read_metadata(context)?;
    let exclusions = exclusions::parse(&metadata)?;
    run_before_test_hook(context)?;

    // `cargo test --doc` fails when the selection has no library, as in a workspace of binaries.
    if !metadata::can_skip_documentation_tests(&metadata, package.as_deref()) {
        let mut doc_arguments = vec!["test".to_owned()];
        append_package_arguments(&mut doc_arguments, package.as_deref());
        doc_arguments.extend(["--locked".to_owned(), "--doc".to_owned()]);
        append_feature_arguments(&mut doc_arguments, all_features, &features);
        cargo::run(context, &doc_arguments)?;
    }

    let report = coverage::CoverageReport::new()?;
    let mut coverage_arguments = vec!["llvm-cov".to_owned()];
    if nextest {
        coverage_arguments.push("nextest".to_owned());
    }
    append_package_arguments(&mut coverage_arguments, package.as_deref());
    coverage_arguments.push("--locked".to_owned());
    if all_targets {
        coverage_arguments.push("--all-targets".to_owned());
    }
    append_feature_arguments(&mut coverage_arguments, all_features, &features);
    cargo::run_with_output_path(context, &coverage_arguments, report.path())?;

    let summary = report.read(context.root(), &exclusions)?;
    if !summary.is_complete() {
        return Err(Error::new(summary.failure_message()));
    }

    Ok(summary.success_message())
}

fn append_feature_arguments(arguments: &mut Vec<String>, all_features: bool, features: &[String]) {
    if all_features {
        arguments.push("--all-features".to_owned());
    } else if !features.is_empty() {
        arguments.push("--features".to_owned());
        arguments.push(features.join(","));
    }
}

fn append_package_arguments(arguments: &mut Vec<String>, package: Option<&str>) {
    if let Some(package) = package {
        arguments.push("--package".to_owned());
        arguments.push(package.to_owned());
    } else {
        arguments.push("--workspace".to_owned());
    }
}

/// List the checkout names of the configured downstream repositories, as a JSON array.
///
/// A repository's checkout name is its `name` in the metadata, or else the last segment of its repository URL; it is also its directory under `external/`, and `test:external --name` selects the repository by it. The names are sorted. The result's text form is the array as compact JSON on one line, such as `["alpha","beta"]`, or `[]` when no repositories are configured, so that a CI step can write it to `$GITHUB_OUTPUT` and expand a matrix from it with `fromJSON`. The task writes nothing else to stdout and does not call the `test:before` hook.
#[bake::task(name = "test:external:list", text)]
fn list_external(context: &mut Context) -> Result<Value> {
    let workspace = metadata::read_workspace(context)?;
    // `Value`'s `Display` is compact JSON, which is the text form.
    Ok(Value::Array(
        workspace
            .external_repositories
            .into_iter()
            .map(|repository| Value::String(repository.name))
            .collect(),
    ))
}

/// Test configured downstream repositories against this workspace's local packages.
///
/// With `--name`, only the repository with that checkout name is tested, as `test:external:list` lists it; a name that is not configured fails before any checkout. Without it, every configured repository is tested in turn.
#[bake::task(name = "test:external")]
fn run_external(
    context: &mut Context,
    #[bake(named, default = false, help = "Also test examples and benchmarks.")] all_targets: bool,
    #[bake(
        help = "Test only the repository with this checkout name, as test:external:list lists it."
    )]
    name: Option<String>,
) -> Result<String> {
    let workspace = metadata::read_workspace(context)?;
    let repositories = external::select(workspace.external_repositories.clone(), name.as_deref())?;
    if repositories.is_empty() {
        return Ok("No downstream repositories are configured for external tests".to_owned());
    }
    if workspace.packages.is_empty() {
        return Err(Error::new(
            "the current workspace has no crates.io packages to patch into downstream tests",
        ));
    }

    let selected: Vec<_> = repositories.iter().collect();
    let checkouts = external::prepare(context, &workspace, &selected)?;

    run_before_test_hook(context)?;

    for checkout in &checkouts {
        let mut arguments = vec!["test".to_owned(), "--workspace".to_owned()];
        if all_targets {
            arguments.push("--all-targets".to_owned());
        }
        external::run_cargo(&checkout.path, &arguments)?;
    }

    let repository_count = checkouts.len();
    let repository_label = if repository_count == 1 {
        "repository"
    } else {
        "repositories"
    };
    Ok(format!(
        "External tests passed for {repository_count} downstream {repository_label}"
    ))
}

/// Measure which of this workspace's source regions its own tests cover but no downstream repository's tests reach.
///
/// The task runs this workspace's tests under `cargo llvm-cov` with every target and feature, and each configured downstream repository's tests, its consumers, under `cargo llvm-cov --no-rustc-wrapper --dep-coverage` with this workspace's packages patched in, as `test:external` patches them. It then compares their regions exactly, by source span, among the files this workspace's own report measures, and reports the regions consumers' builds contain that no consumer's tests reach, those no consumer build contains at all, and how many regions each consumer reaches. The runs go in parallel, at most `--jobs` at once; each keeps its log and JSON report under the workspace's target directory, in `consumer-coverage/`. A repository's entry chooses its runs' Cargo arguments with `arguments`, names other checkouts to patch in with `patch`, and is left out with `coverage = false`. The task reports and does not gate: it fails only when a run fails.
#[bake::task(name = "test:coverage:consumers", text)]
fn run_consumer_coverage(
    context: &mut Context,
    #[bake(help = "Run at most this many coverage runs at once; defaults to the number of CPUs.")]
    jobs: Option<usize>,
) -> Result<consumer_coverage::ConsumerCoverage> {
    if jobs == Some(0) {
        return Err(Error::new("--jobs must be at least 1"));
    }
    let metadata = metadata::read_metadata(context)?;
    let workspace = metadata::parse_workspace(&metadata)?;
    let (consumers, left_out): (Vec<_>, Vec<_>) = workspace
        .external_repositories
        .iter()
        .partition(|repository| repository.coverage);
    let left_out: Vec<_> = left_out
        .into_iter()
        .map(|repository| repository.name.clone())
        .collect();
    if consumers.is_empty() {
        return Ok(consumer_coverage::ConsumerCoverage {
            left_out,
            ..Default::default()
        });
    }
    if workspace.packages.is_empty() {
        return Err(Error::new(
            "the current workspace has no crates.io packages to patch into downstream coverage runs",
        ));
    }
    let exclusions = exclusions::parse(&metadata)?;
    let target_directory = metadata::target_directory(&metadata)?;

    let checkouts = external::prepare(context, &workspace, &consumers)?;
    consumer_coverage::check_selections(&checkouts)?;
    run_before_test_hook(context)?;

    let parallelism = jobs.unwrap_or_else(|| {
        std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get)
    });
    let mut coverage = consumer_coverage::measure(
        &consumer_coverage::Measurement {
            root: context.root(),
            target_directory: &target_directory,
            packages: &workspace.packages,
            checkouts: &checkouts,
            exclusions: &exclusions,
        },
        parallelism,
    )?;
    coverage.left_out = left_out;
    Ok(coverage)
}

#[cfg(test)]
#[path = "tests/tasks.rs"]
mod tests;
