// Released under the MIT License.
// Copyright, 2026, by Samuel Williams.

use super::{ensure_local_patches_are_selected, normalize_repository, run_cargo};
use crate::metadata::{ExternalRepository, Package};
use crate::test_support::{Environment, TemporaryDirectory};
use bake::Registry;
use serde_json::json;
use std::fs;
use std::path::PathBuf;

/// Check out `repository` for a workspace whose one package is `local`.
fn checkout(context: &bake::Context, repository: &ExternalRepository) -> bake::Result<PathBuf> {
    super::checkout(context, repository, &["local"])
}

fn repository(name: &str, url: &str) -> ExternalRepository {
    ExternalRepository {
        repository: url.to_owned(),
        branch: "main".to_owned(),
        name: name.to_owned(),
        patch: Vec::new(),
        coverage: true,
        coverage_runs: None,
    }
}

fn package(identifier: &str, name: &str) -> Package {
    Package {
        package_identifier: identifier.to_owned(),
        name: name.to_owned(),
        version: "0.1.0".to_owned(),
        manifest_path: PathBuf::from("/workspace/local/Cargo.toml"),
    }
}

#[cfg(unix)]
fn fake_git_environment(
    temporary_directory: &TemporaryDirectory,
) -> (Environment, PathBuf, PathBuf) {
    let environment = Environment::new();
    let bin = temporary_directory.path().join("bin");
    fs::create_dir_all(&bin).expect("create fake command directory");
    super::super::test_support::install_fake_git(&bin);
    environment.prepend_path(&bin);
    let log = temporary_directory.path().join("git.log");
    fs::write(&log, "").expect("create fake Git log");
    environment.set("BAKE_TEST_GIT_LOG", &log);
    (environment, bin, log)
}

#[cfg(unix)]
#[test]
fn checks_out_repositories_and_validates_existing_origins() {
    let temporary_directory = TemporaryDirectory::new();
    let (_environment, _, log) = fake_git_environment(&temporary_directory);
    let context = Registry::new().context(temporary_directory.path());
    let repository = repository("downstream", "https://github.com/socketry/downstream.git");

    let missing_checkout = temporary_directory.path().join("external/downstream");
    fs::create_dir_all(&missing_checkout).expect("create non-checkout directory");
    let error = checkout(&context, &repository).expect_err("non-Git directory should fail");
    assert!(error.to_string().contains("is not a Git checkout"));

    fs::remove_dir_all(&missing_checkout).expect("remove non-checkout directory");
    let cloned = checkout(&context, &repository).expect("clone downstream repository");
    assert!(cloned.join(".git").is_dir());
    assert_eq!(
        fs::read_to_string(cloned.join("Cargo.toml")).unwrap(),
        "[workspace]\nmembers = []\n"
    );
    assert!(
        fs::read_to_string(&log)
            .unwrap()
            .contains("clone --branch=main -- https://github.com/socketry/downstream.git")
    );

    _environment.set(
        "BAKE_TEST_GIT_ORIGIN",
        "git@github.com:socketry/downstream.git",
    );
    checkout(&context, &repository).expect("reuse matching GitHub checkout");
    _environment.set(
        "BAKE_TEST_GIT_ORIGIN",
        "https://github.com/other/repository",
    );
    assert!(
        checkout(&context, &repository)
            .expect_err("different origin should fail")
            .to_string()
            .contains("is a checkout of")
    );
    _environment.set("BAKE_TEST_GIT_NO_ORIGIN", "true");
    assert!(
        checkout(&context, &repository)
            .expect_err("missing origin should fail")
            .to_string()
            .contains("could not read origin")
    );
}

#[cfg(unix)]
#[test]
fn reports_git_clone_failures() {
    let temporary_directory = TemporaryDirectory::new();
    let (environment, _, _) = fake_git_environment(&temporary_directory);
    let context = Registry::new().context(temporary_directory.path());
    environment.set("BAKE_TEST_GIT_FAIL", "true");

    assert!(
        checkout(&context, &repository("downstream", "owner/downstream"))
            .expect_err("failed clone should be reported")
            .to_string()
            .contains("git clone failed")
    );
}

#[cfg(unix)]
#[test]
fn reports_git_command_startup_errors() {
    let environment = Environment::new();
    let temporary_directory = TemporaryDirectory::new();
    let bin = temporary_directory.path().join("empty-bin");
    fs::create_dir_all(&bin).expect("create empty command directory");
    environment.set("PATH", &bin);
    let context = Registry::new().context(temporary_directory.path());
    let downstream = repository("downstream", "socketry/downstream");

    assert!(checkout(&context, &downstream).is_err());

    let existing = temporary_directory.path().join("external/existing");
    fs::create_dir_all(existing.join(".git")).expect("create existing checkout");
    assert!(checkout(&context, &repository("existing", "socketry/downstream")).is_err());
}

#[test]
fn normalizes_github_repository_urls() {
    for (repository, expected) in [
        (
            "https://github.com/socketry/project.git/",
            "github.com/socketry/project",
        ),
        (
            "http://github.com/socketry/project.git",
            "github.com/socketry/project",
        ),
        (
            "ssh://git@github.com/socketry/project.git",
            "github.com/socketry/project",
        ),
        (
            "git@github.com:socketry/project.git",
            "github.com/socketry/project",
        ),
        (
            "https://example.com/project.git",
            "https://example.com/project",
        ),
    ] {
        assert_eq!(normalize_repository(repository), expected);
    }
}

#[cfg(unix)]
#[test]
fn validates_that_downstream_dependencies_select_local_packages() {
    let _environment = Environment::new();
    let temporary_directory = TemporaryDirectory::new();
    let cargo = crate::test_support::install_fake_cargo(temporary_directory.path());
    let log = temporary_directory.path().join("cargo.log");
    let metadata = temporary_directory.path().join("metadata.json");
    fs::write(&log, "").expect("create fake Cargo log");
    _environment.set("CARGO", cargo);
    _environment.set("BAKE_TEST_CARGO_LOG", &log);
    _environment.set("BAKE_TEST_DOWNSTREAM_METADATA", &metadata);

    let checkout = temporary_directory.path().join("downstream");
    fs::create_dir_all(&checkout).expect("create checkout directory");
    let local_package = package("path+file:///workspace/local#local@0.1.0", "local");
    fs::write(
        &metadata,
        json!({
            "workspace_members": [7, "unknown-member", "path+file:///workspace/local#local@0.1.0"],
            "packages": [
                {"name": "missing-id"},
                {"id": "missing-name"},
                {"id": 1, "name": "invalid-id"},
                {"id": "invalid-name", "name": 1},
                {
                    "id": "path+file:///workspace/local#local@0.1.0",
                    "name": "local"
                }
            ],
            "resolve": {"nodes": [{"deps": [
                {"pkg": "path+file:///workspace/local#local@0.1.0"},
                {"pkg": "unrelated-package-id"}
            ]}]}
        })
        .to_string(),
    )
    .expect("write selected local package metadata");
    assert_eq!(
        ensure_local_patches_are_selected(&checkout, std::slice::from_ref(&local_package))
            .expect("accept a resolved local package"),
        ["local"]
    );

    let error_documents = [
        (json!({}), "did not contain packages"),
        (json!({"packages": []}), "did not contain resolved nodes"),
        (
            json!({"packages": [], "resolve": {"nodes": [{"deps": [{"name": "local"}]}]}}),
            "did not contain a package identifier",
        ),
    ];
    for (document, expected) in error_documents {
        fs::write(&metadata, document.to_string()).expect("write invalid metadata");
        let error =
            ensure_local_patches_are_selected(&checkout, std::slice::from_ref(&local_package))
                .expect_err("invalid resolved dependency metadata should fail");
        assert!(error.to_string().contains(expected), "{error}");
    }

    fs::write(
        &metadata,
        json!({
            "packages": [{"id": "registry-id", "name": "local"}],
            "resolve": {"nodes": [{"deps": [{"pkg": "registry-id"}]}]}
        })
        .to_string(),
    )
    .expect("write registry package metadata");
    assert!(
        ensure_local_patches_are_selected(&checkout, std::slice::from_ref(&local_package))
            .expect_err("registry package must not satisfy the local patch")
            .to_string()
            .contains("did not resolve to the local package")
    );

    fs::write(&metadata, "not JSON").expect("write malformed metadata");
    assert!(
        ensure_local_patches_are_selected(&checkout, &[local_package])
            .expect_err("invalid JSON should fail")
            .to_string()
            .contains("could not parse downstream Cargo metadata")
    );

    _environment.set("CARGO", temporary_directory.path().join("missing-cargo"));
    assert!(ensure_local_patches_are_selected(&checkout, &[]).is_err());
}

