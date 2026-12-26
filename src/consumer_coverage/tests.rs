// Released under the MIT License.
// Copyright, 2026, by Samuel Williams.

use super::{ConsumerCoverage, Measurement, check_selection, measure, package_name};
use crate::external::Checkout;
use crate::metadata::{ExternalRepository, Package};
use crate::test_support::{Environment, TemporaryDirectory};
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};

const SOURCE: &str = "fn used() {\n    one();\n}\n";

fn repository(name: &str, coverage_runs: Option<Vec<Vec<String>>>) -> ExternalRepository {
    ExternalRepository {
        repository: format!("https://github.com/socketry/{name}"),
        branch: "main".to_owned(),
        name: name.to_owned(),
        patch: Vec::new(),
        coverage: true,
        coverage_runs,
    }
}

/// A report of `used`'s body and its call, with the given counts, under the file names given.
fn report(files: &[&Path], filenames: &[&Path], body: u64, call: u64) -> Value {
    let files: Vec<_> = files.iter().map(|path| json!({"filename": path})).collect();
    let functions: Vec<_> = filenames
        .iter()
        .map(|filename| {
            json!({
                "name": "fixture::used",
                "filenames": [filename],
                "regions": [[1, 11, 3, 2, body, 0, 0, 0], [2, 5, 2, 11, call, 0, 0, 0]],
            })
        })
        .collect();
    json!({"data": [{"files": files, "functions": functions}]})
}

/// A workspace, two consumer checkouts beside it, and the fake Cargo's fixtures for each.
struct Fixture {
    directory: TemporaryDirectory,
    _environment: Environment,
    root: PathBuf,
    target: PathBuf,
    log: PathBuf,
    target_log: PathBuf,
    package: Package,
}

impl Fixture {
    fn new() -> Self {
        let directory = TemporaryDirectory::new();
        let base = fs::canonicalize(directory.path()).expect("canonical fixture directory");
        let root = base.join("workspace");
        fs::create_dir_all(root.join("src")).expect("create the workspace's src");
        fs::write(root.join("src/lib.rs"), SOURCE).expect("write lib.rs");
        for name in ["alpha", "beta"] {
            fs::create_dir_all(base.join(name)).expect("create a checkout");
        }

        let environment = Environment::new();
        let bin = base.join("bin");
        fs::create_dir_all(&bin).expect("create the fake command directory");
        environment.set("CARGO", crate::test_support::install_fake_cargo(&bin));
        let log = base.join("cargo.log");
        let target_log = base.join("target.log");
        environment.set("BAKE_TEST_CARGO_LOG", &log);
        environment.set("BAKE_TEST_TARGET_LOG", &target_log);
        environment.set("BAKE_TEST_FIXTURES", base.join("fixtures"));
        environment.remove("BAKE_TEST_FAIL_ON");
        environment.remove("CARGO_TARGET_DIR");
        environment.remove("CARGO_BUILD_BUILD_DIR");
        // A shared cargo-llvm-cov target directory, which consumers' runs must not inherit.
        environment.set("CARGO_LLVM_COV_TARGET_DIR", base.join("shared"));
        environment.set("LLVM_PROFILE_FILE", base.join("shared/%p.profraw"));

        let fixture = Self {
            target: root.join("target"),
            package: Package {
                package_identifier: "library-id".to_owned(),
                name: "library".to_owned(),
                version: "0.1.0".to_owned(),
                manifest_path: root.join("Cargo.toml"),
            },
            directory,
            _environment: environment,
            root,
            log,
            target_log,
        };
        let lib = fixture.root.join("src/lib.rs");
        fixture.fixture(
            "workspace",
            "coverage.json",
            &report(&[&lib], &[&lib], 1, 1).to_string(),
        );
        fixture.fixture(
            "alpha",
            "coverage.json",
            &report(
                &[],
                &[
                    &lib,
                    Path::new("/elsewhere/src/lib.rs"),
                    &fixture.root.join("external/dependency/src/lib.rs"),
                    &fixture.target.join("debug/build/generated.rs"),
                ],
                1,
                0,
            )
            .to_string(),
        );
        fixture.fixture(
            "beta",
            "coverage.json",
            &report(&[], &[&lib], 0, 0).to_string(),
        );
        fixture
    }

    fn base(&self) -> PathBuf {
        fs::canonicalize(self.directory.path()).expect("canonical fixture directory")
    }

    fn fixture(&self, name: &str, file: &str, contents: &str) {
        let directory = self.base().join("fixtures").join(name);
        fs::create_dir_all(&directory).expect("create a fixture directory");
        fs::write(directory.join(file), contents).expect("write a fixture");
    }

