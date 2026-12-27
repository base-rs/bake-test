// Released under the MIT License.
// Copyright, 2026, by Samuel Williams.

use super::{list_external, run as run_task, run_consumer_coverage, run_coverage, run_external};
use crate::metadata::Package;
use crate::test_support::{Environment, TemporaryDirectory};
use bake::{Context, Error, Registry, Task, Value};
use serde_json::{Value as JsonValue, json};
use std::fs;
use std::path::Path;

/// A `test:before` hook that records that it ran.
fn hook_succeeds() -> Task {
    Task::new("test:before", "", Vec::new(), |context, _| {
        fs::write(context.root().join("before-called"), "yes")?;
        Ok(Value::Null.into())
    })
}

/// A `test:before` hook that fails.
fn hook_fails() -> Task {
    Task::new("test:before", "", Vec::new(), |_, _| {
        Err(Error::new("pre-test hook failed"))
    })
}

fn context(root: &Path) -> Context {
    Registry::new().context(root)
}

fn context_with_hook(root: &Path, hook: fn() -> Task) -> Context {
    let mut registry = Registry::new();
    registry.register(hook()).expect("register the test hook");
    registry.context(root)
}

#[cfg(unix)]
fn prepare_cargo(
    environment: &Environment,
    root: &Path,
    workspace_metadata: &JsonValue,
    downstream_metadata: &JsonValue,
) -> std::path::PathBuf {
    let cargo = crate::test_support::install_fake_cargo(root);
    let log = root.join("cargo.log");
    let workspace_metadata_path = root.join("workspace-metadata.json");
    let downstream_metadata_path = root.join("downstream-metadata.json");
    fs::write(&log, "").expect("create fake Cargo log");
    fs::write(&workspace_metadata_path, workspace_metadata.to_string())
        .expect("write workspace metadata fixture");
    fs::write(&downstream_metadata_path, downstream_metadata.to_string())
        .expect("write downstream metadata fixture");
    environment.set("CARGO", cargo);
    environment.set("BAKE_TEST_CARGO_LOG", &log);
    environment.set("BAKE_TEST_WORKSPACE_METADATA", &workspace_metadata_path);
    environment.set("BAKE_TEST_DOWNSTREAM_METADATA", &downstream_metadata_path);
    environment.set("BAKE_TEST_METADATA_EXIT", "0");
    environment.remove("BAKE_TEST_FAIL_ON");
    write_coverage_fixture(environment, root, "fn covered() {}\n", &[(1, 1)]);
    log
}

fn write_coverage_fixture(
    environment: &Environment,
    root: &Path,
    source: &str,
    line_data: &[(usize, u64)],
) {
    let source_path = root.join("src/coverage.rs");
    fs::create_dir_all(source_path.parent().expect("source parent"))
        .expect("create coverage source directory");
    fs::write(&source_path, source).expect("write coverage source");

    let report_path = root.join("coverage.json");
    let regions = line_data
        .iter()
        .map(|(number, count)| {
            let line = source
                .lines()
                .nth(number - 1)
                .expect("coverage source line");
            json!([number, 1, number, line.len() + 1, count, 0, 0, 0])
        })
        .collect::<Vec<_>>();
    let report = json!({
        "data": [{
            "files": [{
                "filename": source_path,
            }],
            "functions": [{
                "name": "fixture",
                "filenames": [source_path],
                "regions": regions,
            }],
        }]
    });
    fs::write(&report_path, report.to_string()).expect("write fake coverage report");
    environment.set("BAKE_TEST_COVERAGE_REPORT", report_path);
}

fn workspace_metadata(
    root: &Path,
    external: Vec<JsonValue>,
    packages: Vec<JsonValue>,
) -> JsonValue {
    json!({
        "workspace_root": root,
        "target_directory": root.join("target"),
        "workspace_members": packages.iter().filter_map(|package| package["id"].as_str().map(str::to_owned)).collect::<Vec<_>>(),
        "packages": packages,
        "metadata": {"bake": {"test": {"external": external}}}
    })
}

/// A workspace package with a library target, so the coverage task runs documentation tests.
fn library_package(root: &Path) -> JsonValue {
    json!({
        "id": "library",
        "name": "library",
        "manifest_path": root.join("Cargo.toml"),
        "targets": [{"kind": ["lib"]}],
    })
}

fn local_package(root: &Path) -> (Package, JsonValue) {
    let manifest_path = root.join("local/Cargo.toml");
    fs::create_dir_all(manifest_path.parent().unwrap()).expect("create local package directory");
    fs::write(
        &manifest_path,
        "[package]\nname = \"local\"\nversion = \"0.1.0\"\n",
    )
    .expect("write local package manifest");

    let package = Package {
        package_identifier: "path+file:///workspace/local#local@0.1.0".to_owned(),
        name: "local".to_owned(),
        version: "0.1.0".to_owned(),
        manifest_path,
    };
    let metadata = json!({
        "id": package.package_identifier,
        "name": package.name,
        "version": package.version,
        "manifest_path": package.manifest_path,
    });
    (package, metadata)
}

fn downstream_metadata(package: &Package) -> JsonValue {
    json!({
        "packages": [{
            "id": package.package_identifier,
            "name": package.name,
        }],
        "resolve": {"nodes": [{"deps": [{"pkg": package.package_identifier}]}]}
    })
}

#[cfg(unix)]
#[test]
fn runs_workspace_tests_with_optional_targets_and_hook() {
    let temporary_directory = TemporaryDirectory::new();
    let environment = Environment::new();
    let log = prepare_cargo(
        &environment,
        temporary_directory.path(),
        &json!({}),
        &json!({}),
    );
    let mut context = context_with_hook(temporary_directory.path(), hook_succeeds);

    assert_eq!(
        run_task(&mut context, false).expect("run workspace tests"),
        "Cargo workspace tests passed"
    );
    assert!(temporary_directory.path().join("before-called").exists());
    let calls = fs::read_to_string(&log).expect("read fake Cargo calls");
    assert!(calls.contains("test --workspace --locked\n"));
    assert!(!calls.contains("--all-targets"));

    fs::write(&log, "").expect("clear fake Cargo log");
    assert_eq!(
        run_task(&mut context, true).expect("run all targets"),
        "Cargo workspace tests passed"
    );
    assert!(
        fs::read_to_string(log)
            .expect("read all-targets Cargo call")
            .contains("test --workspace --locked --all-targets")
    );
}