#[cfg(unix)]
#[test]
fn runs_downstream_cargo_commands_and_propagates_failures() {
    let _environment = Environment::new();
    let temporary_directory = TemporaryDirectory::new();
    let cargo = crate::test_support::install_fake_cargo(temporary_directory.path());
    let log = temporary_directory.path().join("cargo.log");
    fs::write(&log, "").expect("create fake Cargo log");
    _environment.set("CARGO", cargo);
    _environment.set("BAKE_TEST_CARGO_LOG", &log);

    let checkout = temporary_directory.path().join("downstream");
    fs::create_dir_all(&checkout).expect("create checkout directory");
    run_cargo(&checkout, &["test".to_owned()]).expect("run downstream tests");
    _environment.set("BAKE_TEST_FAIL_ON", "fail");
    assert!(
        run_cargo(&checkout, &["fail".to_owned()])
            .expect_err("downstream Cargo failure should propagate")
            .to_string()
            .contains("cargo fail failed in")
    );
}

/// The test environment, with Git reading no global or system configuration, as for the code under test.
fn git_environment() -> Environment {
    let environment = Environment::new();
    environment.set("GIT_CONFIG_GLOBAL", "/dev/null");
    environment.set("GIT_CONFIG_NOSYSTEM", "1");
    environment.remove("GIT_CONFIG_PARAMETERS");
    environment.remove("GIT_CONFIG_COUNT");
    environment
}

