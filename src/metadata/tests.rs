// Released under the MIT License.
// Copyright, 2026, by Samuel Williams.

use super::{
    can_skip_documentation_tests, parse_packages, parse_workspace, publishable_to_crates_io,
    read_external_repositories, read_workspace, required_string, target_directory,
};
use crate::test_support::{Environment, TemporaryDirectory};
use bake::Registry;
use serde_json::Value;
use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};

fn package_with_targets(name: &str, kinds: &[&[&str]]) -> Value {
    let targets: Vec<_> = kinds.iter().map(|kind| json!({"kind": kind})).collect();
    json!({"id": format!("{name}-id"), "name": name, "targets": targets})
}

fn workspace_of(members: &[Value], dependencies: &[Value]) -> Value {
    let identifiers: Vec<_> = members.iter().map(|member| member["id"].clone()).collect();
    let packages: Vec<_> = members.iter().chain(dependencies).cloned().collect();
    json!({"workspace_members": identifiers, "packages": packages})
}

#[test]
fn skips_documentation_tests_only_for_selections_without_a_library() {
    let binaries = workspace_of(
        &[
            package_with_targets("tool", &[&["bin"]]),
            package_with_targets("plugin", &[&["cdylib"]]),
            package_with_targets("dynamic", &[&["dylib"], &["bin"]]),
        ],
        &[package_with_targets("dependency", &[&["lib"]])],
    );
    assert!(can_skip_documentation_tests(&binaries, None));
    assert!(can_skip_documentation_tests(&binaries, Some("tool")));
    // Unresolved selections, such as a dependency or a package specification, are left to Cargo.
    assert!(!can_skip_documentation_tests(&binaries, Some("dependency")));
    assert!(!can_skip_documentation_tests(&binaries, Some("tool@0.1.0")));

    for kinds in [
        &["lib"][..],
        &["rlib"],
        &["proc-macro"],
        &["cdylib", "rlib"],
    ] {
        let workspace = workspace_of(
            &[
                package_with_targets("tool", &[&["bin"]]),
                package_with_targets("library", &[kinds]),
            ],
            &[],
        );
        assert!(!can_skip_documentation_tests(&workspace, None), "{kinds:?}");
        assert!(!can_skip_documentation_tests(&workspace, Some("library")));
        assert!(can_skip_documentation_tests(&workspace, Some("tool")));
    }

    // Cargo runs documentation tests for an explicit `--doc` even when the library sets `doctest = false`.
    let disabled = json!({
        "workspace_members": ["library-id"],
        "packages": [{"id": "library-id", "name": "library", "targets": [{"kind": ["lib"], "doctest": false}]}]
    });
    assert!(!can_skip_documentation_tests(&disabled, None));

    assert!(!can_skip_documentation_tests(&workspace_of(&[], &[]), None));
    assert!(!can_skip_documentation_tests(&json!({}), None));
    assert!(!can_skip_documentation_tests(
        &json!({"workspace_members": []}),
        None
    ));
}

#[test]
fn normalizes_and_sorts_external_repositories() {
    let metadata = json!({
        "metadata": {
            "bake": {
                "test": {
                    "external": [
                        {"repository": "socketry/zeta", "branch": "next"},
                        {"repository": "https://github.com/socketry/alpha.git"}
                    ]
                }
            }
        }
    });

    let repositories = read_external_repositories(&metadata, Path::new("."))
        .expect("valid external repository metadata");

    assert_eq!(repositories.len(), 2);
    assert_eq!(repositories[0].name, "alpha");
    assert_eq!(repositories[0].branch, "main");
    assert_eq!(
        repositories[0].repository,
        "https://github.com/socketry/alpha.git"
    );
    assert_eq!(repositories[1].name, "zeta");
    assert_eq!(repositories[1].branch, "next");
    assert_eq!(
        repositories[1].repository,
        "https://github.com/socketry/zeta"
    );
}