#[cfg(unix)]
#[test]
fn propagates_test_hook_and_cargo_failures() {
    let temporary_directory = TemporaryDirectory::new();
    let environment = Environment::new();
    let log = prepare_cargo(
        &environment,
        temporary_directory.path(),
        &workspace_metadata(temporary_directory.path(), vec![], vec![]),
        &json!({}),
    );
    let mut hook_context = context_with_hook(temporary_directory.path(), hook_fails);
    assert!(
        run_task(&mut hook_context, false)
            .expect_err("hook failure should stop tests")
            .to_string()
            .contains("pre-test hook failed")
    );
    assert!(fs::read_to_string(&log).expect("read Cargo log").is_empty());

    let mut coverage_hook_context = context_with_hook(temporary_directory.path(), hook_fails);
    assert!(
        run_coverage(
            &mut coverage_hook_context,
            false,
            vec![],
            None,
            false,
            false
        )
        .expect_err("coverage task hook failure should propagate")
        .to_string()
        .contains("pre-test hook failed")
    );

    let mut context = context(temporary_directory.path());
    environment.set("BAKE_TEST_FAIL_ON", "test");
    assert!(
        run_task(&mut context, false)
            .expect_err("Cargo failure should propagate")
            .to_string()
            .contains("cargo test --workspace --locked failed")
    );
}

#[cfg(unix)]
#[test]
fn runs_coverage_with_package_feature_and_target_options() {
    let temporary_directory = TemporaryDirectory::new();
    let environment = Environment::new();
    let log = prepare_cargo(
        &environment,
        temporary_directory.path(),
        &workspace_metadata(
            temporary_directory.path(),
            vec![],
            vec![library_package(temporary_directory.path())],
        ),
        &json!({}),
    );
    let mut context = context(temporary_directory.path());

    assert!(
        run_coverage(&mut context, false, vec![], None, false, false)
            .expect("run default coverage task")
            .starts_with("Region coverage passed: 1/1 measured source regions")
    );
    let calls = fs::read_to_string(&log).expect("read default coverage commands");
    assert!(calls.contains("test --workspace --locked --doc\n"));
    assert!(calls.contains("llvm-cov --workspace --locked --json --output-path "));
    assert!(!calls.contains("--features"));

    fs::write(&log, "").expect("clear fake Cargo log");
    run_coverage(
        &mut context,
        true,
        vec![],
        Some("library".to_owned()),
        true,
        false,
    )
    .expect("run all-features package coverage");
    let calls = fs::read_to_string(&log).expect("read all-features coverage commands");
    assert!(calls.contains("test --package library --locked --doc --all-features\n"));
    assert!(calls.contains(
        "llvm-cov --package library --locked --all-targets --all-features --json --output-path "
    ));

    fs::write(&log, "").expect("clear fake Cargo log");
    run_coverage(
        &mut context,
        false,
        vec!["first".to_owned(), "second".to_owned()],
        None,
        false,
        false,
    )
    .expect("run selected feature coverage");
    let calls = fs::read_to_string(&log).expect("read feature coverage commands");
    assert!(calls.contains("--features first,second"));

    fs::write(&log, "").expect("clear fake Cargo log");
    run_coverage(&mut context, false, vec![], None, true, true).expect("run nextest coverage");
    let calls = fs::read_to_string(log).expect("read nextest coverage commands");
    assert!(calls.contains("test --workspace --locked --doc\n"));
    assert!(
        calls.contains("llvm-cov nextest --workspace --locked --all-targets --json --output-path ")
    );
}

#[cfg(unix)]
#[test]
fn skips_documentation_tests_without_a_library_target() {
    let temporary_directory = TemporaryDirectory::new();
    let root = temporary_directory.path();
    let binary = json!({
        "id": "tool",
        "name": "tool",
        "manifest_path": root.join("tool/Cargo.toml"),
        "targets": [{"kind": ["bin"]}],
    });
    let environment = Environment::new();
    let log = prepare_cargo(
        &environment,
        root,
        &workspace_metadata(root, vec![], vec![binary.clone()]),
        &json!({}),
    );
    let mut context = context(root);

    run_coverage(&mut context, false, vec![], None, false, false)
        .expect("run binary-only workspace coverage");
    let calls = fs::read_to_string(&log).expect("read binary-only coverage commands");
    assert!(!calls.contains("--doc"));
    assert!(calls.contains("llvm-cov --workspace --locked --json --output-path "));

    fs::write(
        root.join("workspace-metadata.json"),
        workspace_metadata(root, vec![], vec![binary, library_package(root)]).to_string(),
    )
    .expect("add a library to the workspace metadata fixture");
    fs::write(&log, "").expect("clear fake Cargo log");
    run_coverage(
        &mut context,
        false,
        vec![],
        Some("tool".to_owned()),
        false,
        false,
    )
    .expect("run binary package coverage");
    let calls = fs::read_to_string(&log).expect("read binary package coverage commands");
    assert!(!calls.contains("--doc"));
    assert!(calls.contains("llvm-cov --package tool --locked --json --output-path "));

    fs::write(&log, "").expect("clear fake Cargo log");
    run_coverage(&mut context, false, vec![], None, false, false)
        .expect("run mixed workspace coverage");
    let calls = fs::read_to_string(&log).expect("read mixed workspace coverage commands");
    assert!(calls.contains("test --workspace --locked --doc\n"));
}

#[cfg(unix)]
#[test]
fn coverage_excludes_unreachable_regions_and_rejects_uncovered_live_regions() {
    let temporary_directory = TemporaryDirectory::new();
    let environment = Environment::new();
    let log = prepare_cargo(
        &environment,
        temporary_directory.path(),
        &workspace_metadata(temporary_directory.path(), vec![], vec![]),
        &json!({}),
    );
    let source = "fn covered() {}\nunreachable!(\"Only JSX events can be mismatched here\")\n";
    write_coverage_fixture(
        &environment,
        temporary_directory.path(),
        source,
        &[(1, 1), (2, 0)],
    );
    let mut context = context(temporary_directory.path());

    let success = run_coverage(&mut context, false, vec![], None, false, false)
        .expect("unreachable line is excluded");
    assert!(success.contains("1/1 measured source regions"));
    assert!(success.contains("1 unreachable regions"));

    write_coverage_fixture(
        &environment,
        temporary_directory.path(),
        "fn covered() {}\nfn uncovered() {}\n",
        &[(1, 1), (2, 0)],
    );
    assert!(
        run_coverage(&mut context, false, vec![], None, false, false)
            .expect_err("uncovered live line should fail")
            .to_string()
            .contains("1 source regions remain uncovered")
    );
    assert!(
        !fs::read_to_string(log)
            .expect("read fake Cargo calls")
            .is_empty()
    );
}