    fn measure(
        &self,
        repositories: &[ExternalRepository],
        parallelism: usize,
    ) -> bake::Result<super::ConsumerCoverage> {
        let checkouts: Vec<_> = repositories
            .iter()
            .map(|repository| Checkout {
                repository,
                path: self.base().join(&repository.name),
                patched: vec![self.package.name.clone()],
            })
            .collect();
        measure(
            &Measurement {
                root: &self.root,
                target_directory: &self.target,
                packages: std::slice::from_ref(&self.package),
                checkouts: &checkouts,
                exclusions: &[],
            },
            parallelism,
        )
    }
}

fn runs(runs: &[&[&str]]) -> Option<Vec<Vec<String>>> {
    Some(
        runs.iter()
            .map(|run| run.iter().map(|argument| (*argument).to_owned()).collect())
            .collect(),
    )
}

#[cfg(unix)]
#[test]
fn runs_each_workspace_in_its_own_target_directory_and_compares_them() {
    let fixture = Fixture::new();
    let repositories = [
        repository("alpha", None),
        repository(
            "beta",
            runs(&[&["--lib"], &["--tests", "--", "--test-threads=1"]]),
        ),
    ];
    let coverage = fixture
        .measure(&repositories, 2)
        .expect("the measurement succeeds");
    let json = serde_json::to_value(&coverage).expect("the result serializes");
    assert_eq!(json["library_regions"], 2);
    assert_eq!(json["covered_regions"], 2);
    assert_eq!(json["reached_regions"], 1);
    assert_eq!(
        json["consumers"],
        json!([
            {"name": "alpha", "built_regions": 2, "reached_regions": 1},
            {"name": "beta", "built_regions": 2, "reached_regions": 0},
        ])
    );
    assert_eq!(
        json["unreached"][0]["spans"],
        json!([{"start": [2, 5], "end": [2, 11]}])
    );

    let output = fixture.target.join("consumer-coverage");
    assert_eq!(json["reports"], json!(output));
    assert!(ConsumerCoverage::default().reports.is_none());
    let calls = fs::read_to_string(&fixture.log).expect("read the Cargo calls");
    let mut calls: Vec<_> = calls.lines().collect();
    calls.sort_unstable();
    let report = |name: &str| output.join(name).display().to_string();
    assert_eq!(
        calls,
        [
            format!(
                "llvm-cov --lib --no-rustc-wrapper --dep-coverage library --json --output-path {}",
                report("consumers/beta/coverage-1.json")
            ),
            format!(
                "llvm-cov --tests --no-rustc-wrapper --dep-coverage library --json --output-path {} -- --test-threads=1",
                report("consumers/beta/coverage-2.json")
            ),
            format!(
                "llvm-cov --workspace --all-targets --all-features --no-rustc-wrapper --dep-coverage library --json --output-path {}",
                report("consumers/alpha/coverage-1.json")
            ),
            format!(
                "llvm-cov --workspace --locked --all-targets --all-features --json --output-path {}",
                report("workspace/coverage-1.json")
            ),
        ]
    );
    let targets = fs::read_to_string(&fixture.target_log).expect("read the target directories");
    let mut targets: Vec<_> = targets.lines().collect();
    targets.sort_unstable();
    let shared = fixture.base().join("shared").display().to_string();
    let consumer = |name: &str| {
        let target = report(&format!("consumers/{name}/target"));
        format!("{name} {target} {target} none")
    };
    assert_eq!(
        targets,
        [
            consumer("alpha"),
            consumer("beta"),
            consumer("beta"),
            format!("workspace none none {shared}"),
        ]
    );
    assert!(output.join("consumers/alpha/cargo.log").is_file());

    // One job at a time gives the same result, and a rerun starts each log afresh.
    let again = fixture
        .measure(&repositories, 0)
        .expect("the measurement succeeds again");
    assert_eq!(
        serde_json::to_value(&again).expect("the result serializes"),
        json
    );
}

#[cfg(unix)]
#[test]
fn reports_every_failed_run_with_its_log() {
    let fixture = Fixture::new();
    fixture.fixture("workspace", "fail", "");
    fixture.fixture("beta", "fail", "");
    let error = fixture
        .measure(&[repository("alpha", None), repository("beta", None)], 3)
        .expect_err("failed runs fail the measurement")
        .to_string();
    let workspace = error
        .find(
            "workspace: cargo llvm-cov --workspace --locked --all-targets --all-features failed in",
        )
        .expect("the workspace's failure is reported");
    let beta = error
        .find("beta: cargo llvm-cov --workspace --all-targets --all-features --no-rustc-wrapper --dep-coverage library failed in")
        .expect("beta's failure is reported");
    assert!(workspace < beta, "{error}");
    assert!(!error.contains("alpha"), "{error}");
    assert!(
        error.contains("fake llvm-cov failure in workspace"),
        "{error}"
    );
    assert!(error.contains("fake llvm-cov failure in beta"), "{error}");
    assert!(
        error.contains(&format!(
            "its output is in {}",
            fixture
                .target
                .join("consumer-coverage/consumers/beta/cargo.log")
                .display()
        )),
        "{error}"
    );
}

