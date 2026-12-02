//! Benchmark results and the context needed to compare them.

use crate::{
    command,
    measure::{Measurements, Sample, Scenario},
    setup::PreparedProject,
    suite::Suite,
};
use anyhow::{Context, Result};
use serde::Serialize;
use std::{
    ffi::OsStr,
    fmt::Write,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Serialize)]
pub struct Environment {
    date: String,
    system: String,
    cpu: String,
    rust: String,
    runner_commit: String,
    branch: String,
}

impl Environment {
    /// Records which machine, compiler and runner revision produced the measurements.
    pub fn collect() -> Result<Self> {
        let root = Path::new(crate::BENCHMARK_DIR);
        let git = |args: &[&str]| command::output(Command::new("git").current_dir(root).args(args));
        let cpu = if cfg!(target_os = "macos") {
            command::output(Command::new("sysctl").args(["-n", "machdep.cpu.brand_string"]))?
        } else {
            std::fs::read_to_string("/proc/cpuinfo")?
                .lines()
                .find_map(|l| {
                    l.strip_prefix("model name")
                        .or_else(|| l.strip_prefix("Hardware"))
                })
                .unwrap_or(std::env::consts::ARCH)
                .trim_start_matches([' ', '\t', ':'])
                .to_string()
        };
        let mut runner_commit = git(&["rev-parse", "HEAD"])?;
        if !git(&["status", "--porcelain"])?.is_empty() {
            runner_commit.push_str(" (working tree modified)");
        }
        Ok(Self {
            date: command::output(Command::new("date").args(["-u", "+%Y-%m-%d %H:%M:%S UTC"]))?,
            system: command::output(Command::new("uname").arg("-srm"))?,
            rust: command::output(Command::new("rustc").arg("-V"))?,
            cpu,
            runner_commit,
            branch: git(&["branch", "--show-current"])?,
        })
    }
}

fn median(sorted: &[f64]) -> f64 {
    let mid = sorted.len() / 2;
    (sorted[(sorted.len() - 1) / 2] + sorted[mid]) / 2.0
}

fn count_range(samples: &[&Sample], count: impl Fn(&Sample) -> Option<u64>) -> String {
    let mut counts = samples
        .iter()
        .filter_map(|sample| count(sample))
        .collect::<Vec<_>>();
    counts.sort_unstable();
    match (counts.first(), counts.last()) {
        (Some(lo), Some(hi)) if lo != hi => format!("{lo}-{hi}"),
        (Some(n), _) => n.to_string(),
        _ => "-".into(),
    }
}

/// Creates a dated directory for all project reports from this run.
pub fn create_run_dir(output: &Path) -> Result<PathBuf> {
    fs::create_dir_all(output)?;
    let stamp = command::output(Command::new("date").args(["-u", "+%Y%m%dT%H%M%SZ"]))?;
    let out = tempfile::Builder::new()
        .prefix(&format!("{stamp}-"))
        .tempdir_in(output.canonicalize()?)?
        .keep();
    eprintln!("Benchmark results: {}", out.display());
    Ok(out)
}

/// Saves the project's raw data and adds its results to the run report.
pub fn record_project(
    md: &mut String,
    report_dir: &Path,
    env: &Environment,
    suite: &Suite,
    runs: &PreparedProject,
    measurements: &Measurements,
) -> Result<()> {
    let project = runs.project;
    for (i, patch) in project
        .setup_patches
        .iter()
        .chain([&project.test_edit.patch])
        .chain(project.shared_library_edit.iter().map(|edit| &edit.patch))
        .enumerate()
    {
        fs::copy(
            suite.config_dir.join(patch),
            report_dir.join(format!("{i}.patch")),
        )?;
    }
    fs::write(
        report_dir.join("samples.json"),
        serde_json::to_vec_pretty(&serde_json::json!({
            "environment":env, "suite":suite, "samples":measurements.samples,
            "shared_edit_binaries":measurements.shared_edit_binaries
        }))?,
    )?;
    append_project(md, runs, measurements)
}