#[cfg(unix)]
#[test]
fn rejects_conflicting_coverage_options_and_reports_command_failures() {
    let temporary_directory = TemporaryDirectory::new();
    let environment = Environment::new();
    let log = prepare_cargo(
        &environment,
        temporary_directory.path(),
        &workspace_metadata(
            temporary_directory.path(),
            vec![],
            vec![library_package(temporary_directory.path())],
        ),
        &json!({}),
    );
    let mut context = context(temporary_directory.path());

    assert!(
        run_coverage(
            &mut context,
            true,
            vec!["feature".to_owned()],
            None,
            false,
            false
        )
        .expect_err("conflicting feature flags should fail")
        .to_string()
        .contains("choose either --all-features")
    );
    assert!(fs::read_to_string(&log).expect("read Cargo log").is_empty());

    environment.set("BAKE_TEST_FAIL_ON", "test");
    assert!(
        run_coverage(&mut context, false, vec![], None, false, false)
            .expect_err("documentation test failure should propagate")
            .to_string()
            .contains("cargo test --workspace --locked --doc failed")
    );

    environment.set("BAKE_TEST_FAIL_ON", "llvm-cov");
    assert!(
        run_coverage(&mut context, false, vec![], None, false, false)
            .expect_err("coverage command failure should propagate")
            .to_string()
            .contains("cargo llvm-cov --workspace")
    );

    environment.remove("BAKE_TEST_FAIL_ON");
    environment.set("BAKE_TEST_METADATA_EXIT", "3");
    assert!(
        run_coverage(&mut context, false, vec![], None, false, false)
            .expect_err("Cargo metadata failure should propagate")
            .to_string()
            .contains("cargo metadata failed")
    );
    environment.set("BAKE_TEST_METADATA_EXIT", "0");

    let invalid_report = temporary_directory.path().join("invalid-coverage.json");
    fs::write(&invalid_report, "not JSON").expect("write invalid coverage report");
    environment.set("BAKE_TEST_COVERAGE_REPORT", &invalid_report);
    assert!(
        run_coverage(&mut context, false, vec![], None, false, false)
            .expect_err("invalid coverage report should propagate")
            .to_string()
            .contains("invalid cargo-llvm-cov JSON report")
    );

    let missing_temporary_directory = temporary_directory.path().join("missing-temp");
    environment.set("TMPDIR", &missing_temporary_directory);
    assert!(
        run_coverage(&mut context, false, vec![], None, false, false)
            .expect_err("coverage report directory creation should fail")
            .to_string()
            .contains("failed to create temporary coverage report directory")
    );
}

fn workspace_with_coverage_exclusions(root: &Path, entries: JsonValue) -> JsonValue {
    json!({
        "workspace_root": root,
        "workspace_members": ["root"],
        "packages": [{
            "id": "root",
            "name": "root",
            "manifest_path": root.join("Cargo.toml"),
            "metadata": {"bake": {"test": {"coverage": {"exclude": entries}}}},
        }],
    })
}

#[cfg(unix)]
#[test]
fn coverage_lists_excluded_files_and_rejects_invalid_exclusions_before_testing() {
    let temporary_directory = TemporaryDirectory::new();
    let root = temporary_directory.path();
    let environment = Environment::new();
    let log = prepare_cargo(
        &environment,
        root,
        &workspace_with_coverage_exclusions(
            root,
            json!([{"path": "src/coverage.rs", "reason": "Raw device calls."}]),
        ),
        &json!({}),
    );
    write_coverage_fixture(
        &environment,
        root,
        "fn covered() {}\nfn device() {}\n",
        &[(1, 1), (2, 0)],
    );
    let mut context = context(root);

    assert_eq!(
        run_coverage(&mut context, false, vec![], None, false, false)
            .expect("the excluded file does not count towards the gate"),
        "Region coverage passed: 0/0 measured source regions covered (excluded: 0 unreachable regions, 1 file)\n\
         Excluded files, not counted towards the gate:\n  \
         src/coverage.rs (2 regions, 1 covered; 2 lines): Raw device calls."
    );

    fs::write(
        root.join("workspace-metadata.json"),
        workspace_with_coverage_exclusions(root, json!([{"path": "src/coverage.rs"}])).to_string(),
    )
    .expect("write metadata without a reason");
    fs::write(&log, "").expect("clear fake Cargo log");
    assert!(
        run_coverage(&mut context, false, vec![], None, false, false)
            .expect_err("an exclusion without a reason should fail")
            .to_string()
            .contains("needs a nonempty reason")
    );
    assert_eq!(
        fs::read_to_string(log).expect("read fake Cargo calls"),
        "metadata --format-version 1 --no-deps\n"
    );
}

#[cfg(unix)]
#[test]
fn handles_empty_and_unpatchable_external_workspaces() {
    let temporary_directory = TemporaryDirectory::new();
    let environment = Environment::new();
    let log = prepare_cargo(
        &environment,
        temporary_directory.path(),
        &workspace_metadata(temporary_directory.path(), vec![], vec![]),
        &json!({}),
    );
    let mut context = context(temporary_directory.path());
    assert_eq!(
        run_external(&mut context, false, None).expect("no external tests configured"),
        "No downstream repositories are configured for external tests"
    );
    assert!(
        fs::read_to_string(&log)
            .expect("read metadata command")
            .contains("metadata --format-version 1 --no-deps")
    );

    let metadata = workspace_metadata(
        temporary_directory.path(),
        vec![json!({"repository": "socketry/downstream"})],
        vec![],
    );
    let metadata_path = temporary_directory.path().join("workspace-metadata.json");
    fs::write(metadata_path, metadata.to_string()).expect("write external workspace metadata");
    assert!(
        run_external(&mut context, false, None)
            .expect_err("external tests require local packages")
            .to_string()
            .contains("no crates.io packages")
    );
}

