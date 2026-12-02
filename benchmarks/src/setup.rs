//! Prepares the tools and project checkouts used for measurement.

use crate::{
    BENCHMARK_DIR, command,
    suite::{NextestBuild, Project, Source, Suite},
};
use anyhow::{Context, Result};
use serde::Deserialize;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

pub struct Executables {
    upstream_nextest: PathBuf,
    experimental_nextest: PathBuf,
    prevtest: PathBuf,
    nop: PathBuf,
    nop_reporter: PathBuf,
}

impl Executables {
    /// Builds the benchmark tools once for all projects in the suite.
    pub fn build(suite: &Suite) -> Result<Self> {
        let install_dir = tools_dir()?;
        Ok(Self {
            upstream_nextest: install(&suite.upstream.source, "cargo-nextest", &install_dir)?,
            experimental_nextest: install(
                &suite.experimental.source,
                "cargo-nextest",
                &install_dir,
            )?,
            prevtest: match &suite.prevtest {
                Some(build) => install(&build.source, "prevtest", &install_dir)?,
                None => build_wrapper("prevtest", "prevtest")?,
            },
            nop: build_wrapper("prevtest-bench", "prevtest-bench-nop")?,
            nop_reporter: build_wrapper("prevtest-bench", "prevtest-bench-nop-reporter")?,
        })
    }
}

/// A nextest build and optional wrapper used to run the same tests.
pub struct Variant<'a> {
    pub name: &'static str,
    pub nextest_executable: &'a Path,
    pub nextest_config_file: Option<PathBuf>,
    pub data_dir: Option<PathBuf>,
    pub expect_reporting: bool,
}

pub struct PreparedProject<'a> {
    pub project: &'a Project,
    pub checkout_dir: PathBuf,
    pub target_dir: PathBuf,
    /// Project patch paths are relative to the suite file.
    pub config_dir: &'a Path,
    pub log_dir: PathBuf,
    pub variants: Vec<Variant<'a>>,
}

/// Sets up a temporary checkout and configures the variants to run against it.
pub fn prepare<'a>(
    project: &'a Project,
    suite: &'a Suite,
    tools: &'a Executables,
    work_dir: &Path,
    report_dir: &Path,
) -> Result<PreparedProject<'a>> {
    fs::create_dir(report_dir)?;
    let log_dir = report_dir.join("logs");
    fs::create_dir(&log_dir)?;
    let checkout_dir = work_dir.join("checkout");
    checkout(&project.source, &checkout_dir)?;
    for patch in &project.setup_patches {
        apply_patch(&checkout_dir, &suite.config_dir.join(patch))?;
    }

    let variants = variants_for_project(&checkout_dir, work_dir, report_dir, suite, tools)?;
    Ok(PreparedProject {
        project,
        config_dir: &suite.config_dir,
        checkout_dir,
        // The edit deliberately rebuilds a test binary.
        target_dir: work_dir.join("target"),
        log_dir,
        variants,
    })
}

fn variants_for_project<'a>(
    checkout_dir: &Path,
    work_dir: &Path,
    report_dir: &Path,
    suite: &'a Suite,
    tools: &'a Executables,
) -> Result<Vec<Variant<'a>>> {
    let config_for = |name: &str, wrapper_executable: &Path| -> Result<PathBuf> {
        let file = format!("{name}.toml");
        let path = work_dir.join(&file);
        write_wrapper_config(checkout_dir, wrapper_executable, &path)?;
        fs::copy(path, report_dir.join(&file))?;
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
    let with_prevtest = |name, nextest_executable, build: &'a NextestBuild| Variant {
        name,
        nextest_executable,
        nextest_config_file: Some(prevtest_config.clone()),
        data_dir: Some(work_dir.join(name)),
        expect_reporting: build.wrapper_reporting,
    };
    let mut variants = vec![
        reference("upstream", &tools.upstream_nextest, None),
        reference(
            "upstream + nop",
            &tools.upstream_nextest,
            Some(nop_config.clone()),
        ),
        reference(
            "experimental + nop",
            &tools.experimental_nextest,
            Some(nop_config),
        ),
    ];
    if suite.experimental.wrapper_reporting {
        variants.push(Variant {
            expect_reporting: true,
            ..reference(
                "experimental + nop-reporter",
                &tools.experimental_nextest,
                Some(config_for("nop-reporter", &tools.nop_reporter)?),
            )
        });
    }
    variants.extend([
        with_prevtest(
            "upstream + prevtest",
            &tools.upstream_nextest,
            &suite.upstream,
        ),
        with_prevtest(
            "experimental + prevtest",
            &tools.experimental_nextest,
            &suite.experimental,
        ),
    ]);
    Ok(variants)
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

fn install(source: &Source, package: &str, install_dir: &Path) -> Result<PathBuf> {
    let root = install_dir.join(&source.rev);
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
    let metadata = command::output(Command::new("cargo").current_dir(BENCHMARK_DIR).args([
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

fn build_wrapper(package: &str, binary_name: &str) -> Result<PathBuf> {
    let artifacts = command::output(Command::new("cargo").current_dir(BENCHMARK_DIR).args([
        "build",
        "--release",
        "--package",
        package,
        "--locked",
        "--bin",
        binary_name,
        "--message-format=json",
    ]))?;
    for line in artifacts.lines() {
        let msg: serde_json::Value = serde_json::from_str(line)?;
        if let Some(path) = msg["executable"].as_str() {
            return Ok(path.into());
        }
    }
    anyhow::bail!("Cargo did not report the {binary_name} executable")
}

/// Applies a patch to the checkout's working tree.
pub fn apply_patch(checkout_dir: &Path, patch_file: &Path) -> Result<()> {
    command::run(
        Command::new("git")
            .current_dir(checkout_dir)
            .arg("apply")
            .arg(patch_file.canonicalize()?),
    )
}

fn write_wrapper_config(
    checkout_dir: &Path,
    wrapper_executable: &Path,
    config_file: &Path,
) -> Result<()> {
    let project_config = checkout_dir.join(".config/nextest.toml");
    let mut config = if project_config.try_exists()? {
        toml::from_str::<toml::Table>(&fs::read_to_string(project_config)?)?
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
    let wrapper_command = serde_json::to_string(&[wrapper_executable])?;
    let base = toml::to_string(&config)?;
    let text = format!(
        r#"{base}
[scripts.wrapper.prevtest-benchmark]
command = {wrapper_command}
target-runner = "overrides-wrapper"

[[profile.default.scripts]]
filter = "all()"
run-wrapper = "prevtest-benchmark"
"#
    );
    fs::write(config_file, text)?;
    Ok(())
}