#[test]
fn rejects_checkout_names_that_escape_external_directory() {
    let metadata = json!({
        "metadata": {
            "bake": {
                "test": {
                    "external": [
                        {"repository": "socketry/example", "name": "../outside"}
                    ]
                }
            }
        }
    });

    assert!(read_external_repositories(&metadata, Path::new(".")).is_err());
}

fn package(id: &str, name: &str, publish: Option<Value>, manifest_path: &Path) -> Value {
    let mut package = json!({
        "id": id,
        "name": name,
        "version": "0.1.0",
        "manifest_path": manifest_path,
    });
    if let Some(publish) = publish {
        package["publish"] = publish;
    }
    package
}

fn valid_workspace(root: &Path) -> Value {
    json!({
        "workspace_root": root,
        "workspace_members": ["zeta-id", "alpha-id", "private-id", "restricted-id", "crates-io-id"],
        "packages": [
            package("zeta-id", "zeta", None, Path::new("/workspace/zeta/Cargo.toml")),
            package("alpha-id", "alpha", Some(Value::Bool(true)), Path::new("/workspace/alpha/Cargo.toml")),
            package("private-id", "private", Some(Value::Bool(false)), Path::new("/workspace/private/Cargo.toml")),
            package("restricted-id", "restricted", Some(json!(["other-registry"])), Path::new("/workspace/restricted/Cargo.toml")),
            package("tool-id", "tool", None, Path::new("/workspace/tool/Cargo.toml")),
            package("crates-io-id", "allowed", Some(json!(["other-registry", "crates-io"])), Path::new("/workspace/allowed/Cargo.toml")),
            package("invalid-publish-id", "invalid-publish", Some(json!({})), Path::new("/workspace/invalid/Cargo.toml"))
        ]
    })
}

#[test]
fn filters_and_sorts_workspace_packages() {
    let metadata = valid_workspace(Path::new("/workspace"));
    let workspace = parse_workspace(&metadata).expect("valid workspace metadata");

    assert_eq!(
        workspace
            .packages
            .iter()
            .map(|package| package.name.as_str())
            .collect::<Vec<_>>(),
        ["allowed", "alpha", "zeta"]
    );
    assert!(workspace.external_repositories.is_empty());
    assert_eq!(workspace.packages[0].version, "0.1.0");
    assert_eq!(
        workspace.packages[0].manifest_path,
        PathBuf::from("/workspace/allowed/Cargo.toml")
    );
}

#[test]
fn reads_workspace_metadata_through_cargo() {
    let _environment = Environment::new();
    let temporary_directory = TemporaryDirectory::new();
    let fake_cargo = crate::test_support::install_fake_cargo(temporary_directory.path());
    let log_path = temporary_directory.path().join("cargo.log");
    let metadata_path = temporary_directory.path().join("metadata.json");
    fs::write(&log_path, "").expect("create Cargo log");
    fs::write(
        &metadata_path,
        valid_workspace(temporary_directory.path()).to_string(),
    )
    .expect("write Cargo metadata fixture");
    _environment.set("CARGO", fake_cargo);
    _environment.set("BAKE_TEST_CARGO_LOG", &log_path);
    _environment.set("BAKE_TEST_WORKSPACE_METADATA", &metadata_path);

    let context = Registry::new().context(temporary_directory.path());
    let workspace = read_workspace(&context).expect("read workspace metadata");
    assert_eq!(workspace.packages.len(), 3);
    assert!(
        fs::read_to_string(log_path)
            .expect("read Cargo invocation")
            .contains("metadata --format-version 1 --no-deps")
    );

    fs::write(&metadata_path, "not JSON").expect("write invalid Cargo metadata");
    assert!(
        read_workspace(&context)
            .expect_err("invalid Cargo metadata should fail")
            .to_string()
            .contains("could not parse Cargo metadata")
    );

    _environment.set("BAKE_TEST_METADATA_EXIT", "7");
    assert!(
        read_workspace(&context)
            .expect_err("Cargo metadata command failures should propagate")
            .to_string()
            .contains("cargo metadata failed")
    );

    _environment.set("BAKE_TEST_METADATA_EXIT", "0");
    let invalid_external = json!({
        "workspace_root": temporary_directory.path(),
        "workspace_members": [],
        "packages": [],
        "metadata": {"bake": {"test": {"external": "invalid"}}}
    });
    fs::write(&metadata_path, invalid_external.to_string())
        .expect("write invalid external repository metadata");
    assert!(
        read_workspace(&context)
            .expect_err("external repository metadata should be validated")
            .to_string()
            .contains("must be an array")
    );
}