#[cfg(unix)]
#[test]
fn lists_external_checkout_names_as_one_line_of_json() {
    let temporary_directory = TemporaryDirectory::new();
    let environment = Environment::new();
    let log = prepare_cargo(
        &environment,
        temporary_directory.path(),
        &workspace_metadata(temporary_directory.path(), vec![], vec![]),
        &json!({}),
    );
    let mut context = context_with_hook(temporary_directory.path(), hook_succeeds);
    assert_eq!(
        list_external(&mut context).expect("list no repositories"),
        json!([])
    );
    let registry = Registry::discover().expect("discover the test tasks");
    assert_eq!(
        registry
            .run_arguments(
                temporary_directory.path(),
                &["test:external:list".to_owned()]
            )
            .expect("print no repositories"),
        "[]\n"
    );

    // The explicit name is used when set, and otherwise the repository's last segment; names are sorted.
    let metadata = workspace_metadata(
        temporary_directory.path(),
        vec![
            json!({"repository": "https://github.com/socketry/zeta.git", "name": "custom.name_1-x"}),
            json!({"repository": "socketry/beta"}),
            json!({"repository": "git@github.com:socketry/alpha.git"}),
        ],
        vec![],
    );
    fs::write(
        temporary_directory.path().join("workspace-metadata.json"),
        metadata.to_string(),
    )
    .expect("write external workspace metadata");
    assert_eq!(
        list_external(&mut context).expect("list repositories"),
        json!(["alpha", "beta", "custom.name_1-x"])
    );
    let registry = Registry::discover().expect("discover the test tasks");
    assert_eq!(
        registry
            .run_arguments(
                temporary_directory.path(),
                &["test:external:list".to_owned()]
            )
            .expect("print repositories"),
        "[\"alpha\",\"beta\",\"custom.name_1-x\"]\n"
    );
    let registry = Registry::discover().expect("discover the test tasks");
    assert_eq!(
        registry
            .run_arguments(
                temporary_directory.path(),
                &[
                    "test:external:list".to_owned(),
                    "::".to_owned(),
                    "output:json".to_owned()
                ]
            )
            .expect("print repositories as data"),
        "[\n  \"alpha\",\n  \"beta\",\n  \"custom.name_1-x\"\n]\n"
    );

    // Listing neither runs the hook nor tests anything.
    assert!(!temporary_directory.path().join("before-called").exists());
    let cargo_calls = fs::read_to_string(log).expect("read Cargo calls");
    assert!(
        cargo_calls
            .lines()
            .all(|line| line.starts_with("metadata ")),
        "{cargo_calls}"
    );

    fs::write(
        temporary_directory.path().join("workspace-metadata.json"),
        workspace_metadata(
            temporary_directory.path(),
            vec![json!({"repository": "socketry/beta", "name": "../beta"})],
            vec![],
        )
        .to_string(),
    )
    .expect("write invalid external workspace metadata");
    assert!(
        list_external(&mut context)
            .expect_err("invalid checkout names fail the listing")
            .to_string()
            .contains("external checkout names may contain only")
    );
}

#[cfg(unix)]
#[test]
fn selects_one_external_repository_by_checkout_name() {
    let temporary_directory = TemporaryDirectory::new();
    let environment = Environment::new();
    let (package, package_metadata) = local_package(temporary_directory.path());
    let metadata = workspace_metadata(
        temporary_directory.path(),
        vec![
            json!({"repository": "socketry/alpha"}),
            json!({"repository": "socketry/beta-repository", "name": "beta"}),
        ],
        vec![package_metadata],
    );
    let log = prepare_cargo(
        &environment,
        temporary_directory.path(),
        &metadata,
        &downstream_metadata(&package),
    );
    let bin = temporary_directory.path().join("bin");
    fs::create_dir_all(&bin).expect("create fake command directory");
    crate::test_support::install_fake_git(&bin);
    environment.prepend_path(&bin);
    let git_log = temporary_directory.path().join("git.log");
    fs::write(&git_log, "").expect("create fake Git log");
    environment.set("BAKE_TEST_GIT_LOG", &git_log);
    let mut context = context_with_hook(temporary_directory.path(), hook_succeeds);

    // A name that is not configured fails before any checkout or hook, naming the configured ones.
    for unknown in ["gamma", "beta-repository"] {
        let error = run_external(&mut context, false, Some(unknown.to_owned()))
            .expect_err("an unknown name fails")
            .to_string();
        assert_eq!(
            error,
            format!(
                "no external repository has the checkout name {unknown:?}; the configured names are \"alpha\", \"beta\""
            )
        );
    }
    assert_eq!(fs::read_to_string(&git_log).expect("read Git calls"), "");
    assert!(!temporary_directory.path().join("before-called").exists());

    let result = run_external(&mut context, false, Some("beta".to_owned()))
        .expect("test the selected repository");
    assert_eq!(result, "External tests passed for 1 downstream repository");
    assert!(temporary_directory.path().join("before-called").exists());
    let git_calls = fs::read_to_string(&git_log).expect("read Git calls");
    assert_eq!(
        git_calls
            .lines()
            .filter(|call| call.starts_with("clone "))
            .count(),
        1,
        "{git_calls}"
    );
    assert!(
        git_calls.contains("socketry/beta-repository"),
        "{git_calls}"
    );
    assert!(temporary_directory.path().join("external/beta").exists());
    assert!(!temporary_directory.path().join("external/alpha").exists());
    let cargo_calls = fs::read_to_string(&log).expect("read Cargo calls");
    assert_eq!(cargo_calls.matches("test --workspace").count(), 1);

    // With no repositories configured, any name is unknown.
    fs::write(
        temporary_directory.path().join("workspace-metadata.json"),
        workspace_metadata(temporary_directory.path(), vec![], vec![]).to_string(),
    )
    .expect("write empty external workspace metadata");
    assert_eq!(
        run_external(&mut context, false, Some("beta".to_owned()))
            .expect_err("a name fails when none are configured")
            .to_string(),
        "no external repository has the checkout name \"beta\"; no external repositories are configured"
    );
}

