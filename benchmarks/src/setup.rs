use crate::{
    BENCH, command,
    suite::{NextestBuild, Project, Source, Suite},
};
use anyhow::{Context, Result};
use serde::Deserialize;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

pub struct Tools {
    upstream: PathBuf,
    experimental: PathBuf,
    prevtest: PathBuf,
    nop: PathBuf,
}

impl Tools {
    pub fn build(suite: &Suite) -> Result<Self> {
        let dir = tools_dir()?;
        Ok(Self {
            upstream: install(&suite.upstream.source, "cargo-nextest", &dir)?,
            experimental: install(&suite.experimental.source, "cargo-nextest", &dir)?,
            prevtest: install(&suite.prevtest.source, "prevtest", &dir)?,
            nop: build_nop()?,
        })
    }
}

pub struct Variant<'a> {
    pub name: &'static str,
    pub nextest_executable: &'a Path,
    pub nextest_config_file: Option<PathBuf>,
    pub data_dir: Option<PathBuf>,
    pub expect_reporting: bool,
}

pub struct PreparedProject<'a> {
    pub project: &'a Project,
    pub checkout: PathBuf,
    pub target: PathBuf,
    pub edit: PathBuf,
    pub logs: PathBuf,
    pub variants: Vec<Variant<'a>>,
}

pub fn prepare<'a>(
    project: &'a Project,
    suite: &Suite,
    tools: &'a Tools,
    work: &Path,
    results: &Path,
) -> Result<PreparedProject<'a>> {
    fs::create_dir(results)?;
    let logs = results.join("logs");
    fs::create_dir(&logs)?;
    let checkout_dir = work.join("checkout");
    checkout(&project.source, &checkout_dir)?;
    for patch in &project.patches {
        apply_patch(&checkout_dir, &suite.dir.join(patch))?;
    }

    let config_for = |name: &str, wrapper: &Path| -> Result<PathBuf> {
        let file = format!("{name}.toml");
        let path = work.join(&file);
        wrapper_config(&checkout_dir, wrapper, &path)?;
        fs::copy(path, results.join(&file))?;
        Ok(Path::new("..").join(file))
    };
    let nop_config = config_for("nop", &tools.nop)?;
    let prevtest_config = config_for("prevtest", &tools.prevtest)?;

    let reference = |name, nextest_executable, nextest_config_file| Variant {
        name,
        nextest_executable,
        nextest_config_file,
        data_dir: None,
        expect_reporting: false,
    };
    let cached = |name, nextest_executable, build: &NextestBuild| Variant {
        name,
        nextest_executable,
        nextest_config_file: Some(prevtest_config.clone()),
        data_dir: Some(work.join(name)),
        expect_reporting: build.wrapper_reporting,
    };
    let variants = vec![
        reference("upstream", &tools.upstream, None),
        reference("upstream + nop", &tools.upstream, Some(nop_config.clone())),
        reference("experimental + nop", &tools.experimental, Some(nop_config)),
        cached("upstream + prevtest", &tools.upstream, &suite.upstream),
        cached(
            "experimental + prevtest",
            &tools.experimental,
            &suite.experimental,
        ),
    ];
    Ok(PreparedProject {
        project,
        edit: suite.dir.join(&project.edit),
        checkout: checkout_dir,
        // The edit deliberately rebuilds a test binary.
        target: work.join("target"),
        logs,
        variants,
    })
}

fn checkout(source: &Source, dest: &Path) -> Result<()> {
    command::run(Command::new("git").args(["init", "-q"]).arg(dest))?;
    command::run(Command::new("git").current_dir(dest).args([
        "fetch",
        "-q",
        "--depth=1",
        &source.repo,
        &source.rev,
    ]))?;
    command::run(Command::new("git").current_dir(dest).args([
        "checkout",
        "-q",
        "--detach",
        &source.rev,
    ]))
}

fn install(source: &Source, package: &str, tools: &Path) -> Result<PathBuf> {
    let root = tools.join(&source.rev);
    command::run(
        Command::new("cargo")
            .args([
                "install",
                "--locked",
                "--git",
                &source.repo,
                "--rev",
                &source.rev,
                "--root",
            ])
            .arg(&root)
            .arg(package),
    )?;
    Ok(root.join("bin").join(package))
}

fn tools_dir() -> Result<PathBuf> {
    #[derive(Deserialize)]
    struct Metadata {
        target_directory: PathBuf,
    }
    let metadata = command::output(Command::new("cargo").current_dir(BENCH).args([
        "metadata",
        "--format-version",
        "1",
        "--no-deps",
        "--locked",
    ]))?;
    let metadata: Metadata = serde_json::from_str(&metadata)?;
    // A tool cached by cargo install may outlive its compiler.
    let compiler = command::output(Command::new("rustc").arg("-vV"))?;
    Ok(metadata
        .target_directory
        .join("prevtest-bench/tools")
        .join(blake3::hash(compiler.as_bytes()).to_hex().as_str()))
}

fn build_nop() -> Result<PathBuf> {
    let artifacts = command::output(Command::new("cargo").current_dir(BENCH).args([
        "build",
        "--release",
        "--locked",
        "--bin",
        "prevtest-bench-nop",
        "--message-format=json",
    ]))?;
    for line in artifacts.lines() {
        let msg: serde_json::Value = serde_json::from_str(line)?;
        if let Some(path) = msg["executable"].as_str() {
            return Ok(path.into());
        }
    }
    anyhow::bail!("Cargo did not report the nop executable")
}

pub fn apply_patch(project: &Path, patch: &Path) -> Result<()> {
    command::run(
        Command::new("git")
            .current_dir(project)
            .arg("apply")
            .arg(patch.canonicalize()?),
    )
}

fn wrapper_config(project: &Path, wrapper: &Path, dest: &Path) -> Result<()> {
    let path = project.join(".config/nextest.toml");
    let mut config = if path.try_exists()? {
        toml::from_str::<toml::Table>(&fs::read_to_string(path)?)?
    } else {
        toml::Table::new()
    };
    let features = config
        .entry("experimental")
        .or_insert_with(|| toml::Value::Array(vec![]))
        .as_array_mut()
        .context("invalid experimental feature list")?;
    let feature = toml::Value::String("wrapper-scripts".into());
    if !features.contains(&feature) {
        features.push(feature);
    }
    let cmd = serde_json::to_string(&[wrapper])?;
    let base = toml::to_string(&config)?;
    let text = format!(
        r#"{base}
[scripts.wrapper.prevtest-benchmark]
command = {cmd}
target-runner = "overrides-wrapper"

[[profile.default.scripts]]
filter = "all()"
run-wrapper = "prevtest-benchmark"
"#
    );
    fs::write(dest, text)?;
    Ok(())
}