#[test]
fn rejects_invalid_workspace_metadata_shapes() {
    let root = "/workspace";
    let invalid_documents = [
        (json!({}), "workspace root"),
        (json!({"workspace_root": root}), "workspace members"),
        (
            json!({"workspace_root": root, "workspace_members": "bad"}),
            "workspace members",
        ),
        (
            json!({"workspace_root": root, "workspace_members": [1]}),
            "member was not a string",
        ),
        (
            json!({"workspace_root": root, "workspace_members": [], "packages": "bad"}),
            "did not contain packages",
        ),
    ];

    for (metadata, expected) in invalid_documents {
        let error = parse_workspace(&metadata).expect_err("invalid metadata should fail");
        assert!(error.to_string().contains(expected), "{error}");
    }

    for field in ["id", "name", "version", "manifest_path"] {
        let mut package = json!({
            "id": "package-id",
            "name": "package",
            "version": "0.1.0",
            "manifest_path": "/workspace/package/Cargo.toml"
        });
        package.as_object_mut().unwrap().remove(field);
        let metadata = json!({
            "workspace_root": "/workspace",
            "workspace_members": ["package-id"],
            "packages": [package]
        });
        let error = parse_workspace(&metadata).expect_err("missing package field should fail");
        assert!(error.to_string().contains(field), "{error}");
    }

    let duplicate_packages = json!({
        "workspace_root": "/workspace",
        "workspace_members": ["one", "two"],
        "packages": [
            package("one", "duplicate", None, Path::new("/workspace/one/Cargo.toml")),
            package("two", "duplicate", None, Path::new("/workspace/two/Cargo.toml"))
        ]
    });
    assert!(
        parse_workspace(&duplicate_packages)
            .expect_err("duplicate package names should fail")
            .to_string()
            .contains("more than one crates.io package")
    );
}

#[test]
fn publish_rules_accept_only_crates_io_publishable_packages() {
    assert!(publishable_to_crates_io(&json!({})));
    assert!(publishable_to_crates_io(&json!({"publish": null})));
    assert!(publishable_to_crates_io(&json!({"publish": true})));
    assert!(!publishable_to_crates_io(&json!({"publish": false})));
    assert!(publishable_to_crates_io(&json!({"publish": ["crates-io"]})));
    assert!(!publishable_to_crates_io(&json!({"publish": ["other", 1]})));
    assert!(!publishable_to_crates_io(&json!({"publish": "invalid"})));
}

#[test]
fn uses_root_package_metadata_when_workspace_metadata_is_absent() {
    let root = Path::new("/workspace");
    let metadata = json!({
        "packages": [{
            "manifest_path": "/workspace/Cargo.toml",
            "metadata": {"bake": {"test": {"external": [
                {"repository": "socketry/project"}
            ]}}}
        }]
    });

    let repositories =
        read_external_repositories(&metadata, root).expect("read root package external metadata");
    assert_eq!(repositories.len(), 1);
    assert_eq!(repositories[0].name, "project");

    let no_metadata = json!({"packages": []});
    assert!(
        read_external_repositories(&no_metadata, root)
            .expect("missing external metadata is empty")
            .is_empty()
    );

    let unrelated_root = json!({"packages": [{"manifest_path": "/other/Cargo.toml"}]});
    assert!(
        read_external_repositories(&unrelated_root, root)
            .expect("unrelated root package has no external metadata")
            .is_empty()
    );

    let missing_context = [
        json!({}),
        json!({"packages": "invalid"}),
        json!({"packages": [{"manifest_path": "/workspace/Cargo.toml"}]}),
        json!({"packages": [{"manifest_path": "/workspace/Cargo.toml", "metadata": {}}]}),
        json!({"packages": [{"manifest_path": "/workspace/Cargo.toml", "metadata": {"bake": {}}}]}),
        json!({"packages": [{"manifest_path": "/workspace/Cargo.toml", "metadata": {"bake": {"test": {}}}}]}),
    ];
    for metadata in missing_context {
        assert!(
            read_external_repositories(&metadata, root)
                .expect("missing root package context means no external tests")
                .is_empty()
        );
    }
}

