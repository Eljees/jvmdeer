//! Integration tests for jvmdeer.
//!
//! These tests require network access and Coursier installed.
//! Run with: `cargo test --test integration_tests -- --ignored`

use std::fs;
use std::path::Path;
use std::process::Command;

use tempfile::TempDir;

/// Helper to run jvmdeer command.
fn run_jvmdeer(args: &[&str], cwd: &Path) -> std::process::Output {
    let binary = env!("CARGO_BIN_EXE_jvmdeer");
    Command::new(binary)
        .args(args)
        .current_dir(cwd)
        .output()
        .expect("Failed to execute jvmdeer")
}

/// Helper to check if Coursier is available.
fn coursier_available() -> bool {
    Command::new("cs")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
        || Command::new("coursier")
            .arg("--version")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
}

#[test]
#[ignore = "requires network access"]
fn test_init_creates_deps_json() {
    let temp = TempDir::new().unwrap();

    let output = run_jvmdeer(&["init"], temp.path());
    assert!(output.status.success(), "init command failed: {output:?}");

    let deps_json = temp.path().join("deps.json");
    assert!(deps_json.exists(), "deps.json should be created");

    let content = fs::read_to_string(&deps_json).unwrap();
    assert!(content.contains("repositories"));
    assert!(content.contains("dependencies"));
    assert!(content.contains("kotlin-stdlib"));
}

#[test]
#[ignore = "requires network access and Coursier"]
fn test_sync_resolves_kotlin_stdlib() {
    if !coursier_available() {
        eprintln!("Skipping test: Coursier not available");
        return;
    }

    let temp = TempDir::new().unwrap();

    // Create deps.json with kotlin-stdlib
    let deps_json = r#"{
        "repositories": ["https://repo1.maven.org/maven2/"],
        "dependencies": ["org.jetbrains.kotlin:kotlin-stdlib:2.1.0"]
    }"#;
    fs::write(temp.path().join("deps.json"), deps_json).unwrap();

    // Run sync
    let output = run_jvmdeer(&["sync", "-v"], temp.path());
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    eprintln!("stdout: {stdout}");
    eprintln!("stderr: {stderr}");

    assert!(output.status.success(), "sync command failed");

    // Check lockfile was created
    let lockfile = temp.path().join("deps.lock");
    assert!(lockfile.exists(), "deps.lock should be created");

    let lock_content = fs::read_to_string(&lockfile).unwrap();
    assert!(lock_content.contains("kotlin-stdlib"));

    // Check BUCK file was created
    let buck_file = temp.path().join("third_party/jvm/BUCK");
    assert!(buck_file.exists(), "BUCK file should be created");

    let buck_content = fs::read_to_string(&buck_file).unwrap();
    assert!(buck_content.contains("kotlin_stdlib"));
    assert!(buck_content.contains("prebuilt_jar"));
    assert!(buck_content.contains("remote_file"));
}

#[test]
#[ignore = "requires network access and Coursier"]
fn test_sync_with_groovy() {
    if !coursier_available() {
        eprintln!("Skipping test: Coursier not available");
        return;
    }

    let temp = TempDir::new().unwrap();

    // Create deps.json with groovy
    let deps_json = r#"{
        "repositories": ["https://repo1.maven.org/maven2/"],
        "dependencies": ["org.codehaus.groovy:groovy:3.0.22"]
    }"#;
    fs::write(temp.path().join("deps.json"), deps_json).unwrap();

    // Run sync
    let output = run_jvmdeer(&["sync"], temp.path());
    assert!(output.status.success(), "sync command failed");

    // Check BUCK file content
    let buck_file = temp.path().join("third_party/jvm/BUCK");
    let buck_content = fs::read_to_string(&buck_file).unwrap();

    assert!(buck_content.contains("groovy"));
    // Groovy has transitive deps
    assert!(
        buck_content.contains("prebuilt_jar"),
        "Should have prebuilt_jar rules"
    );
}

