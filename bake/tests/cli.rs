// Released under the MIT License.
// Copyright, 2026, by Samuel Williams.

use std::process::Command;

#[test]
fn executable_lists_discovered_tasks() {
    let output = Command::new(env!("CARGO_BIN_EXE_bake-test-project"))
        .arg("--list")
        .output()
        .expect("run Bake task executable");

    assert!(output.status.success());
    let output = String::from_utf8(output.stdout).expect("task listing is UTF-8");
    assert!(output.contains("agent:context:install"));
    assert!(output.contains("cargo:release"));
    assert!(output.contains("test:coverage"));
    assert!(output.contains("test:external"));
    assert!(output.contains("test:external:list"));
    assert!(output.contains("test:coverage:consumers"));
    assert!(output.contains("license:update"));
    assert!(output.contains("readme:update"));
    assert!(output.contains("releases:update"));
    assert!(output.contains("cargo:after_version_bump"));
}

/// A Cargo workspace in a fresh temporary directory, removed when dropped.
struct Fixture(std::path::PathBuf);

impl Fixture {
    fn new(name: &str, external: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("bake-test-cli-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(path.join("src")).expect("create fixture source directory");
        std::fs::write(path.join("src/lib.rs"), "").expect("write fixture library");
        std::fs::write(
            path.join("Cargo.toml"),
            format!(
                "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[workspace]\n{external}"
            ),
        )
        .expect("write fixture manifest");
        Self(path)
    }

    /// Run the task executable in the fixture, with every diagnostic enabled.
    fn run(&self, arguments: &[&str]) -> std::process::Output {
        Command::new(env!("CARGO_BIN_EXE_bake-test-project"))
            .args(arguments)
            .env("BAKE_PROJECT_ROOT", &self.0)
            .env("RUST_LOG", "trace")
            .env("CONSOLE_OUTPUT", "text")
            .output()
            .expect("run Bake task executable")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn external_list_writes_only_one_line_of_json_to_stdout() {
    let empty = Fixture::new("empty", "");
    let output = empty.run(&["test:external:list"]);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "[]\n");

    let configured = Fixture::new(
        "configured",
        "\n[[workspace.metadata.bake.test.external]]\nrepository = \"https://github.com/socketry/zeta\"\nname = \"custom.name_1-x\"\n\n[[workspace.metadata.bake.test.external]]\nrepository = \"socketry/alpha\"\n",
    );
    let output = configured.run(&["test:external:list"]);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "[\"alpha\",\"custom.name_1-x\"]\n"
    );

    // An unknown name fails on stderr, before any checkout.
    let output = configured.run(&["test:external", "--name", "missing"]);
    assert!(!output.status.success(), "{output:?}");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("no external repository has the checkout name \"missing\""),
        "{output:?}"
    );
    assert!(!configured.0.join("external").exists());
}