#[test]
fn rejects_invalid_external_repository_metadata() {
    let invalid_documents = [
        (
            json!({"metadata": {"bake": {"test": {"external": "bad"}}}}),
            "must be an array",
        ),
        (
            json!({"metadata": {"bake": {"test": {"external": [{"branch": "main"}]}}}}),
            "repository",
        ),
        (
            json!({"metadata": {"bake": {"test": {"external": [{"repository": "owner/repo", "branch": 1}]}}}}),
            "branch must be a string",
        ),
        (
            json!({"metadata": {"bake": {"test": {"external": [{"repository": "owner/repo", "branch": ""}]}}}}),
            "branch must be nonempty",
        ),
        (
            json!({"metadata": {"bake": {"test": {"external": [{"repository": "owner/repo", "branch": "-main"}]}}}}),
            "cannot start with a hyphen",
        ),
        (
            json!({"metadata": {"bake": {"test": {"external": [{"repository": "owner/repo", "branch": "bad\nbranch"}]}}}}),
            "control characters",
        ),
        (
            json!({"metadata": {"bake": {"test": {"external": [{"repository": "owner/repo", "name": 1}]}}}}),
            "name must be a string",
        ),
        (
            json!({"metadata": {"bake": {"test": {"external": [{"repository": "owner/repo", "name": "bad/name"}]}}}}),
            "checkout names may contain only",
        ),
        (
            json!({"metadata": {"bake": {"test": {"external": [{"repository": "owner/repo", "name": ".."}]}}}}),
            "checkout names may contain only",
        ),
        (
            json!({"metadata": {"bake": {"test": {"external": [{"repository": "owner/repo", "name": "--"}]}}}}),
            "cannot start with a hyphen",
        ),
        (
            json!({"metadata": {"bake": {"test": {"external": [{"repository": "owner/-repo"}]}}}}),
            "cannot start with a hyphen",
        ),
        (
            json!({"metadata": {"bake": {"test": {"external": [{"repository": "https://"}]}}}}),
            "could not derive a checkout name",
        ),
        (
            json!({"metadata": {"bake": {"test": {"external": [{"repository": "repository"}]}}}}),
            "Git URL or use owner/repository",
        ),
        (
            json!({"metadata": {"bake": {"test": {"external": [{"repository": "/repository"}]}}}}),
            "invalid owner/repository",
        ),
        (
            json!({"metadata": {"bake": {"test": {"external": [{"repository": "-owner/repository"}]}}}}),
            "invalid owner/repository",
        ),
        (
            json!({"metadata": {"bake": {"test": {"external": [{"repository": "owner/repo/extra"}]}}}}),
            "invalid owner/repository",
        ),
        (
            json!({"metadata": {"bake": {"test": {"external": [{"repository": "owner/.."}]}}}}),
            "checkout names may contain only",
        ),
        (
            json!({"metadata": {"bake": {"test": {"external": [{"repository": "owner/repo", "name": "same"}, {"repository": "other/repo", "name": "same"}]}}}}),
            "same checkout name",
        ),
    ];

    for (metadata, expected) in invalid_documents {
        let error = read_external_repositories(&metadata, Path::new("/workspace"))
            .expect_err("invalid external metadata should fail");
        assert!(error.to_string().contains(expected), "{error}");
    }
}