#[cfg(unix)]
#[test]
fn runs_external_tests_for_one_or_many_repositories() {
    for (repository_entries, expected_label, all_targets) in [
        (
            vec![json!({"repository": "socketry/one"})],
            "1 downstream repository",
            false,
        ),
        (
            vec![
                json!({"repository": "socketry/alpha"}),
                json!({"repository": "socketry/beta"}),
            ],
            "2 downstream repositories",
            true,
        ),
    ] {
        let temporary_directory = TemporaryDirectory::new();
        let environment = Environment::new();
        let (package, package_metadata) = local_package(temporary_directory.path());
        let metadata = workspace_metadata(
            temporary_directory.path(),
            repository_entries,
            vec![package_metadata],
        );
        let log = prepare_cargo(
            &environment,
            temporary_directory.path(),
            &metadata,
            &downstream_metadata(&package),
        );
        let bin = temporary_directory.path().join("bin");
        fs::create_dir_all(&bin).expect("create fake command directory");
        crate::test_support::install_fake_git(&bin);
        environment.prepend_path(&bin);
        let git_log = temporary_directory.path().join("git.log");
        fs::write(&git_log, "").expect("create fake Git log");
        environment.set("BAKE_TEST_GIT_LOG", &git_log);

        let mut context = context_with_hook(temporary_directory.path(), hook_succeeds);
        let result =
            run_external(&mut context, all_targets, None).expect("run configured downstream tests");
        assert!(result.contains(expected_label), "{result}");
        assert!(temporary_directory.path().join("before-called").exists());

        let cargo_calls = fs::read_to_string(log).expect("read Cargo test calls");
        let expected_count = if all_targets { 2 } else { 1 };
        assert_eq!(cargo_calls.matches("update").count(), expected_count);
        assert_eq!(
            cargo_calls.matches("test --workspace").count(),
            expected_count
        );
        assert_eq!(cargo_calls.contains("--all-targets"), all_targets);

        let git_calls = fs::read_to_string(git_log).expect("read Git clone calls");
        assert_eq!(
            git_calls.matches("clone --branch=main").count(),
            expected_count
        );
        for name in ["one", "alpha", "beta"] {
            let manifest = temporary_directory
                .path()
                .join(format!("external/{name}/Cargo.toml"));
            if manifest.exists() {
                assert!(
                    fs::read_to_string(manifest)
                        .unwrap()
                        .contains("local = { path = \"../../local\" }")
                );
            }
        }
    }
}

#[cfg(unix)]
#[test]
fn propagates_configured_external_test_failures() {
    let temporary_directory = TemporaryDirectory::new();
    let environment = Environment::new();
    let (package, package_metadata) = local_package(temporary_directory.path());
    let metadata = workspace_metadata(
        temporary_directory.path(),
        vec![json!({"repository": "socketry/downstream"})],
        vec![package_metadata],
    );
    let log = prepare_cargo(
        &environment,
        temporary_directory.path(),
        &metadata,
        &downstream_metadata(&package),
    );
    let bin = temporary_directory.path().join("bin");
    fs::create_dir_all(&bin).expect("create fake command directory");
    crate::test_support::install_fake_git(&bin);
    environment.prepend_path(&bin);
    let git_log = temporary_directory.path().join("git.log");
    fs::write(&git_log, "").expect("create fake Git log");
    environment.set("BAKE_TEST_GIT_LOG", &git_log);
    environment.set(
        "BAKE_TEST_GIT_ORIGIN",
        "https://github.com/socketry/downstream",
    );
    let mut context = context(temporary_directory.path());

    environment.set("BAKE_TEST_METADATA_EXIT", "7");
    assert!(
        run_external(&mut context, false, None)
            .expect_err("workspace metadata failure should propagate")
            .to_string()
            .contains("cargo metadata failed")
    );
    environment.set("BAKE_TEST_METADATA_EXIT", "0");

    let external_root = temporary_directory.path().join("external");
    fs::write(&external_root, "not a directory").expect("create invalid external path");
    assert!(
        run_external(&mut context, false, None)
            .expect_err("external checkout directory creation should fail")
            .to_string()
            .contains("File exists")
    );
    fs::remove_file(&external_root).expect("remove invalid external path");

    environment.set("BAKE_TEST_GIT_FAIL", "true");
    assert!(
        run_external(&mut context, false, None)
            .expect_err("Git clone failure should propagate")
            .to_string()
            .contains("git clone failed")
    );
    environment.remove("BAKE_TEST_GIT_FAIL");

    let checkout = external_root.join("downstream");
    fs::create_dir_all(checkout.join(".git")).expect("create existing checkout");
    fs::write(
        checkout.join("Cargo.toml"),
        "[patch.crates-io]\nlocal = { path = \"../other\" }\n",
    )
    .expect("write conflicting checkout manifest");
    assert!(
        run_external(&mut context, false, None)
            .expect_err("conflicting downstream patch should propagate")
            .to_string()
            .contains("already patches")
    );

    fs::remove_dir_all(&external_root).expect("remove conflicting checkout");
    environment.set("BAKE_TEST_FAIL_ON", "update");
    assert!(
        run_external(&mut context, false, None)
            .expect_err("Cargo lockfile update failure should propagate")
            .to_string()
            .contains("cargo update failed")
    );
    environment.remove("BAKE_TEST_FAIL_ON");

    let downstream_metadata_path = temporary_directory.path().join("downstream-metadata.json");
    fs::write(
        &downstream_metadata_path,
        json!({
            "packages": [{"id": "registry-id", "name": "local"}],
            "resolve": {"nodes": [{"deps": [{"pkg": "registry-id"}]}]}
        })
        .to_string(),
    )
    .expect("write metadata with an unpatched dependency");
    environment.set("BAKE_TEST_DOWNSTREAM_METADATA", &downstream_metadata_path);
    assert!(
        run_external(&mut context, false, None)
            .expect_err("unpatched local dependency should propagate")
            .to_string()
            .contains("did not resolve to the local package")
    );

    let valid_downstream_metadata = temporary_directory
        .path()
        .join("valid-downstream-metadata.json");
    fs::write(
        &valid_downstream_metadata,
        downstream_metadata(&package).to_string(),
    )
    .expect("restore valid downstream metadata");
    environment.set("BAKE_TEST_DOWNSTREAM_METADATA", &valid_downstream_metadata);
    let mut hook_context = context_with_hook(temporary_directory.path(), hook_fails);
    assert!(
        run_external(&mut hook_context, false, None)
            .expect_err("external test hook failure should propagate")
            .to_string()
            .contains("pre-test hook failed")
    );

    let mut context = context_with_hook(temporary_directory.path(), hook_succeeds);
    environment.set("BAKE_TEST_FAIL_ON", "test");
    assert!(
        run_external(&mut context, false, None)
            .expect_err("downstream Cargo test failure should propagate")
            .to_string()
            .contains("cargo test --workspace failed in")
    );

    assert!(
        !fs::read_to_string(log)
            .expect("read fake Cargo calls")
            .is_empty()
    );
}