/// Run a real Git, with no global or system configuration, for setting up test repositories.
fn real_git(directory: &std::path::Path, arguments: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .current_dir(directory)
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "tag.gpgsign=false",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(arguments)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("run Git");
    assert!(
        output.status.success(),
        "git {arguments:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

/// The entry's `branch` that a checkout records it follows, if any.
fn recorded(path: &std::path::Path) -> Option<String> {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(path)
        .args(["config", "--local", "--get", "bake-test.branch"])
        .output()
        .expect("run Git");
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// A downstream repository with a `main` branch of two commits, the second tagged `v1`, a `locked` branch that commits a `Cargo.lock`, and a `feature` branch.
fn origin_repository(root: &std::path::Path) -> PathBuf {
    let origin = root.join("origin");
    fs::create_dir_all(&origin).unwrap();
    real_git(&origin, &["init", "--quiet"]);
    fs::write(
        origin.join("Cargo.toml"),
        "[package]\nname = \"downstream\"\nversion = \"0.1.0\"\n\n[dependencies]\nlocal = \"0.1\"\n",
    )
    .unwrap();
    fs::write(origin.join(".gitignore"), "/target/\n").unwrap();
    fs::write(origin.join("README.md"), "first\n").unwrap();
    real_git(&origin, &["add", "."]);
    real_git(&origin, &["commit", "--quiet", "-m", "First."]);
    fs::write(origin.join("README.md"), "second\n").unwrap();
    real_git(&origin, &["commit", "--quiet", "-am", "Second."]);
    real_git(&origin, &["tag", "-a", "v1", "-m", "v1"]);
    real_git(&origin, &["switch", "--quiet", "-c", "locked"]);
    fs::write(origin.join("Cargo.lock"), "version = 4\n").unwrap();
    real_git(&origin, &["add", "Cargo.lock"]);
    real_git(&origin, &["commit", "--quiet", "-m", "Lock."]);
    real_git(&origin, &["switch", "--quiet", "-c", "feature", "main"]);
    fs::write(origin.join("feature.txt"), "feature\n").unwrap();
    real_git(&origin, &["add", "feature.txt"]);
    real_git(&origin, &["commit", "--quiet", "-m", "Feature."]);
    real_git(&origin, &["switch", "--quiet", "main"]);
    origin
}

/// A local package to patch into a checkout, as the task does.
fn local_package(root: &std::path::Path) -> Package {
    let local = root.join("local");
    fs::create_dir_all(&local).unwrap();
    fs::write(
        local.join("Cargo.toml"),
        "[package]\nname = \"local\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    Package {
        manifest_path: local.join("Cargo.toml"),
        ..package("path+file:///local#0.1.0", "local")
    }
}

#[cfg(unix)]
#[test]
fn follows_a_changed_branch_or_tag_when_reusing_a_checkout() {
    let temporary_directory = TemporaryDirectory::new();
    let _environment = git_environment();
    let root = temporary_directory.path();
    let origin = origin_repository(root);
    let local = local_package(root);
    let context = Registry::new().context(root);
    let mut downstream = repository("downstream", origin.to_str().unwrap());

    downstream.branch = "locked".to_owned();
    let path = checkout(&context, &downstream).expect("clone the locked branch");
    assert_eq!(recorded(&path).as_deref(), Some("locked"));
    // The task's own changes: its patch, an updated lockfile, and build output Git ignores.
    crate::manifest::patch_checkout(&path, std::slice::from_ref(&local)).unwrap();
    fs::write(path.join("Cargo.lock"), "version = 4\n# updated\n").unwrap();
    fs::create_dir_all(path.join("target")).unwrap();
    fs::write(path.join("target/output"), "built\n").unwrap();

    downstream.branch = "main".to_owned();
    checkout(&context, &downstream).expect("move to main");
    assert_eq!(recorded(&path).as_deref(), Some("main"));
    assert_eq!(
        real_git(&path, &["symbolic-ref", "--short", "HEAD"]),
        "main"
    );
    assert_eq!(
        real_git(&path, &["rev-parse", "--abbrev-ref", "main@{upstream}"]),
        "origin/main"
    );
    assert_eq!(real_git(&path, &["status", "--porcelain"]), "");
    assert!(!path.join("Cargo.lock").exists());
    assert!(path.join("target/output").exists());

    // A lockfile the task created, in a repository that does not commit one.
    crate::manifest::patch_checkout(&path, std::slice::from_ref(&local)).unwrap();
    fs::write(path.join("Cargo.lock"), "version = 4\n").unwrap();
    downstream.branch = "feature".to_owned();
    checkout(&context, &downstream).expect("move to feature");
    assert_eq!(recorded(&path).as_deref(), Some("feature"));
    assert_eq!(
        real_git(&path, &["symbolic-ref", "--short", "HEAD"]),
        "feature"
    );
    assert!(path.join("feature.txt").exists());
    assert!(!path.join("Cargo.lock").exists());
    assert_eq!(real_git(&path, &["status", "--porcelain"]), "");

    downstream.branch = "v1".to_owned();
    checkout(&context, &downstream).expect("move to the tag");
    assert_eq!(recorded(&path).as_deref(), Some("v1"));
    assert_eq!(real_git(&path, &["tag", "--points-at", "HEAD"]), "v1");
    assert_eq!(
        fs::read_to_string(path.join("README.md")).unwrap(),
        "second\n"
    );

    // With the entry unchanged, the checkout is kept as it is, without fetching: offline, and with an edit.
    let moved = root.join("origin-moved");
    fs::rename(&origin, &moved).unwrap();
    fs::write(path.join("README.md"), "edited\n").unwrap();
    checkout(&context, &downstream).expect("keep the checkout on its tag");
    assert_eq!(
        fs::read_to_string(path.join("README.md")).unwrap(),
        "edited\n"
    );
    real_git(&path, &["checkout", "--quiet", "--", "README.md"]);

    downstream.branch = "main".to_owned();
    let error = checkout(&context, &downstream)
        .expect_err("a checkout that must move cannot be fetched")
        .to_string();
    assert!(
        error.contains("is detached at v1, but Cargo.toml lists \"main\", and fetching it failed, so it cannot be moved there: git fetch --quiet --prune --no-prune-tags --tags origin +refs/heads/*:refs/remotes/origin/* failed in"),
        "{error}"
    );
    fs::rename(&moved, &origin).unwrap();

    downstream.branch = "0123abc".to_owned();
    let error = checkout(&context, &downstream)
        .expect_err("a commit cannot be configured")
        .to_string();
    assert!(
        error.ends_with("is detached at v1, but Cargo.toml lists \"0123abc\", which names neither a branch on origin nor a tag; to pin a commit, make a branch or tag for it"),
        "{error}"
    );
}

#[cfg(unix)]
#[test]
fn refuses_to_move_a_checkout_with_changes_or_commits_of_its_own() {
    let temporary_directory = TemporaryDirectory::new();
    let _environment = git_environment();
    let root = temporary_directory.path();
    let origin = origin_repository(root);
    let local = local_package(root);
    let context = Registry::new().context(root);
    let mut downstream = repository("downstream", origin.to_str().unwrap());
    let path = checkout(&context, &downstream).expect("clone main");
    downstream.branch = "feature".to_owned();
    let refused = |downstream: &ExternalRepository| {
        checkout(&context, downstream)
            .expect_err("the checkout should not be moved")
            .to_string()
    };
    let moving = format!(
        "{} is on branch \"main\", but Cargo.toml lists \"feature\"",
        path.display()
    );

    fs::write(path.join("README.md"), "edited\n").unwrap();
    fs::write(path.join("notes.txt"), "notes\n").unwrap();
    assert_eq!(
        refused(&downstream),
        format!(
            "{moving}, and it has changes the task did not make: M \"README.md\", ?? \"notes.txt\"; commit or discard them, move the directory, or run `git config bake-test.branch feature` in it to keep it where it is"
        )
    );
    assert_eq!(
        fs::read_to_string(path.join("README.md")).unwrap(),
        "edited\n"
    );
    real_git(&path, &["checkout", "--quiet", "--", "README.md"]);
    fs::remove_file(path.join("notes.txt")).unwrap();

    // A manifest edit besides the task's patch is the user's.
    crate::manifest::patch_checkout(&path, std::slice::from_ref(&local)).unwrap();
    let manifest = fs::read_to_string(path.join("Cargo.toml")).unwrap();
    fs::write(
        path.join("Cargo.toml"),
        manifest.replace("local = \"0.1\"", "local = \"0.2\""),
    )
    .unwrap();
    assert!(refused(&downstream).contains("changes the task did not make: M \"Cargo.toml\";"));
    real_git(&path, &["checkout", "--quiet", "--", "Cargo.toml"]);

    real_git(&path, &["mv", "README.md", "READ.md"]);
    assert!(refused(&downstream).contains("changes the task did not make: R \"READ.md\";"));
    real_git(&path, &["reset", "--quiet", "--hard"]);

    fs::write(path.join("README.md"), "committed\n").unwrap();
    real_git(&path, &["commit", "--quiet", "-am", "Local."]);
    assert_eq!(
        refused(&downstream),
        format!(
            "{moving}, and HEAD has commits that no branch on origin or tag holds (1); push or move them, move the directory, or run `git config bake-test.branch feature` in it to keep it where it is"
        )
    );
    real_git(&path, &["reset", "--quiet", "--hard", "origin/main"]);

    real_git(&path, &["switch", "--quiet", "feature"]);
    fs::write(path.join("feature.txt"), "local\n").unwrap();
    real_git(&path, &["commit", "--quiet", "-am", "Local feature."]);
    real_git(&path, &["switch", "--quiet", "main"]);
    assert!(
        refused(&downstream).contains(
            "and branch \"feature\" has commits that no branch on origin or tag holds (1);"
        )
    );

    real_git(&path, &["switch", "--quiet", "--detach", "HEAD~1"]);
    fs::write(path.join("notes.txt"), "notes\n").unwrap();
    assert!(
        refused(&downstream).contains("is at a detached commit, but Cargo.toml lists \"feature\"")
    );
}

#[test]
fn recognizes_only_the_tasks_own_patch_as_its_change() {
    let only = |committed: &str, current: &str| {
        super::branch::differs_only_by_task_patches(committed, current, &|name, path| {
            name == "local" || path.starts_with("../")
        })
    };

    let committed = "[package]\nname = \"downstream\"\n";
    assert!(only(committed, committed));
    assert!(only(
        committed,
        "[package]\nname = \"downstream\"\n\n[patch]\n\n[patch.crates-io]\nlocal = { path = \"../..\" }\n"
    ));
    assert!(!only(
        committed,
        "[package]\nname = \"downstream\"\n\n[patch.crates-io]\nlocal = { git = \"https://example.invalid/local\" }\n"
    ));
    assert!(!only(
        committed,
        "[package]\nname = \"downstream\"\n\n[patch.crates-io]\nlocal = { path = \"../..\", version = \"0.1\" }\n"
    ));
    assert!(!only(
        committed,
        "[package]\nname = \"downstream\"\n\n[patch.crates-io]\nlocal = { path = 1 }\n"
    ));
    assert!(!only(
        committed,
        "[package]\nname = \"downstream\"\n\n[patch.other]\nlocal = { path = \"../..\" }\n"
    ));
    assert!(!only(committed, "[package\n"));
    assert!(!only("[package\n", committed));

    let patched = "[package]\nname = \"downstream\"\n\n[patch.crates-io]\nother = { path = \"vendor/other\" }\n";
    assert!(only(
        patched,
        "[package]\nname = \"downstream\"\n\n[patch.crates-io]\nother = { path = \"vendor/other\" }\nlocal = { path = \"../..\" }\n"
    ));
    assert!(!only(
        patched,
        "[package]\nname = \"downstream\"\n\n[patch.crates-io]\nother = { path = \"../..\" }\n"
    ));
    assert!(!only(patched, committed));
}

#[cfg(unix)]
#[test]
fn reports_git_startup_errors_when_reading_where_a_checkout_is() {
    let environment = git_environment();
    let temporary_directory = TemporaryDirectory::new();
    let bin = temporary_directory.path().join("empty-bin");
    fs::create_dir_all(&bin).unwrap();
    environment.set("PATH", &bin);
    let error = super::branch::follow(temporary_directory.path(), "main", &[])
        .expect_err("Git cannot start")
        .to_string();
    assert_eq!(
        error,
        format!(
            "could not run git config --local --get bake-test.branch in {}: No such file or directory (os error 2)",
            temporary_directory.path().display()
        )
    );
}

#[cfg(unix)]
#[test]
fn reports_git_failures_while_moving_a_checkout() {
    let temporary_directory = TemporaryDirectory::new();
    let environment = git_environment();
    let root = temporary_directory.path();
    let real = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|directory| directory.join("git"))
        .find(|git| git.is_file())
        .expect("find the real Git");
    let origin = origin_repository(root);
    let local = local_package(root);
    let context = Registry::new().context(root);
    let mut downstream = repository("downstream", origin.to_str().unwrap());
    let path = checkout(&context, &downstream).expect("clone main");

    let bin = root.join("bin");
    fs::create_dir_all(&bin).unwrap();
    crate::test_support::install_failing_git(&bin);
    environment.prepend_path(&bin);
    environment.set("BAKE_TEST_REAL_GIT", &real);
    downstream.branch = "feature".to_owned();
    let moving = format!(
        "{} is on branch \"main\", but Cargo.toml lists \"feature\", and moving it there failed: ",
        path.display()
    );
    for (subcommand, command) in [
        (
            "status",
            format!(
                "{moving}git status --porcelain=v1 -z --untracked-files=all --ignore-submodules=none"
            ),
        ),
        (
            "rev-list",
            format!("{moving}git rev-list --count HEAD --not --remotes=origin --tags"),
        ),
        (
            "clean",
            format!("{moving}git clean --quiet --force -x -- Cargo.lock"),
        ),
        (
            "switch",
            format!(
                "{moving}git switch --quiet --no-overwrite-ignore --force-create feature --track refs/remotes/origin/feature"
            ),
        ),
    ] {
        environment.set("BAKE_TEST_GIT_FAIL_SUBCOMMAND", subcommand);
        let error = checkout(&context, &downstream)
            .expect_err("a failing Git command should be reported")
            .to_string();
        assert_eq!(
            error,
            format!(
                "{command} failed in {}: fake {subcommand} failure",
                path.display()
            )
        );
    }

    environment.set(
        "BAKE_TEST_GIT_FAIL_SUBCOMMAND",
        "config remote.origin.fetch",
    );
    assert_eq!(
        checkout(&context, &downstream)
            .expect_err("the refspecs cannot be read")
            .to_string(),
        format!(
            "{moving}git config --get-all remote.origin.fetch failed in {}: fake config failure",
            path.display()
        )
    );

    // A manifest whose committed version cannot be read counts as changed by someone else.
    crate::manifest::patch_checkout(&path, std::slice::from_ref(&local)).unwrap();
    environment.set("BAKE_TEST_GIT_FAIL_SUBCOMMAND", "cat-file");
    assert!(
        checkout(&context, &downstream)
            .expect_err("an unreadable committed manifest should refuse the move")
            .to_string()
            .contains("changes the task did not make: M \"Cargo.toml\";")
    );
    environment.set("BAKE_TEST_GIT_FAIL_SUBCOMMAND", "config");
    let other = repository("other", origin.to_str().unwrap());
    assert_eq!(
        checkout(&context, &other)
            .expect_err("a clone whose branch cannot be recorded should fail")
            .to_string(),
        format!(
            "git config --local --replace-all bake-test.branch main failed in {}: fake config failure",
            root.join("external/other").display()
        )
    );
    environment.remove("BAKE_TEST_GIT_FAIL_SUBCOMMAND");
    checkout(&context, &downstream).expect("move once Git works");
    assert_eq!(
        real_git(&path, &["symbolic-ref", "--short", "HEAD"]),
        "feature"
    );

    // A move whose record cannot be written is recorded by the next run, which finds the checkout there.
    environment.set("BAKE_TEST_GIT_FAIL_SUBCOMMAND", "config --replace-all");
    downstream.branch = "v1".to_owned();
    checkout(&context, &downstream).expect_err("the record cannot be written");
    assert_eq!(real_git(&path, &["tag", "--points-at", "HEAD"]), "v1");
    assert_eq!(recorded(&path).as_deref(), Some("feature"));
    environment.remove("BAKE_TEST_GIT_FAIL_SUBCOMMAND");
    let git_log = root.join("git.log");
    environment.set("BAKE_TEST_GIT_LOG", &git_log);
    checkout(&context, &downstream).expect("record the move");
    assert_eq!(recorded(&path).as_deref(), Some("v1"));
    assert!(
        !fs::read_to_string(&git_log).unwrap().contains("fetch"),
        "a checkout already there is not fetched"
    );

    // With the entry unchanged, the task reads the origin and the record, and nothing else.
    fs::write(&git_log, "").unwrap();
    checkout(&context, &downstream).expect("keep the checkout");
    assert_eq!(fs::read_to_string(&git_log).unwrap(), "remote\nconfig\n");

    // The tags of a detached checkout cannot be read.
    environment.set("BAKE_TEST_GIT_FAIL_SUBCOMMAND", "for-each-ref");
    downstream.branch = "feature".to_owned();
    assert_eq!(
        checkout(&context, &downstream)
            .expect_err("the tags cannot be read")
            .to_string(),
        format!(
            "git for-each-ref --points-at=HEAD --format=%(refname:lstrip=2) refs/tags/ failed in {}: fake for-each-ref failure",
            path.display()
        )
    );
    // HEAD cannot be read, other than by being detached.
    environment.set("BAKE_TEST_GIT_FAIL_SUBCOMMAND", "symbolic-ref");
    assert_eq!(
        checkout(&context, &downstream)
            .expect_err("HEAD cannot be read")
            .to_string(),
        format!(
            "git symbolic-ref --quiet HEAD failed in {}: fake symbolic-ref failure",
            path.display()
        )
    );

    // With nothing recorded, a checkout whose move fails is kept, with the task's own changes undone, to be made again.
    real_git(&path, &["config", "--unset", "bake-test.branch"]);
    crate::manifest::patch_checkout(&path, std::slice::from_ref(&local)).unwrap();
    environment.set("BAKE_TEST_GIT_FAIL_SUBCOMMAND", "switch");
    checkout(&context, &downstream).expect("keep a checkout whose move fails");
    assert_eq!(real_git(&path, &["tag", "--points-at", "HEAD"]), "v1");
    assert_eq!(real_git(&path, &["status", "--porcelain"]), "");
    assert_eq!(recorded(&path), None);

    // And so is one that cannot be fetched.
    environment.remove("BAKE_TEST_GIT_FAIL_SUBCOMMAND");
    let moved = root.join("origin-moved");
    fs::rename(&origin, &moved).unwrap();
    checkout(&context, &downstream).expect("keep a checkout that cannot be fetched");
    assert_eq!(real_git(&path, &["tag", "--points-at", "HEAD"]), "v1");
    assert_eq!(recorded(&path), None);
    fs::rename(&moved, &origin).unwrap();
}

#[cfg(unix)]
#[test]
fn follows_a_change_to_the_entry_but_not_a_checkout_switched_by_hand() {
    let temporary_directory = TemporaryDirectory::new();
    let _environment = git_environment();
    let root = temporary_directory.path();
    let origin = origin_repository(root);
    let context = Registry::new().context(root);
    let mut downstream = repository("downstream", origin.to_str().unwrap());
    let path = checkout(&context, &downstream).expect("clone main");
    assert_eq!(recorded(&path).as_deref(), Some("main"));

    // Switched by hand, with an edit, while the entry stays on main: kept where its user put it.
    real_git(&path, &["switch", "--quiet", "feature"]);
    fs::write(path.join("feature.txt"), "edited\n").unwrap();
    checkout(&context, &downstream).expect("keep the switched checkout");
    assert_eq!(
        real_git(&path, &["symbolic-ref", "--short", "HEAD"]),
        "feature"
    );
    assert_eq!(
        fs::read_to_string(path.join("feature.txt")).unwrap(),
        "edited\n"
    );
    assert_eq!(recorded(&path).as_deref(), Some("main"));

    // The entry changes to where the checkout already is: nothing moves, and the change is recorded.
    downstream.branch = "feature".to_owned();
    checkout(&context, &downstream).expect("record the entry's new branch");
    assert_eq!(
        fs::read_to_string(path.join("feature.txt")).unwrap(),
        "edited\n"
    );
    assert_eq!(recorded(&path).as_deref(), Some("feature"));
    real_git(&path, &["checkout", "--quiet", "--", "feature.txt"]);

    // The entry changes again: the checkout follows it, to a tag and then to a branch.
    downstream.branch = "v1".to_owned();
    checkout(&context, &downstream).expect("follow the entry to the tag");
    assert_eq!(real_git(&path, &["tag", "--points-at", "HEAD"]), "v1");
    assert_eq!(recorded(&path).as_deref(), Some("v1"));
    downstream.branch = "locked".to_owned();
    checkout(&context, &downstream).expect("follow the entry to locked");
    assert_eq!(
        real_git(&path, &["symbolic-ref", "--short", "HEAD"]),
        "locked"
    );
    assert_eq!(recorded(&path).as_deref(), Some("locked"));
}

#[cfg(unix)]
#[test]
fn compares_where_a_checkout_is_when_nothing_is_recorded() {
    let temporary_directory = TemporaryDirectory::new();
    let environment = git_environment();
    let root = temporary_directory.path();
    let origin = origin_repository(root);
    let context = Registry::new().context(root);
    let downstream = repository("downstream", origin.to_str().unwrap());
    let path = checkout(&context, &downstream).expect("clone main");

    // As a checkout cloned by bake-test 0.4.0 or earlier, on the configured branch: kept, and recorded.
    real_git(&path, &["config", "--unset", "bake-test.branch"]);
    fs::write(path.join("README.md"), "edited\n").unwrap();
    checkout(&context, &downstream).expect("keep a checkout on its branch");
    assert_eq!(
        fs::read_to_string(path.join("README.md")).unwrap(),
        "edited\n"
    );
    assert_eq!(recorded(&path).as_deref(), Some("main"));
    real_git(&path, &["checkout", "--quiet", "--", "README.md"]);

    // On another branch, with nothing recorded to say the entry is unchanged: moved to the entry's. A value from outside the checkout's own configuration is no record.
    real_git(&path, &["config", "--unset", "bake-test.branch"]);
    environment.set("GIT_CONFIG_COUNT", "1");
    environment.set("GIT_CONFIG_KEY_0", "bake-test.branch");
    environment.set("GIT_CONFIG_VALUE_0", "main");
    real_git(&path, &["switch", "--quiet", "feature"]);
    checkout(&context, &downstream).expect("move to the entry's branch");
    assert_eq!(
        real_git(&path, &["symbolic-ref", "--short", "HEAD"]),
        "main"
    );
    assert_eq!(recorded(&path).as_deref(), Some("main"));

    // With nothing recorded, a checkout that cannot be moved is kept as it is, as bake-test 0.4.0 kept it.
    real_git(&path, &["config", "--unset", "bake-test.branch"]);
    real_git(&path, &["switch", "--quiet", "feature"]);
    fs::write(path.join("feature.txt"), "edited\n").unwrap();
    checkout(&context, &downstream).expect("keep a checkout that cannot be moved");
    assert_eq!(
        real_git(&path, &["symbolic-ref", "--short", "HEAD"]),
        "feature"
    );
    assert_eq!(
        fs::read_to_string(path.join("feature.txt")).unwrap(),
        "edited\n"
    );
    assert_eq!(recorded(&path), None);
    // Recording the entry's branch keeps it there for good.
    real_git(&path, &["config", "bake-test.branch", "main"]);
    checkout(&context, &downstream).expect("keep a checkout that records the entry");
    assert_eq!(
        fs::read_to_string(path.join("feature.txt")).unwrap(),
        "edited\n"
    );
    real_git(&path, &["checkout", "--quiet", "--", "feature.txt"]);

    // Git variables naming another repository, as a hook sets, do not turn the task on it.
    let mut downstream = downstream;
    downstream.branch = "locked".to_owned();
    environment.set("GIT_DIR", origin.join(".git"));
    environment.set("GIT_INDEX_FILE", origin.join(".git/index"));
    checkout(&context, &downstream).expect("move the checkout, not the origin");
    environment.remove("GIT_DIR");
    environment.remove("GIT_INDEX_FILE");
    assert_eq!(
        real_git(&path, &["symbolic-ref", "--short", "HEAD"]),
        "locked"
    );
    assert_eq!(
        real_git(&origin, &["symbolic-ref", "--short", "HEAD"]),
        "main"
    );
    assert_eq!(real_git(&origin, &["status", "--porcelain"]), "");
}

#[cfg(unix)]
#[test]
fn reads_a_branch_that_shares_its_name_with_a_tag() {
    let temporary_directory = TemporaryDirectory::new();
    let _environment = git_environment();
    let root = temporary_directory.path();
    let origin = origin_repository(root);
    real_git(&origin, &["branch", "v1", "feature"]);
    let context = Registry::new().context(root);
    let mut downstream = repository("downstream", origin.to_str().unwrap());
    downstream.branch = "v1".to_owned();
    let path = checkout(&context, &downstream).expect("clone the branch v1");
    assert_eq!(real_git(&path, &["symbolic-ref", "HEAD"]), "refs/heads/v1");

    // With nothing recorded, the checkout is seen to be on the branch, and kept, offline and with an edit.
    real_git(&path, &["config", "--unset", "bake-test.branch"]);
    fs::rename(&origin, root.join("origin-moved")).unwrap();
    fs::write(path.join("feature.txt"), "edited\n").unwrap();
    checkout(&context, &downstream).expect("keep the checkout on its branch");
    assert_eq!(
        fs::read_to_string(path.join("feature.txt")).unwrap(),
        "edited\n"
    );
    assert_eq!(recorded(&path).as_deref(), Some("v1"));
}

#[cfg(unix)]
#[test]
fn keeps_files_git_ignores_and_refuses_staged_changes_and_other_patches() {
    let temporary_directory = TemporaryDirectory::new();
    let _environment = git_environment();
    let root = temporary_directory.path();
    let origin = origin_repository(root);
    // A branch that tracks a file `main` ignores.
    real_git(&origin, &["switch", "--quiet", "-c", "ignored"]);
    fs::create_dir_all(origin.join("target")).unwrap();
    fs::write(origin.join("target/tracked"), "theirs\n").unwrap();
    real_git(&origin, &["add", "--force", "target/tracked"]);
    real_git(&origin, &["commit", "--quiet", "-m", "Track."]);
    real_git(&origin, &["switch", "--quiet", "main"]);
    let local = local_package(root);
    let context = Registry::new().context(root);
    let mut downstream = repository("downstream", origin.to_str().unwrap());
    let path = checkout(&context, &downstream).expect("clone main");
    let moving = |configured: &str| {
        format!(
            "{} is on branch \"main\", but Cargo.toml lists \"{configured}\"",
            path.display()
        )
    };

    // An ignored file of the user's that the target tracks stops the move, and is kept.
    fs::create_dir_all(path.join("target")).unwrap();
    fs::write(path.join("target/tracked"), "mine\n").unwrap();
    downstream.branch = "ignored".to_owned();
    let error = checkout(&context, &downstream)
        .expect_err("an ignored file in the way should stop the move")
        .to_string();
    assert!(
        error.starts_with(&format!(
            "{}, and moving it there failed: git switch --quiet --no-overwrite-ignore --force-create ignored",
            moving("ignored")
        )),
        "{error}"
    );
    assert_eq!(
        fs::read_to_string(path.join("target/tracked")).unwrap(),
        "mine\n"
    );
    assert_eq!(
        real_git(&path, &["symbolic-ref", "--short", "HEAD"]),
        "main"
    );
    fs::remove_dir_all(path.join("target")).unwrap();

    // A staged change is the user's.
    fs::write(path.join("README.md"), "staged\n").unwrap();
    real_git(&path, &["add", "README.md"]);
    downstream.branch = "feature".to_owned();
    assert!(
        checkout(&context, &downstream)
            .expect_err("a staged change should stop the move")
            .to_string()
            .contains("changes the task did not make: M \"README.md\";")
    );
    real_git(&path, &["reset", "--quiet", "--hard"]);

    // A path patch of the user's, naming no package of this workspace and leading out of external/, is theirs.
    crate::manifest::patch_checkout(&path, std::slice::from_ref(&local)).unwrap();
    let patched = fs::read_to_string(path.join("Cargo.toml")).unwrap();
    fs::write(
        path.join("Cargo.toml"),
        format!("{patched}fork = {{ path = \"../../fork\" }}\n"),
    )
    .unwrap();
    assert!(
        checkout(&context, &downstream)
            .expect_err("a patch of the user's should stop the move")
            .to_string()
            .contains("changes the task did not make: M \"Cargo.toml\";")
    );
    // One leading into another checkout is the task's, as are its own and an ignored root lockfile.
    fs::write(
        path.join("Cargo.toml"),
        format!("{patched}other = {{ path = \"../other/crates/other\" }}\n"),
    )
    .unwrap();
    fs::write(path.join(".git/info/exclude"), "/Cargo.lock\n").unwrap();
    fs::write(path.join("Cargo.lock"), "version = 4\n# updated\n").unwrap();
    downstream.branch = "locked".to_owned();
    checkout(&context, &downstream).expect("move to locked");
    assert_eq!(
        real_git(&path, &["symbolic-ref", "--short", "HEAD"]),
        "locked"
    );
    assert_eq!(
        fs::read_to_string(path.join("Cargo.lock")).unwrap(),
        "version = 4\n"
    );
    assert_eq!(real_git(&path, &["status", "--porcelain"]), "");

    downstream.branch = "HEAD".to_owned();
    assert_eq!(
        checkout(&context, &downstream)
            .expect_err("HEAD names no branch or tag")
            .to_string(),
        format!(
            "{} is on branch \"locked\", but Cargo.toml lists \"HEAD\", which names neither a branch on origin nor a tag; to pin a commit, make a branch or tag for it",
            path.display()
        )
    );
}

#[cfg(unix)]
#[test]
fn keeps_local_tags_and_reads_tags_whatever_the_git_configuration() {
    let temporary_directory = TemporaryDirectory::new();
    let environment = git_environment();
    environment.set("GIT_CONFIG_COUNT", "2");
    environment.set("GIT_CONFIG_KEY_0", "fetch.pruneTags");
    environment.set("GIT_CONFIG_VALUE_0", "true");
    environment.set("GIT_CONFIG_KEY_1", "column.ui");
    environment.set("GIT_CONFIG_VALUE_1", "always");
    let root = temporary_directory.path();
    let origin = origin_repository(root);
    // A lightweight tag beside the annotated `v1`.
    real_git(&origin, &["tag", "light", "main"]);
    let context = Registry::new().context(root);
    let mut downstream = repository("downstream", origin.to_str().unwrap());
    downstream.branch = "light".to_owned();
    let path = checkout(&context, &downstream).expect("clone the lightweight tag");
    // A refspec for tags would have `--prune` remove local ones.
    environment.set("GIT_CONFIG_COUNT", "3");
    environment.set("GIT_CONFIG_KEY_2", "remote.origin.fetch");
    environment.set("GIT_CONFIG_VALUE_2", "+refs/tags/*:refs/tags/*");

    // The entry changes to the other tag the checkout is at: only the record changes, offline.
    let moved = root.join("origin-moved");
    fs::rename(&origin, &moved).unwrap();
    downstream.branch = "v1".to_owned();
    checkout(&context, &downstream).expect("record the tag the checkout is at");
    assert_eq!(recorded(&path).as_deref(), Some("v1"));
    fs::rename(&moved, &origin).unwrap();

    // A commit held only by a local tag survives the fetch and the move.
    fs::write(path.join("README.md"), "local\n").unwrap();
    real_git(&path, &["commit", "--quiet", "-am", "Local."]);
    real_git(&path, &["tag", "mine"]);
    downstream.branch = "feature".to_owned();
    checkout(&context, &downstream).expect("move to feature");
    assert_eq!(
        real_git(&path, &["symbolic-ref", "--short", "HEAD"]),
        "feature"
    );
    assert_eq!(real_git(&path, &["show", "mine:README.md"]), "local");
}

#[cfg(unix)]
#[test]
fn prunes_deleted_branches_and_resets_a_lagging_local_branch() {
    let temporary_directory = TemporaryDirectory::new();
    let _environment = git_environment();
    let root = temporary_directory.path();
    let origin = origin_repository(root);
    real_git(&origin, &["branch", "gone", "feature"]);
    let context = Registry::new().context(root);
    let mut downstream = repository("downstream", origin.to_str().unwrap());
    downstream.branch = "gone".to_owned();
    let path = checkout(&context, &downstream).expect("clone gone");

    // Once its branch is deleted on origin, HEAD's commit is held by nothing there.
    real_git(&origin, &["branch", "--quiet", "-D", "gone"]);
    real_git(&origin, &["branch", "--quiet", "-D", "feature"]);
    downstream.branch = "main".to_owned();
    assert_eq!(
        checkout(&context, &downstream)
            .expect_err("a commit that only a deleted branch held should stop the move")
            .to_string(),
        format!(
            "{} is on branch \"gone\", but Cargo.toml lists \"main\", and HEAD has commits that no branch on origin or tag holds (1); push or move them, move the directory, or run `git config bake-test.branch main` in it to keep it where it is",
            path.display()
        )
    );

    // A local branch of the configured name, behind origin's, is reset to it.
    real_git(&path, &["switch", "--quiet", "--detach", "origin/main"]);
    real_git(&path, &["branch", "locked", "origin/locked~1"]);
    downstream.branch = "locked".to_owned();
    checkout(&context, &downstream).expect("move to locked");
    assert_eq!(
        real_git(&path, &["rev-parse", "locked"]),
        real_git(&path, &["rev-parse", "origin/locked"])
    );
    assert_eq!(
        real_git(&path, &["rev-parse", "--abbrev-ref", "locked@{upstream}"]),
        "origin/locked"
    );
    // The branch the checkout was on keeps its commit.
    assert_eq!(real_git(&path, &["show", "gone:feature.txt"]), "feature");

    // A rename in the worktree, of a path added with intent, is reported once.
    real_git(&path, &["mv", "README.md", "OTHER.md"]);
    real_git(&path, &["commit", "--quiet", "-m", "Rename."]);
    real_git(&path, &["reset", "--quiet", "--soft", "HEAD~1"]);
    real_git(&path, &["restore", "--quiet", "--staged", "."]);
    real_git(&path, &["add", "--intent-to-add", "OTHER.md"]);
    downstream.branch = "main".to_owned();
    let error = checkout(&context, &downstream)
        .expect_err("a rename should stop the move")
        .to_string();
    assert!(
        error.contains("changes the task did not make: R \"OTHER.md\";"),
        "{error}"
    );
}

#[cfg(unix)]
#[test]
fn recognizes_the_tasks_patch_in_a_table_only_sub_tables_declared() {
    let temporary_directory = TemporaryDirectory::new();
    let root = temporary_directory.path();
    let local = local_package(root);
    let path = root.join("external/downstream");
    fs::create_dir_all(&path).unwrap();
    let committed = "[package]\nname = \"downstream\"\nversion = \"0.1.0\"\n\n[patch.crates-io.other]\ngit = \"https://example.invalid/other\"\n";
    fs::write(path.join("Cargo.toml"), committed).unwrap();
    crate::manifest::patch_checkout(&path, std::slice::from_ref(&local)).unwrap();
    let current = fs::read_to_string(path.join("Cargo.toml")).unwrap();
    assert!(
        current.contains("local = { path = \"../../local\" }"),
        "{current}"
    );
    assert!(super::branch::differs_only_by_task_patches(
        committed,
        &current,
        &|name, _| name == "local"
    ));
}

#[cfg(unix)]
#[test]
fn moves_a_checkout_whose_line_endings_git_converts() {
    let temporary_directory = TemporaryDirectory::new();
    let environment = git_environment();
    environment.set("GIT_CONFIG_COUNT", "1");
    environment.set("GIT_CONFIG_KEY_0", "core.autocrlf");
    environment.set("GIT_CONFIG_VALUE_0", "true");
    let root = temporary_directory.path();
    let origin = origin_repository(root);
    let local = local_package(root);
    let context = Registry::new().context(root);
    let mut downstream = repository("downstream", origin.to_str().unwrap());
    let path = checkout(&context, &downstream).expect("clone main");
    assert!(
        fs::read_to_string(path.join("Cargo.toml"))
            .unwrap()
            .contains("\r\n")
    );
    crate::manifest::patch_checkout(&path, std::slice::from_ref(&local)).unwrap();
    downstream.branch = "feature".to_owned();
    checkout(&context, &downstream).expect("move to feature");
    assert_eq!(
        real_git(&path, &["symbolic-ref", "--short", "HEAD"]),
        "feature"
    );
}

#[cfg(unix)]
#[test]
fn reports_a_record_that_cannot_be_read_and_lists_a_few_changes() {
    let temporary_directory = TemporaryDirectory::new();
    let environment = git_environment();
    let root = temporary_directory.path();
    let outside = root.join("outside");
    fs::create_dir_all(&outside).unwrap();
    environment.set("GIT_CEILING_DIRECTORIES", root);
    let error = super::branch::follow(&outside, "main", &[])
        .expect_err("a directory outside any repository has no configuration of its own")
        .to_string();
    assert!(
        error.starts_with(&format!(
            "git config --local --get bake-test.branch failed in {}: ",
            outside.display()
        )),
        "{error}"
    );

    let origin = origin_repository(root);
    let context = Registry::new().context(root);
    let mut downstream = repository("downstream", origin.to_str().unwrap());
    let path = checkout(&context, &downstream).expect("clone main");
    for number in 0..12 {
        fs::write(path.join(format!("new-{number:02}")), "new\n").unwrap();
    }
    downstream.branch = "feature".to_owned();
    let error = checkout(&context, &downstream)
        .expect_err("untracked files should stop the move")
        .to_string();
    assert!(
        error.contains("?? \"new-09\", and 2 more; commit or discard them"),
        "{error}"
    );
}

#[cfg(unix)]
#[test]
fn refuses_to_move_past_a_submodule_with_work_the_configuration_hides() {
    let temporary_directory = TemporaryDirectory::new();
    let environment = git_environment();
    environment.set("GIT_CONFIG_COUNT", "1");
    environment.set("GIT_CONFIG_KEY_0", "protocol.file.allow");
    environment.set("GIT_CONFIG_VALUE_0", "always");
    let root = temporary_directory.path();
    let origin = origin_repository(root);
    let library = root.join("library");
    fs::create_dir_all(&library).unwrap();
    real_git(&library, &["init", "--quiet"]);
    real_git(
        &library,
        &["commit", "--quiet", "--allow-empty", "-m", "First."],
    );
    real_git(&origin, &["switch", "--quiet", "-c", "with-library"]);
    real_git(
        &origin,
        &[
            "submodule",
            "--quiet",
            "add",
            library.to_str().unwrap(),
            "library",
        ],
    );
    real_git(&origin, &["commit", "--quiet", "-m", "Library."]);
    real_git(
        &library,
        &["commit", "--quiet", "--allow-empty", "-m", "Second."],
    );
    real_git(&origin, &["switch", "--quiet", "-c", "bumped"]);
    real_git(&origin.join("library"), &["pull", "--quiet"]);
    real_git(&origin, &["commit", "--quiet", "-am", "Bump."]);
    real_git(&origin, &["switch", "--quiet", "main"]);
    let context = Registry::new().context(root);
    let mut downstream = repository("downstream", origin.to_str().unwrap());
    downstream.branch = "with-library".to_owned();
    let path = checkout(&context, &downstream).expect("clone with-library");
    real_git(&path, &["submodule", "--quiet", "update", "--init"]);
    real_git(
        &path.join("library"),
        &["commit", "--quiet", "--allow-empty", "-m", "Local."],
    );
    let local = real_git(&path.join("library"), &["rev-parse", "HEAD"]);
    // Settings that hide the submodule's work from `status` and have `switch` move it.
    environment.set("GIT_CONFIG_COUNT", "3");
    environment.set("GIT_CONFIG_KEY_1", "diff.ignoreSubmodules");
    environment.set("GIT_CONFIG_VALUE_1", "all");
    environment.set("GIT_CONFIG_KEY_2", "submodule.recurse");
    environment.set("GIT_CONFIG_VALUE_2", "true");

    downstream.branch = "bumped".to_owned();
    let error = checkout(&context, &downstream)
        .expect_err("work in a submodule should stop the move")
        .to_string();
    assert!(
        error.contains("changes the task did not make: M \"library\";"),
        "{error}"
    );
    assert_eq!(
        real_git(&path.join("library"), &["rev-parse", "HEAD"]),
        local
    );
}

#[cfg(unix)]
#[test]
fn refuses_to_move_a_single_branch_checkout_and_quotes_the_way_to_keep_it() {
    let temporary_directory = TemporaryDirectory::new();
    let _environment = git_environment();
    let root = temporary_directory.path();
    let origin = origin_repository(root);
    real_git(&origin, &["branch", "it's", "feature"]);
    let local = local_package(root);
    let context = Registry::new().context(root);
    let mut downstream = repository("downstream", origin.to_str().unwrap());
    let path = checkout(&context, &downstream).expect("clone main");
    real_git(
        &path,
        &[
            "config",
            "remote.origin.fetch",
            "+refs/heads/main:refs/remotes/origin/main",
        ],
    );
    crate::manifest::patch_checkout(&path, std::slice::from_ref(&local)).unwrap();
    let patched = fs::read_to_string(path.join("Cargo.toml")).unwrap();
    downstream.branch = "feature".to_owned();
    assert_eq!(
        checkout(&context, &downstream)
            .expect_err("a single-branch checkout cannot track another branch")
            .to_string(),
        format!(
            "{} is on branch \"main\", but Cargo.toml lists \"feature\", and its `remote.origin.fetch` does not map origin's branches to `refs/remotes/origin/`, as a single-branch clone's does not; run `git remote set-branches origin '*'` in it, move the directory, or run `git config bake-test.branch feature` in it to keep it where it is",
            path.display()
        )
    );
    // Nothing changed before the refusal.
    assert_eq!(
        fs::read_to_string(path.join("Cargo.toml")).unwrap(),
        patched
    );

    // A refspec for the one branch is enough.
    real_git(
        &path,
        &[
            "config",
            "--add",
            "remote.origin.fetch",
            "+refs/heads/feature:refs/remotes/origin/feature",
        ],
    );
    checkout(&context, &downstream).expect("move to feature");
    assert_eq!(
        real_git(&path, &["rev-parse", "--abbrev-ref", "feature@{upstream}"]),
        "origin/feature"
    );

    // A branch origin gained since the clone is known only from the fetch, after which its local branch is found to have a commit of its own.
    real_git(&origin, &["branch", "fresh", "main"]);
    real_git(&path, &["switch", "--quiet", "-c", "fresh", "origin/main"]);
    fs::write(path.join("README.md"), "mine\n").unwrap();
    real_git(&path, &["commit", "--quiet", "-am", "Mine."]);
    real_git(&path, &["switch", "--quiet", "feature"]);
    downstream.branch = "fresh".to_owned();
    let error = checkout(&context, &downstream)
        .expect_err("a commit of its own on the local branch should stop the move")
        .to_string();
    assert!(
        error.contains(
            "and branch \"fresh\" has commits that no branch on origin or tag holds (1);"
        ),
        "{error}"
    );

    fs::write(path.join("notes.txt"), "notes\n").unwrap();
    downstream.branch = "it's".to_owned();
    let error = checkout(&context, &downstream)
        .expect_err("an untracked file should stop the move")
        .to_string();
    assert!(
        error.ends_with(
            "or run `git config bake-test.branch 'it'\\''s'` in it to keep it where it is"
        ),
        "{error}"
    );
}

#[cfg(unix)]
#[test]
fn keeps_an_unrecorded_checkout_with_work_of_its_own_without_fetching() {
    let temporary_directory = TemporaryDirectory::new();
    let environment = git_environment();
    let root = temporary_directory.path();
    let real = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|directory| directory.join("git"))
        .find(|git| git.is_file())
        .expect("find the real Git");
    let origin = origin_repository(root);
    // A branch that tracks a file the others ignore.
    real_git(&origin, &["switch", "--quiet", "-c", "tracked"]);
    fs::create_dir_all(origin.join("target")).unwrap();
    fs::write(origin.join("target/tracked"), "theirs\n").unwrap();
    real_git(&origin, &["add", "--force", "target/tracked"]);
    real_git(&origin, &["commit", "--quiet", "-m", "Track."]);
    // And one with a file where the others' build output goes.
    real_git(&origin, &["switch", "--quiet", "-c", "filed", "main"]);
    fs::write(origin.join("target"), "a file\n").unwrap();
    real_git(&origin, &["add", "target"]);
    real_git(&origin, &["commit", "--quiet", "-m", "File."]);
    real_git(&origin, &["switch", "--quiet", "main"]);
    let context = Registry::new().context(root);
    let mut downstream = repository("downstream", origin.to_str().unwrap());
    let path = checkout(&context, &downstream).expect("clone main");
    let bin = root.join("bin");
    fs::create_dir_all(&bin).unwrap();
    crate::test_support::install_failing_git(&bin);
    environment.prepend_path(&bin);
    environment.set("BAKE_TEST_REAL_GIT", &real);
    let git_log = root.join("git.log");
    environment.set("BAKE_TEST_GIT_LOG", &git_log);
    // As a checkout cloned by bake-test 0.4.0 and switched by hand.
    real_git(&path, &["config", "--unset", "bake-test.branch"]);
    real_git(&path, &["switch", "--quiet", "feature"]);
    let kept = |downstream: &ExternalRepository, work: &str| {
        fs::write(&git_log, "").unwrap();
        checkout(&context, downstream).expect(work);
        assert_eq!(
            real_git(&path, &["symbolic-ref", "--short", "HEAD"]),
            "feature",
            "{work}"
        );
        assert_eq!(recorded(&path), None, "{work}");
        let calls = fs::read_to_string(&git_log).unwrap();
        assert!(
            !calls.lines().any(|call| call == "fetch"),
            "{work}: {calls}"
        );
    };

    fs::write(path.join("feature.txt"), "mine\n").unwrap();
    real_git(&path, &["commit", "--quiet", "-am", "Mine."]);
    kept(
        &downstream,
        "keep a checkout with a commit of its own on HEAD",
    );
    assert_eq!(
        fs::read_to_string(path.join("feature.txt")).unwrap(),
        "mine\n"
    );

    real_git(&path, &["reset", "--quiet", "--hard", "origin/feature"]);
    real_git(&path, &["switch", "--quiet", "main"]);
    fs::write(path.join("README.md"), "mine\n").unwrap();
    real_git(&path, &["commit", "--quiet", "-am", "Mine."]);
    real_git(&path, &["switch", "--quiet", "feature"]);
    kept(
        &downstream,
        "keep a checkout whose local branch of the entry's has a commit of its own",
    );

    real_git(
        &path,
        &["branch", "--quiet", "--force", "main", "origin/main"],
    );
    fs::write(path.join("notes.txt"), "notes\n").unwrap();
    kept(&downstream, "keep a checkout with an untracked file");
    fs::remove_file(path.join("notes.txt")).unwrap();

    // A file of the user's that Git ignores here and the entry's branch tracks.
    fs::create_dir_all(path.join("target")).unwrap();
    fs::write(path.join("target/tracked"), "mine\n").unwrap();
    downstream.branch = "tracked".to_owned();
    kept(
        &downstream,
        "keep a checkout with an ignored file that the entry's branch tracks",
    );
    assert_eq!(
        fs::read_to_string(path.join("target/tracked")).unwrap(),
        "mine\n"
    );
    environment.set("BAKE_TEST_GIT_FAIL_SUBCOMMAND", "diff");
    kept(
        &downstream,
        "keep a checkout whose files cannot be compared with the entry's branch",
    );
    environment.remove("BAKE_TEST_GIT_FAIL_SUBCOMMAND");
    fs::remove_dir_all(path.join("target")).unwrap();
    downstream.branch = "main".to_owned();

    // A directory where the entry's branch has a file is in the way for a file Git ignores in it, but not when empty.
    fs::create_dir_all(path.join("target")).unwrap();
    fs::write(path.join("target/output"), "built\n").unwrap();
    downstream.branch = "filed".to_owned();
    kept(
        &downstream,
        "keep a checkout with an ignored file where the entry's branch has a file",
    );
    environment.set("BAKE_TEST_GIT_FAIL_SUBCOMMAND", "ls-files");
    kept(
        &downstream,
        "keep a checkout whose ignored files cannot be listed",
    );
    environment.remove("BAKE_TEST_GIT_FAIL_SUBCOMMAND");
    fs::remove_file(path.join("target/output")).unwrap();
    checkout(&context, &downstream).expect("move to filed");
    assert_eq!(fs::read_to_string(path.join("target")).unwrap(), "a file\n");
    real_git(&path, &["config", "--unset", "bake-test.branch"]);

    // With nothing of its own in the way, it is fetched and moved, a path below a file it removes counting as free.
    fs::write(&git_log, "").unwrap();
    downstream.branch = "tracked".to_owned();
    checkout(&context, &downstream).expect("move to tracked");
    assert_eq!(
        real_git(&path, &["symbolic-ref", "--short", "HEAD"]),
        "tracked"
    );
    assert!(
        fs::read_to_string(&git_log)
            .unwrap()
            .lines()
            .any(|call| call == "fetch")
    );
    // A tag the checkout already has is checked before fetching too, and moved to.
    real_git(&path, &["config", "--unset", "bake-test.branch"]);
    downstream.branch = "v1".to_owned();
    checkout(&context, &downstream).expect("move to the tag");
    assert_eq!(real_git(&path, &["tag", "--points-at", "HEAD"]), "v1");

    // A name it has neither as a branch nor as a tag can only be looked up on origin.
    real_git(&path, &["config", "--unset", "bake-test.branch"]);
    downstream.branch = "missing".to_owned();
    fs::write(&git_log, "").unwrap();
    checkout(&context, &downstream).expect("keep a checkout whose entry names nothing");
    assert_eq!(real_git(&path, &["tag", "--points-at", "HEAD"]), "v1");
    assert_eq!(recorded(&path), None);
    assert!(
        fs::read_to_string(&git_log)
            .unwrap()
            .lines()
            .any(|call| call == "fetch")
    );
}