#[test]
fn preserves_supported_clone_urls_and_requires_nonempty_strings() {
    for repository in [
        "https://example.com/repo.git",
        "http://example.com/repo.git",
        "ssh://example.com/repo.git",
        "git://example.com/repo.git",
        "git@example.com:repo.git",
        "file:///tmp/repo.git",
    ] {
        let metadata = json!({
            "metadata": {"bake": {"test": {"external": [{"repository": repository}]}}}
        });
        let repositories = read_external_repositories(&metadata, Path::new("."))
            .expect("preserve a supported Git URL");
        assert_eq!(repositories[0].repository, repository);
    }

    for value in [json!({}), json!({"repository": ""})] {
        let metadata = json!({"metadata": {"bake": {"test": {"external": [value]}}}});
        assert!(
            read_external_repositories(&metadata, Path::new("."))
                .expect_err("missing repository should fail")
                .to_string()
                .contains("repository")
        );
    }

    assert!(required_string(&json!({"name": ""}), "name", "entry").is_err());
}

fn external(entries: Value) -> Value {
    json!({"metadata": {"bake": {"test": {"external": entries}}}})
}

#[test]
fn reads_consumer_coverage_settings_of_external_repositories() {
    let metadata = external(json!([
        {"repository": "socketry/plain"},
        {"repository": "socketry/one-run", "arguments": ["--package", "client"], "patch": ["plain"]},
        {
            "repository": "socketry/runs",
            "arguments": [["--workspace"], [], ["--no-default-features"]],
            "patch": ["plain", "one-run"],
            "coverage": true
        },
        {"repository": "socketry/left-out", "coverage": false}
    ]));
    let repositories = read_external_repositories(&metadata, Path::new("."))
        .expect("valid consumer coverage settings");
    let names: Vec<_> = repositories
        .iter()
        .map(|repository| repository.name.as_str())
        .collect();
    assert_eq!(names, ["left-out", "one-run", "plain", "runs"]);

    let [left_out, one_run, plain, runs] = &repositories[..] else {
        unreachable!("four repositories were configured");
    };
    assert!(!left_out.coverage);
    assert!(plain.coverage && plain.patch.is_empty() && plain.coverage_runs.is_none());
    assert_eq!(one_run.patch, ["plain"]);
    assert_eq!(
        one_run.coverage_runs,
        Some(vec![vec!["--package".to_owned(), "client".to_owned()]])
    );
    assert_eq!(runs.patch, ["plain", "one-run"]);
    assert_eq!(
        runs.coverage_runs,
        Some(vec![
            vec!["--workspace".to_owned()],
            vec![],
            vec!["--no-default-features".to_owned()]
        ])
    );
}

#[test]
fn accepts_selection_options_and_anything_after_the_test_binaries_separator() {
    let repositories = read_external_repositories(
        &external(json!([{"repository": "o/a", "arguments": ["--lib", "--", "--json"]}])),
        Path::new("."),
    )
    .expect("flags after -- go to the test binaries");
    assert_eq!(
        repositories[0].coverage_runs,
        Some(vec![vec![
            "--lib".to_owned(),
            "--".to_owned(),
            "--json".to_owned()
        ]])
    );

    // Every allowed option, and values that share a subcommand's or an option's name.
    let run = [
        "--workspace",
        "--all-targets",
        "--lib",
        "--bins",
        "--tests",
        "--examples",
        "--benches",
        "--all-features",
        "--no-default-features",
        "-r",
        "--release",
        "--locked",
        "--frozen",
        "--offline",
        "-p",
        "client",
        "-p",
        "app*",
        "--package=report",
        "--exclude",
        "clean",
        "-F",
        "a b",
        "--features=c",
        "--bin",
        "server",
        "--test",
        "show-env",
        "--example=demo",
        "--bench",
        "speed",
        "--profile",
        "coverage",
        "--exclude-from-test=bench",
        "--",
        "--no-run",
    ];
    let repositories = read_external_repositories(
        &external(json!([{"repository": "o/a", "arguments": &run[..]}])),
        Path::new("."),
    )
    .expect("every allowed option");
    assert_eq!(
        repositories[0].coverage_runs,
        Some(vec![
            run.iter().map(|argument| (*argument).to_owned()).collect()
        ])
    );
}