/// Starts the run report with the environment and tools shared by all projects.
pub fn header(env: &Environment, suite: &Suite) -> Result<String> {
    let mut md = format!(
        "# prevtest wrapper benchmarks

{} | {} | {} | {}

Runner: `{}` on `{}`. Tools built in release mode.

| Build | Repository | Commit |
| --- | --- | --- |
",
        env.date, env.cpu, env.system, env.rust, env.runner_commit, env.branch
    );
    for (name, label, source) in [
        (
            "upstream",
            suite.upstream.label.as_deref(),
            &suite.upstream.source,
        ),
        (
            "experimental",
            suite.experimental.label.as_deref(),
            &suite.experimental.source,
        ),
        ("prevtest", None, &suite.prevtest.source),
    ] {
        write!(md, "| {name}")?;
        if let Some(label) = label {
            write!(md, " ({label})")?;
        }
        writeln!(md, " | `{}` | `{}` |", source.repo, source.rev)?;
    }
    writeln!(
        md,
        "\nEach project's baseline is upstream nextest running its suite without a wrapper. The nop wrapper forwards each test and its output. The nop-reporter does the same and writes one JSON report per test."
    )?;
    Ok(md)
}

fn append_project(
    md: &mut String,
    runs: &PreparedProject,
    measurements: &Measurements,
) -> Result<()> {
    let samples = &measurements.samples;
    let project = runs.project;
    writeln!(
        md,
        "\n## {}\n\nProject under test: `{}` at `{}`.",
        project.name, project.source.repo, project.source.rev
    )?;
    let upstream = runs
        .variants
        .iter()
        .find(|v| v.nextest_config_file.is_none())
        .context("missing upstream command")?;
    let cmd = runs.nextest_command(upstream, "run")?;
    let command_line = std::iter::once(cmd.get_program())
        .chain(cmd.get_args())
        .map(quote_shell_arg)
        .collect::<Vec<_>>()
        .join(" ");
    let mut baseline_times = samples
        .iter()
        .filter(|s| s.scenario == Scenario::Reference && s.variant == "upstream")
        .map(|s| s.seconds)
        .collect::<Vec<_>>();
    baseline_times.sort_by(f64::total_cmp);
    let baseline = median(&baseline_times);
    writeln!(
        md,
        "\nMeasured runs per case after warmup: {}. Times cover the full command. Wrapper variants add `--config-file`.\n\n```sh\n{command_line}\n```",
        baseline_times.len()
    )?;
    let edited = format!(
        "The cache holds results from before the edit. Only the `{}` test binary changed. The edit and rebuild happened before timing.",
        project.test_edit.binary_id
    );
    let shared_edit = project.shared_library_edit.as_ref().map(|edit| format!(
        "The same edit to shared code in `{}` is used across benchmarks. It changed {} test binaries, including `{}`. Starting with the pre-edit cache, we measure test reuse and suite time after the rebuild.",
        edit.crate_name, measurements.shared_edit_binaries.len(), edit.dependent_binary_id
    ));
    for (scenario, description) in [
        (Scenario::Reference, ""),
        (
            Scenario::Cold,
            "Each run starts with empty prevtest results and file hash state.",
        ),
        (
            Scenario::Hot,
            "Each run reuses the results and file hashes from the preceding cold run.",
        ),
        (Scenario::TestEdited, edited.as_str()),
    ]
    .into_iter()
    .chain(
        shared_edit
            .as_deref()
            .map(|text| (Scenario::SharedLibraryEdited, text)),
    ) {
        writeln!(md, "\n### {scenario}")?;
        if !description.is_empty() {
            writeln!(md, "\n{description}")?;
        }
        writeln!(
            md,
            "
| Variant | Median (s) | Range (s) | Change vs upstream | Cached | Executed |
| --- | ---: | ---: | ---: | ---: | ---: |"
        )?;
        for variant in &runs.variants {
            let group: Vec<_> = samples
                .iter()
                .filter(|sample| sample.scenario == scenario && sample.variant == variant.name)
                .collect();
            if group.is_empty() {
                continue;
            }
            let mut times: Vec<_> = group.iter().map(|s| s.seconds).collect();
            times.sort_by(f64::total_cmp);
            let median_seconds = median(&times);
            writeln!(
                md,
                "| {} | {:.3} | {:.3}-{:.3} | {:+.1}% | {} | {} |",
                variant.name,
                median_seconds,
                times[0],
                times.last().unwrap(),
                100.0 * (median_seconds / baseline - 1.0),
                count_range(&group, |s| s.cached),
                count_range(&group, |s| s.executed)
            )?;
        }
    }
    Ok(())
}

fn quote_shell_arg(word: &OsStr) -> String {
    let s = word.to_string_lossy();
    if !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.,/:@=+-".contains(&b))
    {
        s.into_owned()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}