#[cfg(unix)]
fn install_git(environment: &Environment, root: &Path) -> std::path::PathBuf {
    let bin = root.join("bin");
    fs::create_dir_all(&bin).expect("create fake command directory");
    crate::test_support::install_fake_git(&bin);
    environment.prepend_path(&bin);
    let git_log = root.join("git.log");
    fs::write(&git_log, "").expect("create fake Git log");
    environment.set("BAKE_TEST_GIT_LOG", &git_log);
    git_log
}

#[cfg(unix)]
#[test]
fn consumer_coverage_skips_unconfigured_and_rejects_unpatchable_workspaces() {
    let temporary_directory = TemporaryDirectory::new();
    let root = temporary_directory.path();
    let environment = Environment::new();
    let log = prepare_cargo(
        &environment,
        root,
        &workspace_metadata(root, vec![], vec![]),
        &json!({}),
    );
    let mut context = context(root);
    assert_eq!(
        run_consumer_coverage(&mut context, None)
            .expect("no consumers configured")
            .to_string(),
        "No downstream repositories are configured for consumer coverage"
    );

    let (_, package_metadata) = local_package(root);
    let metadata_path = root.join("workspace-metadata.json");
    fs::write(
        &metadata_path,
        workspace_metadata(
            root,
            vec![json!({"repository": "socketry/left-out", "coverage": false})],
            vec![package_metadata],
        )
        .to_string(),
    )
    .expect("write metadata with a consumer left out");
    let left_out =
        run_consumer_coverage(&mut context, Some(2)).expect("every consumer is left out");
    let json = serde_json::to_value(&left_out).expect("the result serializes");
    assert!(json.get("reports").is_none(), "{json}");
    assert_eq!(json["left_out"], json!(["left-out"]));
    assert_eq!(
        left_out.to_string(),
        "No downstream repositories are measured for consumer coverage: every configured one sets coverage = false (left-out)"
    );
    assert!(
        !fs::read_to_string(&log)
            .expect("read fake Cargo calls")
            .contains("llvm-cov")
    );

    fs::write(
        &metadata_path,
        workspace_metadata(
            root,
            vec![json!({"repository": "socketry/downstream"})],
            vec![],
        )
        .to_string(),
    )
    .expect("write metadata without packages");
    assert!(
        run_consumer_coverage(&mut context, None)
            .expect_err("consumer coverage requires local packages")
            .to_string()
            .contains("no crates.io packages to patch into downstream coverage runs")
    );
    assert!(
        run_consumer_coverage(&mut context, Some(0))
            .expect_err("no jobs at once")
            .to_string()
            .contains("--jobs must be at least 1")
    );
}

/// A workspace with a local package and three consumers: alpha, which depends on beta and is patched with it; beta, with arguments of its own; and gamma, left out.
#[cfg(unix)]
fn consumer_workspace(
    environment: &Environment,
    root: &Path,
) -> (std::path::PathBuf, std::path::PathBuf) {
    let (package, package_metadata) = local_package(root);
    let metadata = workspace_metadata(
        root,
        vec![
            json!({"repository": "socketry/alpha", "patch": ["beta"]}),
            json!({"repository": "socketry/beta", "arguments": ["--lib"]}),
            json!({"repository": "socketry/gamma", "coverage": false}),
        ],
        vec![package_metadata.clone()],
    );
    let beta = json!({
        "id": "beta-id",
        "name": "beta",
        "version": "0.2.0",
        "manifest_path": root.join("external/beta/Cargo.toml"),
    });
    let mut downstream = json!({
        "workspace_members": ["alpha-id"],
        "packages": [
            {"id": "alpha-id", "name": "alpha"},
            {"id": package.package_identifier, "name": package.name},
            {"id": "beta-id", "name": "beta"},
        ],
        "resolve": {"nodes": [{"deps": [{"pkg": package.package_identifier}, {"pkg": "beta-id"}]}]}
    });
    let log = prepare_cargo(environment, root, &metadata, &downstream);
    let fixtures = root.join("fixtures");
    fs::create_dir_all(fixtures.join("beta")).expect("create beta's fixtures");
    // beta's own resolve, whose only member is beta.
    downstream["workspace_members"] = json!(["beta-id"]);
    fs::write(
        fixtures.join("beta/full-metadata.json"),
        downstream.to_string(),
    )
    .expect("write beta's full metadata");
    fs::write(
        fixtures.join("beta/metadata.json"),
        workspace_metadata(&root.join("external/beta"), vec![], vec![beta]).to_string(),
    )
    .expect("write beta's metadata");
    environment.set("BAKE_TEST_FIXTURES", &fixtures);
    let git_log = install_git(environment, root);
    (log, git_log)
}