#[test]
fn rejects_invalid_consumer_coverage_settings() {
    let invalid = [
        (
            json!([{"repository": "o/a", "patch": "b"}]),
            "patch must be an array of checkout names",
        ),
        (
            json!([{"repository": "o/a", "patch": [1]}]),
            "patch must be an array of checkout names",
        ),
        (
            json!([{"repository": "o/a", "patch": ["a"]}]),
            "names itself in patch",
        ),
        (
            json!([{"repository": "o/a", "patch": ["b", "b"]}, {"repository": "o/b"}]),
            "names \"b\" in patch more than once",
        ),
        (
            json!([{"repository": "o/a", "patch": ["missing"]}, {"repository": "o/b"}]),
            "not the checkout name of a configured external repository",
        ),
        (
            json!([{"repository": "o/a", "coverage": "no"}]),
            "coverage must be a boolean",
        ),
        (
            json!([{"repository": "o/a", "arguments": "--workspace"}]),
            "arguments must be a nonempty array",
        ),
        (
            json!([{"repository": "o/a", "arguments": []}]),
            "arguments must be a nonempty array",
        ),
        (
            json!([{"repository": "o/a", "arguments": ["--workspace", ["--all-features"]]}]),
            "arguments must be a nonempty array",
        ),
        (
            json!([{"repository": "o/a", "arguments": [["--workspace", 1]]}]),
            "arguments must be a nonempty array",
        ),
        (
            json!([{"repository": "o/a", "patches": ["b"]}]),
            "Cargo metadata external test entry for \"o/a\" has unknown key \"patches\"; expected repository, branch, name, patch, coverage, arguments",
        ),
        (
            json!([{"repository": "o/a", "arguments": ["--workspace", "--no-run"]}]),
            "arguments cannot include \"--no-run\": before a `--`, test:coverage:consumers accepts only the options that select what is built and tested, the flags --workspace, --all-targets,",
        ),
        (
            json!([{"repository": "o/a", "arguments": [["--lib"], ["--output-path=x.json"]]}]),
            "arguments cannot include \"--output-path\":",
        ),
        (
            json!([{"repository": "o/a", "arguments": ["--fail-under-regions=90"]}]),
            "arguments cannot include \"--fail-under-regions\":",
        ),
        (
            json!([{"repository": "o/a", "arguments": [["--lib"], ["report"]]}]),
            "arguments cannot include \"report\":",
        ),
        (
            json!([{"repository": "o/a", "arguments": ["--release", "show-env"]}]),
            "arguments cannot include \"show-env\":",
        ),
        (
            json!([{"repository": "o/a", "arguments": ["nextest", "--lib"]}]),
            "arguments cannot include \"nextest\":",
        ),
        (
            json!([{"repository": "o/a", "arguments": ["-pclient"]}]),
            "arguments cannot include \"-pclient\":",
        ),
        (
            json!([{"repository": "o/a", "arguments": ["--target-dir", "shared"]}]),
            "arguments cannot include \"--target-dir\":",
        ),
        (
            json!([{"repository": "o/a", "arguments": ["--lib", "--package"]}]),
            "Cargo metadata external test entry \"a\": arguments leave \"--package\" without a value; give it one, not empty and not starting with `-` or `@`, in the next argument before any `--` or after `=`",
        ),
        (
            json!([{"repository": "o/a", "arguments": ["--package", "--", "client"]}]),
            "arguments leave \"--package\" without a value",
        ),
        (
            json!([{"repository": "o/a", "arguments": ["-p", "--no-run"]}]),
            "Cargo metadata external test entry \"a\": arguments give \"-p\" the value \"--no-run\", which starts with `-`; give it one not starting with `-` or `@`, in the next argument before any `--` or after `=`",
        ),
        (
            json!([{"repository": "o/a", "arguments": ["--lib=yes"]}]),
            "arguments give \"--lib\" a value, but it takes none",
        ),
        (
            json!([{"repository": "o/a", "arguments": ["--package="]}]),
            "Cargo metadata external test entry \"a\": arguments leave \"--package\" without a value",
        ),
        (
            json!([{"repository": "o/a", "arguments": ["-p", ""]}]),
            "arguments leave \"-p\" without a value",
        ),
        (
            json!([{"repository": "o/a", "arguments": ["--features=-x"]}]),
            "arguments give \"--features\" the value \"-x\", which starts with `-`",
        ),
        (
            json!([{"repository": "o/a", "arguments": ["--profile", "@arguments"]}]),
            "arguments give \"--profile\" the value \"@arguments\", which starts with `@`",
        ),
        (
            json!([{"repository": "o/a", "arguments": ["--features=@arguments"]}]),
            "arguments give \"--features\" the value \"@arguments\", which starts with `@`",
        ),
        (
            json!([{"repository": "o/a", "arguments": [["--lib"], ["-p", "app@0.5"]]}]),
            "Cargo metadata external test entry \"a\": arguments select the package \"app@0.5\" by a qualified specification, which can name a package outside the consumer's workspace that shares a member's name; select it by its bare name",
        ),
        (
            json!([{"repository": "o/a", "arguments": ["--package=registry+https://github.com/rust-lang/crates.io-index#app"]}]),
            "arguments select the package \"registry+https://github.com/rust-lang/crates.io-index#app\" by a qualified specification",
        ),
        (
            json!([{"repository": "o/a", "arguments": ["-p", "app@0.*"]}]),
            "arguments select the package \"app@0.*\" by a qualified specification",
        ),
        (
            json!([{"repository": "o/a", "arguments": ["--package", "app:0.5"]}]),
            "arguments select the package \"app:0.5\" by a qualified specification",
        ),
        (
            json!([{"repository": "o/a", "arguments": [""]}]),
            "arguments cannot include \"\":",
        ),
        (
            json!([{"repository": "o/a", "arguments": ["--target", "x86_64-unknown-linux-gnu"]}]),
            "arguments cannot include \"--target\":",
        ),
        (
            json!([{"repository": "o/a", "arguments": [["--workspace", "--exclude", "x"], ["--exclude=x", "--exclude-from-test", "y"]]}]),
            "arguments use \"--exclude\", which requires --workspace",
        ),
        (
            json!([{"repository": "o/a", "arguments": ["--lib", "--exclude-from-test=y"]}]),
            "arguments use \"--exclude-from-test\", which requires --workspace",
        ),
    ];
    for (entries, expected) in invalid {
        let error = read_external_repositories(&external(entries), Path::new("."))
            .expect_err("invalid consumer coverage settings should fail");
        assert!(error.to_string().contains(expected), "{error}");
    }
}

#[test]
fn reads_packages_and_the_target_directory_from_metadata() {
    let metadata = valid_workspace(Path::new("/workspace"));
    let names: Vec<_> = parse_packages(&metadata)
        .expect("valid workspace packages")
        .into_iter()
        .map(|package| package.name)
        .collect();
    assert_eq!(names, ["allowed", "alpha", "zeta"]);
    assert!(parse_packages(&json!({})).is_err());

    assert_eq!(
        target_directory(&json!({"target_directory": "/workspace/target"}))
            .expect("metadata with a target directory"),
        PathBuf::from("/workspace/target")
    );
    assert!(
        target_directory(&json!({}))
            .expect_err("metadata without a target directory should fail")
            .to_string()
            .contains("did not contain a target directory")
    );
}