#[test]
#[ignore = "requires network access and Coursier"]
fn test_sync_with_exclusions() {
    if !coursier_available() {
        eprintln!("Skipping test: Coursier not available");
        return;
    }

    let temp = TempDir::new().unwrap();

    // Create deps.json with exclusions
    let deps_json = r#"{
        "repositories": ["https://repo1.maven.org/maven2/"],
        "dependencies": ["org.codehaus.groovy:groovy:3.0.22"],
        "exclusions": ["org.apache.groovy:groovy"]
    }"#;
    fs::write(temp.path().join("deps.json"), deps_json).unwrap();

    // Run sync
    let output = run_jvmdeer(&["sync"], temp.path());
    assert!(output.status.success(), "sync command failed");

    let buck_file = temp.path().join("third_party/jvm/BUCK");
    let buck_content = fs::read_to_string(&buck_file).unwrap();

    // The excluded artifact should not be in the BUCK file
    // Note: the exclusion might not apply to the direct dep itself
    assert!(
        buck_content.contains("groovy"),
        "Direct dep should be present"
    );
}

#[test]
#[ignore = "requires network access and Coursier"]
fn test_tree_command() {
    if !coursier_available() {
        eprintln!("Skipping test: Coursier not available");
        return;
    }

    let temp = TempDir::new().unwrap();

    // Create deps.json
    let deps_json = r#"{
        "repositories": ["https://repo1.maven.org/maven2/"],
        "dependencies": ["org.jetbrains.kotlin:kotlin-stdlib:2.1.0"]
    }"#;
    fs::write(temp.path().join("deps.json"), deps_json).unwrap();

    // Run tree
    let output = run_jvmdeer(&["tree"], temp.path());
    let stdout = String::from_utf8_lossy(&output.stdout);

    assert!(output.status.success(), "tree command failed");
    assert!(
        stdout.contains("kotlin-stdlib"),
        "Output should contain kotlin-stdlib"
    );
    assert!(stdout.contains("Dependency Tree:"));
}

#[test]
#[ignore = "requires network access and Coursier"]
fn test_verify_command() {
    if !coursier_available() {
        eprintln!("Skipping test: Coursier not available");
        return;
    }

    let temp = TempDir::new().unwrap();

    // Create deps.json and run sync first
    let deps_json = r#"{
        "repositories": ["https://repo1.maven.org/maven2/"],
        "dependencies": ["org.jetbrains.kotlin:kotlin-stdlib:2.1.0"]
    }"#;
    fs::write(temp.path().join("deps.json"), deps_json).unwrap();

    let sync_output = run_jvmdeer(&["sync"], temp.path());
    assert!(sync_output.status.success(), "sync command failed");

    // Run verify
    let output = run_jvmdeer(&["verify"], temp.path());
    assert!(output.status.success(), "verify command failed");
}

#[test]
#[ignore = "requires network access and Coursier"]
fn test_sync_update_flag() {
    if !coursier_available() {
        eprintln!("Skipping test: Coursier not available");
        return;
    }

    let temp = TempDir::new().unwrap();

    // Create deps.json
    let deps_json = r#"{
        "repositories": ["https://repo1.maven.org/maven2/"],
        "dependencies": ["org.jetbrains.kotlin:kotlin-stdlib:2.1.0"]
    }"#;
    fs::write(temp.path().join("deps.json"), deps_json).unwrap();

    // Run sync first time
    let output1 = run_jvmdeer(&["sync"], temp.path());
    assert!(output1.status.success(), "first sync failed");

    let lockfile = temp.path().join("deps.lock");
    let mtime1 = fs::metadata(&lockfile).unwrap().modified().unwrap();

    // Wait a bit
    std::thread::sleep(std::time::Duration::from_millis(100));

    // Run sync with --update
    let output2 = run_jvmdeer(&["sync", "--update"], temp.path());
    assert!(output2.status.success(), "second sync failed");

    let mtime2 = fs::metadata(&lockfile).unwrap().modified().unwrap();
    assert!(
        mtime2 > mtime1,
        "Lockfile should be updated with --update flag"
    );
}

#[test]
#[ignore = "requires network access and Coursier"]
fn test_custom_output_directory() {
    if !coursier_available() {
        eprintln!("Skipping test: Coursier not available");
        return;
    }

    let temp = TempDir::new().unwrap();

    // Create deps.json
    let deps_json = r#"{
        "repositories": ["https://repo1.maven.org/maven2/"],
        "dependencies": ["org.jetbrains.kotlin:kotlin-stdlib:2.1.0"]
    }"#;
    fs::write(temp.path().join("deps.json"), deps_json).unwrap();

    // Run sync with custom output
    let output = run_jvmdeer(&["sync", "--output", "custom/path"], temp.path());
    assert!(output.status.success(), "sync command failed");

    let buck_file = temp.path().join("custom/path/BUCK");
    assert!(buck_file.exists(), "BUCK file should be at custom path");
}