#[cfg(unix)]
#[test]
fn consumer_coverage_measures_patched_consumers() {
    let temporary_directory = TemporaryDirectory::new();
    let root = temporary_directory.path();
    let environment = Environment::new();
    let (log, git_log) = consumer_workspace(&environment, root);
    let mut context = context_with_hook(root, hook_succeeds);

    let coverage = run_consumer_coverage(&mut context, None).expect("measure the consumers");
    let text = coverage.to_string();
    assert!(
        text.starts_with("Consumer coverage of 1 source region that"),
        "{text}"
    );
    assert!(
        text.contains("\n  alpha: reaches 1 of the 1 region its build contains"),
        "{text}"
    );
    assert!(
        text.contains("\n  beta: reaches 1 of the 1 region its build contains"),
        "{text}"
    );
    assert!(
        text.contains("\n  Left out with coverage = false: gamma\n"),
        "{text}"
    );
    assert_eq!(coverage.left_out, ["gamma"]);
    assert!(root.join("before-called").exists());

    let git_calls = fs::read_to_string(git_log).expect("read Git calls");
    assert!(
        git_calls.contains("socketry/alpha") && git_calls.contains("socketry/beta"),
        "{git_calls}"
    );
    assert!(!git_calls.contains("gamma"), "{git_calls}");

    let alpha =
        fs::read_to_string(root.join("external/alpha/Cargo.toml")).expect("read alpha's manifest");
    assert!(
        alpha.contains("local = { path = \"../../local\" }"),
        "{alpha}"
    );
    assert!(alpha.contains("beta = { path = \"../beta\" }"), "{alpha}");
    let beta =
        fs::read_to_string(root.join("external/beta/Cargo.toml")).expect("read beta's manifest");
    assert!(
        beta.contains("local = { path = \"../../local\" }") && !beta.contains("beta ="),
        "{beta}"
    );

    let calls = fs::read_to_string(log).expect("read Cargo calls");
    assert_eq!(calls.matches("update").count(), 2, "{calls}");
    assert!(
        calls.contains("llvm-cov --workspace --locked --all-targets --all-features --json"),
        "{calls}"
    );
    assert!(
        calls.contains("llvm-cov --workspace --all-targets --all-features --no-rustc-wrapper --dep-coverage local --json"),
        "{calls}"
    );
    assert!(
        calls.contains("llvm-cov --lib --no-rustc-wrapper --dep-coverage local --json"),
        "{calls}"
    );
}

#[cfg(unix)]
#[test]
fn consumer_coverage_reports_preparation_failures() {
    let temporary_directory = TemporaryDirectory::new();
    let root = temporary_directory.path();
    let environment = Environment::new();
    consumer_workspace(&environment, root);
    let beta_metadata = root.join("fixtures/beta/metadata.json");
    let mut context = context(root);
    // A fresh checkout each time: the fake Git gives every existing checkout the same origin.
    let failure = |context: &mut Context| {
        let _ = fs::remove_dir_all(root.join("external"));
        run_consumer_coverage(context, Some(1))
            .expect_err("consumer coverage should fail")
            .to_string()
    };

    let (_, local) = local_package(root);
    fs::write(
        &beta_metadata,
        workspace_metadata(&root.join("external/beta"), vec![], vec![local]).to_string(),
    )
    .expect("write beta's metadata with a clashing package");
    assert!(failure(&mut context).contains("patches in \"beta\", but this workspace or another checkout it patches in also publishes a package named \"local\""));

    fs::write(&beta_metadata, "not json").expect("write invalid metadata for beta");
    assert!(failure(&mut context).contains("could not parse Cargo metadata of"));

    fs::write(&beta_metadata, "{}").expect("write metadata without packages for beta");
    assert!(failure(&mut context).contains("did not contain workspace members"));

    fs::write(root.join("fixtures/beta/fail"), "").expect("fail beta's Cargo commands");
    assert!(failure(&mut context).contains("fake metadata failure in beta"));
    fs::remove_file(root.join("fixtures/beta/fail")).expect("restore beta's Cargo commands");

    environment.set("BAKE_TEST_METADATA_EXIT", "7");
    assert!(failure(&mut context).contains("cargo metadata failed"));
    environment.set("BAKE_TEST_METADATA_EXIT", "0");

    let mut metadata: JsonValue = serde_json::from_str(
        &fs::read_to_string(root.join("workspace-metadata.json")).expect("read the metadata"),
    )
    .expect("parse the metadata");
    metadata
        .as_object_mut()
        .expect("a metadata object")
        .remove("target_directory");
    fs::write(root.join("workspace-metadata.json"), metadata.to_string())
        .expect("write metadata without a target directory");
    assert!(failure(&mut context).contains("did not contain a target directory"));

    metadata["target_directory"] = json!(root.join("target"));
    let external = metadata["metadata"]["bake"]["test"]["external"].clone();
    metadata["metadata"]["bake"]["test"]["external"] = json!([{"repository": 1}]);
    fs::write(root.join("workspace-metadata.json"), metadata.to_string())
        .expect("write an invalid consumer");
    assert!(failure(&mut context).contains("repository"));
    metadata["metadata"]["bake"]["test"]["external"] = external;

    metadata["packages"][0]["metadata"] =
        json!({"bake": {"test": {"coverage": {"exclude": [{"path": "src/coverage.rs"}]}}}});
    fs::write(root.join("workspace-metadata.json"), metadata.to_string())
        .expect("write an invalid exclusion");
    assert!(failure(&mut context).contains("needs a nonempty reason"));
    metadata["packages"][0]
        .as_object_mut()
        .expect("a package object")
        .remove("metadata");

    fs::write(root.join("workspace-metadata.json"), metadata.to_string())
        .expect("restore the target directory");
    fs::write(
        &beta_metadata,
        workspace_metadata(&root.join("external/beta"), vec![], vec![]).to_string(),
    )
    .expect("write beta's metadata without packages");
    fs::write(root.join("fixtures/beta/no-report"), "").expect("make beta's run write no report");
    assert!(failure(&mut context).contains(
        "beta: cargo llvm-cov --lib --no-rustc-wrapper --dep-coverage local wrote no report"
    ));
    fs::remove_file(root.join("fixtures/beta/no-report")).expect("restore beta's run");

    let mut hook_context = context_with_hook(root, hook_fails);
    assert!(failure(&mut hook_context).contains("pre-test hook failed"));
}