#[cfg(unix)]
#[test]
fn reports_runs_it_cannot_start_or_read() {
    let fixture = Fixture::new();
    let output = fixture.target.join("consumer-coverage");
    let measure = |repositories: &[ExternalRepository]| {
        fixture
            .measure(repositories, 1)
            .expect_err("the measurement should fail")
            .to_string()
    };

    fs::create_dir_all(&fixture.target).expect("create the target directory");
    fs::write(&output, "").expect("block the output directory");
    assert!(measure(&[]).contains("failed to create the consumer coverage directory"));
    fs::remove_file(&output).expect("unblock the output directory");

    fs::create_dir_all(&output).expect("create the output directory");
    fs::write(output.join("consumers"), "").expect("block the consumers' directory");
    assert!(measure(&[repository("alpha", None)]).contains("alpha: failed to create"));
    fs::remove_file(output.join("consumers")).expect("unblock the consumers' directory");

    fs::remove_file(output.join("workspace/cargo.log")).expect("remove the workspace's log");
    fs::create_dir_all(output.join("workspace/cargo.log")).expect("block the workspace's log");
    assert!(measure(&[]).contains("workspace: failed to open"));
    fs::remove_dir(output.join("workspace/cargo.log")).expect("unblock the workspace's log");

    fs::remove_dir(fixture.base().join("alpha")).expect("remove alpha's checkout");
    assert!(measure(&[repository("alpha", None)]).contains("alpha: could not run cargo llvm-cov"));

    fs::create_dir_all(fixture.base().join("alpha")).expect("restore alpha's checkout");
    fs::create_dir_all(output.join("consumers/alpha")).expect("create alpha's output");
    fs::write(output.join("consumers/alpha/coverage-1.json"), "{}").expect("leave a stale report");
    fs::write(output.join("consumers/alpha/coverage-7.json"), "{}")
        .expect("leave a removed run's report");
    fs::write(output.join("consumers/alpha/notes.json"), "{}").expect("leave another file");
    fixture.fixture("alpha", "no-report", "");
    assert!(
        measure(&[repository("alpha", None)])
            .contains("alpha: cargo llvm-cov --workspace --all-targets --all-features --no-rustc-wrapper --dep-coverage library wrote no report to")
    );
    assert!(!output.join("consumers/alpha/coverage-7.json").exists());
    assert!(output.join("consumers/alpha/notes.json").exists());

    fixture.fixture("workspace", "coverage.json", "{}");
    assert!(measure(&[]).contains("invalid cargo-llvm-cov JSON report"));
}

#[test]
fn reads_the_package_name_of_a_package_id_specification() {
    for (spec, name) in [
        ("library", "library"),
        ("library@0.4.1", "library"),
        ("https://github.com/socketry/library", "library"),
        ("https://github.com/socketry/library/#0.4.1", "library"),
        ("https://github.com/socketry/tools#library@0.4.1", "library"),
        ("path+file:///home/user/library", "library"),
        (
            "registry+https://github.com/rust-lang/crates.io-index#library",
            "library",
        ),
    ] {
        assert_eq!(package_name(spec), name, "{spec}");
    }
}

#[test]
fn refuses_selecting_a_patched_package_in_a_consumer() {
    let check = |run: &[&str]| {
        let repository = repository("alpha", runs(&[&["--lib"], run]));
        check_selection(&Checkout {
            repository: &repository,
            path: PathBuf::from("alpha"),
            patched: vec!["library".to_owned(), "runtime".to_owned()],
        })
        .map_err(|error| error.to_string())
    };
    assert_eq!(
        check(&["-p", "app", "--package=tools@1.0", "--", "-p", "library"]),
        Ok(())
    );
    assert_eq!(check(&["-p"]), Ok(()));
    for run in [
        &["-p", "library"][..],
        &["--package", "app", "--package=runtime@0.8.0"],
        &["--package", "https://github.com/socketry/library#0.4.1"],
    ] {
        let error = check(run).expect_err("a patched package");
        assert!(
            error.starts_with("external repository \"alpha\" selects the package \"")
                && error.ends_with("which is patched into it, so its own tests would count as the consumer's; select the consumer's own packages"),
            "{error}"
        );
    }
    assert!(check(&["--package=lib*"]).expect_err("a pattern").contains(
        "selects the package pattern \"lib*\", which could match a package patched into it"
    ));
}

#[cfg(unix)]
#[test]
fn refuses_a_patched_package_before_running_anything() {
    let fixture = Fixture::new();
    let error = fixture
        .measure(&[repository("alpha", runs(&[&["-p", "library"]]))], 1)
        .expect_err("alpha selects the library")
        .to_string();
    assert!(error.contains("selects the package \"library\""), "{error}");
    assert!(!fixture.target.join("consumer-coverage").exists());
}
