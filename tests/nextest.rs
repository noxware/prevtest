use std::{fs, path::Path, process::Command};

#[test]
fn cache_lifecycle() {
    let project = tempfile::tempdir().unwrap();
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/project");
    fs::create_dir(project.path().join("src")).unwrap();
    fs::create_dir(project.path().join("tests")).unwrap();
    for file in [
        "Cargo.toml",
        "Cargo.lock",
        "prevtest.toml",
        "src/main.rs",
        "tests/inputs.rs",
        "greeting.txt",
        "number.txt",
    ] {
        fs::copy(fixture.join(file), project.path().join(file)).unwrap();
    }
    let config = project.path().join("nextest.toml");
    let executions = project.path().join("executions");
    let greeting = project.path().join("greeting.txt");

    fs::write(
        &config,
        format!(
            include_str!("fixtures/nextest.toml.in"),
            prevtest = env!("CARGO_BIN_EXE_prevtest")
        ),
    )
    .unwrap();

    let mut cmd = Command::new(env!("CARGO"));
    cmd.current_dir(project.path())
        .args([
            "nextest",
            "run",
            "--offline",
            "--locked",
            "--profile",
            "default",
            "--config-file",
        ])
        .arg(&config)
        .args(["--no-fail-fast", "--success-output", "immediate"])
        .env("CARGO_TARGET_DIR", project.path().join("target"))
        .env_remove("EXPECTED_GREETING")
        .env_remove("NEXTEST_RUN_WRAPPER_REPORT")
        .env_remove("PREVTEST_TIMINGS_FILE")
        .env_remove("PREVTEST_CACHE_DIR")
        .env_remove("PREVTEST_STATE_DIR")
        .env_remove("PREVTEST_FORCE");

    // Cold cache, then both results reused.
    check_run(&mut cmd, &executions, true, 1, 1);
    check_run(&mut cmd, &executions, true, 1, 1);

    // Editing a declared input reruns only its consumer.
    fs::write(&greeting, "goodbye\n").unwrap();
    check_run(&mut cmd, &executions, false, 2, 1);

    // Force bypasses both the miss and the hit.
    cmd.env("PREVTEST_FORCE", "1");
    check_run(&mut cmd, &executions, false, 3, 2);
    cmd.env_remove("PREVTEST_FORCE");

    // A missing input fails the wrapper before it launches the test.
    fs::remove_file(&greeting).unwrap();
    let log = check_run(&mut cmd, &executions, false, 3, 2);
    assert!(log.contains("reading declared input greeting.txt"), "{log}");
    fs::write(&greeting, "hello\n").unwrap();
    check_run(&mut cmd, &executions, true, 3, 2);

    // Changing only the helper executable invalidates its consumer.
    let helper = project.path().join("src/main.rs");
    let code = fs::read_to_string(&helper).unwrap();
    fs::write(&helper, code.replace("print!", "println!")).unwrap();
    check_run(&mut cmd, &executions, true, 3, 3);

    // Unset, empty and distinct values have separate keys for reads_greeting.
    cmd.env("EXPECTED_GREETING", "");
    check_run(&mut cmd, &executions, false, 4, 3);
    cmd.env("EXPECTED_GREETING", "hello");
    check_run(&mut cmd, &executions, true, 5, 3);
    cmd.env("EXPECTED_GREETING", "goodbye");
    check_run(&mut cmd, &executions, false, 6, 3);
    cmd.env_remove("EXPECTED_GREETING");
    check_run(&mut cmd, &executions, true, 6, 3);

    // A changed assertion rebuilds the binary and invalidates both cached results.
    let source = project.path().join("tests/inputs.rs");
    let code = fs::read_to_string(&source).unwrap();
    fs::write(&source, code.replace("\"hello\"", "\"goodbye\"")).unwrap();
    check_run(&mut cmd, &executions, false, 7, 4);
}

#[track_caller]
fn check_run(
    cmd: &mut Command,
    execution_log: &Path,
    success: bool,
    greeting_runs: usize,
    number_runs: usize,
) -> String {
    let output = cmd.output().unwrap();
    let log = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.status.success(), success, "{log}");
    assert!(log.contains("number: 42"), "{log}");
    assert!(log.contains("checking number"), "{log}");
    let executions = fs::read_to_string(execution_log).unwrap();
    for (name, expected) in [
        ("reads_greeting", greeting_runs),
        ("reads_number", number_runs),
    ] {
        let actual = executions.lines().filter(|line| *line == name).count();
        assert_eq!(actual, expected, "executions of {name}: {log}");
    }
    log
}