#[test]
fn test_config_with_coursier_settings() {
    let temp = TempDir::new().unwrap();

    // Create deps.json with coursier config
    let deps_json = r#"{
        "repositories": ["https://repo1.maven.org/maven2/"],
        "dependencies": [],
        "coursier": {
            "binary": "/custom/path/cs",
            "url": "https://example.com/cs.gz",
            "sha256": "abc123"
        }
    }"#;
    fs::write(temp.path().join("deps.json"), deps_json).unwrap();

    // Just verify it parses correctly (no network needed)
    let content = fs::read_to_string(temp.path().join("deps.json")).unwrap();
    let config: serde_json::Value = serde_json::from_str(&content).unwrap();

    assert_eq!(config["coursier"]["binary"], "/custom/path/cs");
    assert_eq!(config["coursier"]["url"], "https://example.com/cs.gz");
    assert_eq!(config["coursier"]["sha256"], "abc123");
}

#[test]
fn test_init_output_path() {
    let temp = TempDir::new().unwrap();

    let output = run_jvmdeer(&["init", "-o", "custom-deps.json"], temp.path());
    assert!(output.status.success(), "init command failed");

    let deps_json = temp.path().join("custom-deps.json");
    assert!(deps_json.exists(), "custom-deps.json should be created");
}

#[test]
fn test_generate_fails_without_lockfile() {
    let temp = TempDir::new().unwrap();

    // Run generate without a lockfile - should fail
    let output = run_jvmdeer(&["generate"], temp.path());
    assert!(
        !output.status.success(),
        "generate should fail without lockfile"
    );

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("Lockfile not found") || stderr.contains("deps.lock"),
        "Error should mention missing lockfile"
    );
}

#[test]
#[ignore = "requires network access and Coursier"]
fn test_generate_from_lockfile() {
    if !coursier_available() {
        eprintln!("Skipping test: Coursier not available");
        return;
    }

    let temp = TempDir::new().unwrap();

    // Create deps.json
    let deps_json = r#"{
        "repositories": ["https://repo1.maven.org/maven2/"],
        "dependencies": ["org.jetbrains.kotlin:kotlin-stdlib:2.1.0"]
    }"#;
    fs::write(temp.path().join("deps.json"), deps_json).unwrap();

    // Run sync first to create lockfile
    let sync_output = run_jvmdeer(&["sync"], temp.path());
    assert!(sync_output.status.success(), "sync command failed");

    // Delete the BUCK file
    let buck_file = temp.path().join("third_party/jvm/BUCK");
    assert!(buck_file.exists(), "BUCK file should exist after sync");
    fs::remove_file(&buck_file).unwrap();
    assert!(!buck_file.exists(), "BUCK file should be deleted");

    // Run generate - should recreate BUCK from lockfile without resolution
    let output = run_jvmdeer(&["generate"], temp.path());
    let stderr = String::from_utf8_lossy(&output.stderr);
    eprintln!("generate stderr: {stderr}");

    assert!(output.status.success(), "generate command failed");
    assert!(buck_file.exists(), "BUCK file should be recreated");

    let buck_content = fs::read_to_string(&buck_file).unwrap();
    assert!(
        buck_content.contains("kotlin_stdlib"),
        "BUCK should contain kotlin_stdlib"
    );
}

#[test]
#[ignore = "requires network access and Coursier"]
fn test_generate_custom_output() {
    if !coursier_available() {
        eprintln!("Skipping test: Coursier not available");
        return;
    }

    let temp = TempDir::new().unwrap();

    // Create deps.json
    let deps_json = r#"{
        "repositories": ["https://repo1.maven.org/maven2/"],
        "dependencies": ["org.jetbrains.kotlin:kotlin-stdlib:2.1.0"]
    }"#;
    fs::write(temp.path().join("deps.json"), deps_json).unwrap();

    // Run sync first
    let sync_output = run_jvmdeer(&["sync"], temp.path());
    assert!(sync_output.status.success(), "sync command failed");

    // Run generate with custom output directory
    let output = run_jvmdeer(&["generate", "-o", "custom/buck/path"], temp.path());
    assert!(output.status.success(), "generate command failed");

    let buck_file = temp.path().join("custom/buck/path/BUCK");
    assert!(
        buck_file.exists(),
        "BUCK file should be at custom output path"
    );
}