#[cfg(unix)]
#[test]
fn external_tests_of_one_repository_check_out_the_repositories_it_patches_in() {
    let temporary_directory = TemporaryDirectory::new();
    let root = temporary_directory.path();
    let environment = Environment::new();
    let (log, git_log) = consumer_workspace(&environment, root);
    let mut context = context(root);

    assert_eq!(
        run_external(&mut context, false, Some("alpha".to_owned())).expect("test alpha"),
        "External tests passed for 1 downstream repository"
    );
    let git_calls = fs::read_to_string(git_log).expect("read Git calls");
    assert_eq!(
        git_calls
            .lines()
            .filter(|call| call.starts_with("clone "))
            .count(),
        2,
        "{git_calls}"
    );
    assert!(
        git_calls.contains("socketry/alpha") && git_calls.contains("socketry/beta"),
        "{git_calls}"
    );
    let alpha =
        fs::read_to_string(root.join("external/alpha/Cargo.toml")).expect("read alpha's manifest");
    assert!(alpha.contains("beta = { path = \"../beta\" }"), "{alpha}");
    // beta is patched in, not tested, so it is neither patched nor updated itself.
    let beta =
        fs::read_to_string(root.join("external/beta/Cargo.toml")).expect("read beta's manifest");
    assert!(!beta.contains("patch"), "{beta}");
    let cargo_calls = fs::read_to_string(log).expect("read Cargo calls");
    assert_eq!(cargo_calls.matches("update").count(), 1, "{cargo_calls}");
    assert_eq!(
        cargo_calls.matches("test --workspace").count(),
        1,
        "{cargo_calls}"
    );
}

#[cfg(unix)]
#[test]
fn external_tests_patch_in_every_repository_reached_through_patch() {
    let temporary_directory = TemporaryDirectory::new();
    let root = temporary_directory.path();
    let environment = Environment::new();
    let (package, package_metadata) = local_package(root);
    let checkout_package = |name: &str| {
        json!({
            "id": format!("{name}-id"),
            "name": name,
            "version": "0.2.0",
            "manifest_path": root.join(format!("external/{name}/Cargo.toml")),
        })
    };
    let log = prepare_cargo(
        &environment,
        root,
        &workspace_metadata(
            root,
            vec![
                json!({"repository": "socketry/alpha", "patch": ["beta"]}),
                json!({"repository": "socketry/beta", "patch": ["gamma", "alpha"]}),
                json!({"repository": "socketry/gamma"}),
            ],
            vec![package_metadata],
        ),
        &json!({
            "packages": [
                {"id": package.package_identifier, "name": package.name},
                {"id": "beta-id", "name": "beta"},
                {"id": "gamma-id", "name": "gamma"},
            ],
            "resolve": {"nodes": [{"deps": [{"pkg": package.package_identifier}, {"pkg": "beta-id"}, {"pkg": "gamma-id"}]}]}
        }),
    );
    let fixtures = root.join("fixtures");
    for name in ["alpha", "beta", "gamma"] {
        fs::create_dir_all(fixtures.join(name)).expect("create a checkout's fixtures");
        fs::write(
            fixtures.join(name).join("metadata.json"),
            workspace_metadata(
                &root.join("external").join(name),
                vec![],
                vec![checkout_package(name)],
            )
            .to_string(),
        )
        .expect("write a checkout's metadata");
    }
    environment.set("BAKE_TEST_FIXTURES", &fixtures);
    let git_log = install_git(&environment, root);
    let mut context = context(root);

    run_external(&mut context, false, Some("alpha".to_owned())).expect("test alpha");
    assert_eq!(
        fs::read_to_string(git_log)
            .expect("read Git calls")
            .lines()
            .filter(|call| call.starts_with("clone "))
            .count(),
        3
    );
    // beta's own patch names alpha, which alpha does not patch into itself.
    let alpha =
        fs::read_to_string(root.join("external/alpha/Cargo.toml")).expect("read alpha's manifest");
    assert!(alpha.contains("beta = { path = \"../beta\" }"), "{alpha}");
    assert!(alpha.contains("gamma = { path = \"../gamma\" }"), "{alpha}");
    assert!(!alpha.contains("alpha ="), "{alpha}");
    let calls = fs::read_to_string(log).expect("read Cargo calls");
    assert_eq!(calls.matches("update").count(), 1, "{calls}");

    fs::write(
        fixtures.join("gamma/metadata.json"),
        workspace_metadata(
            &root.join("external/gamma"),
            vec![],
            vec![checkout_package("beta")],
        )
        .to_string(),
    )
    .expect("write gamma's metadata with beta's package");
    let _ = fs::remove_dir_all(root.join("external"));
    assert!(
        run_external(&mut context, false, Some("alpha".to_owned()))
            .expect_err("two checkouts publish beta")
            .to_string()
            .contains("external repository \"alpha\" patches in \"gamma\", but this workspace or another checkout it patches in also publishes a package named \"beta\"")
    );
}

#[cfg(unix)]
#[test]
fn consumer_coverage_refuses_selecting_a_package_patched_into_a_consumer() {
    let temporary_directory = TemporaryDirectory::new();
    let root = temporary_directory.path();
    let environment = Environment::new();
    let (log, _) = consumer_workspace(&environment, root);
    let path = root.join("workspace-metadata.json");
    let mut metadata: JsonValue =
        serde_json::from_str(&fs::read_to_string(&path).expect("read the metadata"))
            .expect("parse the metadata");
    let mut context = context_with_hook(root, hook_succeeds);

    // Each consumer may select its own package, read from its own checkout's metadata.
    metadata["metadata"]["bake"]["test"]["external"][0]["arguments"] = json!(["-p", "alpha"]);
    metadata["metadata"]["bake"]["test"]["external"][1]["arguments"] = json!(["-p", "beta"]);
    fs::write(&path, metadata.to_string())
        .expect("write metadata selecting each consumer's own package");
    run_consumer_coverage(&mut context, Some(1)).expect("each consumer selects its own package");

    // beta's package is patched into alpha, so it is not one of alpha's members.
    metadata["metadata"]["bake"]["test"]["external"][0]["arguments"] =
        json!([["-p", "alpha"], ["--package=beta"]]);
    fs::write(&path, metadata.to_string()).expect("write metadata selecting beta in alpha");
    let _ = fs::remove_dir_all(root.join("external"));
    fs::remove_file(root.join("before-called")).expect("reset the hook's marker");
    fs::write(&log, "").expect("reset the Cargo calls");
    let error = run_consumer_coverage(&mut context, Some(1))
        .expect_err("alpha selects beta's package")
        .to_string();
    assert!(
        error.starts_with("external repository \"alpha\" selects the package \"beta\", which is not a member of its workspace, whose members are \"alpha\";"),
        "{error}"
    );
    assert!(!root.join("before-called").exists());
    assert!(
        !fs::read_to_string(log)
            .expect("read Cargo calls")
            .contains("llvm-cov")
    );
}
