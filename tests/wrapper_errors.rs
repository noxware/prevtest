use rusqlite::Connection;
use std::{
    path::Path,
    process::{Command, Output},
};

fn wrapper(workspace: &Path) -> Command {
    wrapper_with_args(workspace, &[])
}

fn wrapper_with_args(workspace: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_prevtest"));
    cmd.current_dir(workspace)
        .env_clear()
        .env("NEXTEST_WORKSPACE_ROOT", workspace)
        .env("NEXTEST_EXECUTION_MODE", "process-per-test")
        .env("NEXTEST_RUN_ID", "test-run")
        .env("NEXTEST_PROFILE", "default")
        .env("NEXTEST_BINARY_ID", "example")
        .env("NEXTEST_TEST_NAME", "example_test")
        .env("TEST_EXIT", "0")
        .args(args)
        .args(["/bin/sh", "-c", r#"echo executed; exit "$TEST_EXIT""#]);

    cmd
}

fn cached_test(workspace: &Path) -> (Command, Connection) {
    let mut cmd = wrapper(workspace);
    let first = cmd.output().unwrap();
    assert!(first.status.success(), "{first:?}");

    let cache = Connection::open(workspace.join(".prevtest/cache/cache.sqlite3")).unwrap();

    (cmd, cache)
}

#[track_caller]
fn assert_wrapper_error(output: &Output, message: &str) {
    assert_eq!(output.status.code(), Some(125), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(message), "{stderr}");
}

#[test]
fn unavailable_storage_stops_execution_even_with_force() {
    let project = tempfile::tempdir().unwrap();
    let file = project.path().join("not-a-directory");
    std::fs::write(&file, "").unwrap();

    for var in ["PREVTEST_CACHE_DIR", "PREVTEST_STATE_DIR"] {
        let output = wrapper(project.path())
            .env(var, &file)
            .env("PREVTEST_FORCE", "1")
            .output()
            .unwrap();

        assert_wrapper_error(&output, "not-a-directory");
        assert!(output.stdout.is_empty());
    }
}

#[test]
fn failed_sandbox_setup_does_not_run_the_test() {
    let project = tempfile::tempdir().unwrap();
    std::fs::write(
        project.path().join("prevtest.toml"),
        "[profile.default]\nsandbox = true",
    )
    .unwrap();

    let output = wrapper(project.path())
        .env("TMPDIR", project.path().join("missing"))
        .output()
        .unwrap();
    assert_wrapper_error(&output, "creating sandbox temp directory");
    assert!(output.stdout.is_empty());
}

#[test]
fn failed_lookup_does_not_run_the_test() {
    let project = tempfile::tempdir().unwrap();
    let (mut cmd, cache) = cached_test(project.path());
    cache.execute("DROP TABLE passed_test_results", []).unwrap();

    let output = cmd.output().unwrap();
    assert_wrapper_error(&output, "no such table");
    assert!(output.stdout.is_empty());
}

#[test]
fn failed_invalidation_overrides_the_test_exit_code() {
    let project = tempfile::tempdir().unwrap();
    let (mut cmd, cache) = cached_test(project.path());
    cache
        .execute_batch(
            "CREATE TRIGGER block_delete BEFORE DELETE ON passed_test_results
             BEGIN SELECT RAISE(ABORT, 'delete blocked'); END;",
        )
        .unwrap();

    let output = cmd
        .env("PREVTEST_FORCE", "1")
        .env("TEST_EXIT", "1")
        .output()
        .unwrap();
    assert_wrapper_error(&output, "delete blocked");
    assert_eq!(output.stdout, b"executed\n");
}

#[test]
fn cache_update_error_after_a_passing_test() {
    let project = tempfile::tempdir().unwrap();
    let (mut cmd, cache) = cached_test(project.path());
    cache
        .execute_batch(
            "CREATE TRIGGER block_update BEFORE UPDATE ON passed_test_results
             BEGIN SELECT RAISE(ABORT, 'update blocked'); END;",
        )
        .unwrap();

    let output = cmd.env("PREVTEST_FORCE", "1").output().unwrap();
    assert_wrapper_error(&output, "update blocked");
    assert_eq!(output.stdout, b"executed\n");
}

#[test]
fn report_write_error_on_cache_hits_and_forced_runs() {
    for var in ["NEXTEST_RUN_WRAPPER_REPORT", "PREVTEST_REPORT_FILE"] {
        let project = tempfile::tempdir().unwrap();
        let (mut cmd, _) = cached_test(project.path());
        let report = project.path().join("missing/report.json");
        cmd.env(var, &report);

        let hit = cmd.output().unwrap();
        assert_wrapper_error(&hit, report.to_str().unwrap());

        let forced = cmd.env("PREVTEST_FORCE", "1").output().unwrap();
        assert_wrapper_error(&forced, report.to_str().unwrap());
    }
}

#[cfg(not(feature = "timings"))]
#[test]
fn builds_without_timings_ignore_the_timings_file() {
    let project = tempfile::tempdir().unwrap();
    let timings = project.path().join("missing/timings.json");

    let output = wrapper(project.path())
        .env("PREVTEST_TIMINGS_FILE", &timings)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"executed\n");
    assert!(output.stderr.is_empty());
}

#[cfg(feature = "timings")]
#[test]
fn timings_write_error_after_a_passing_test() {
    let project = tempfile::tempdir().unwrap();
    let workspace = project.path().canonicalize().unwrap();
    let package = workspace.join("nested");
    let timings = workspace.join("missing/timings.json");
    std::fs::create_dir(&package).unwrap();

    let output = wrapper_with_args(&workspace, &["--timings-file", "missing/timings.json"])
        .current_dir(package)
        .env("PREVTEST_TIMINGS_FILE", "ignored.json")
        .output()
        .unwrap();
    assert_wrapper_error(&output, timings.to_str().unwrap());
    assert_eq!(output.stdout, b"executed\n");
}

#[cfg(feature = "timings")]
#[test]
fn a_timings_error_preserves_the_original_wrapper_error() {
    let project = tempfile::tempdir().unwrap();
    let report = project.path().join("missing/report.json");
    let timings = project.path().join("missing/timings.json");

    let output = wrapper(project.path())
        .env("NEXTEST_RUN_WRAPPER_REPORT", &report)
        .env("PREVTEST_TIMINGS_FILE", &timings)
        .output()
        .unwrap();
    assert_wrapper_error(&output, report.to_str().unwrap());
    assert_wrapper_error(&output, timings.to_str().unwrap());
}
