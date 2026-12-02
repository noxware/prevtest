//! Benchmark results and the context needed to compare them.

use crate::{
    command,
    measure::{Sample, Scenario},
    setup::PreparedProject,
    suite::Suite,
};
use anyhow::Result;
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

/// Saves one project's raw samples and summarizes them against the upstream baseline.
pub fn write(
    report_dir: &Path,
    env: &Environment,
    suite: &Suite,
    runs: &PreparedProject,
    samples: &[Sample],
) -> Result<()> {
    let project = runs.project;
    for (i, patch) in project
        .setup_patches
        .iter()
        .chain([&project.edit_patch])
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
            "environment":env, "suite":suite, "samples":samples
        }))?,
    )?;
    let report = report_dir.join("report.md");
    fs::write(&report, markdown(env, suite, runs, samples)?)?;
    eprintln!("{}", report.display());
    Ok(())
}

fn markdown(
    env: &Environment,
    suite: &Suite,
    runs: &PreparedProject,
    samples: &[Sample],
) -> Result<String> {
    let project = runs.project;
    let mut md = format!(
        "# {} wrapper benchmarks

{} | {} | {} | {}

Runner: `{}` on `{}`. Tools built in release mode.

| Build | Repository | Commit |
| --- | --- | --- |
",
        project.name, env.date, env.cpu, env.system, env.rust, env.runner_commit, env.branch
    );
    for (name, source) in [
        (
            suite.upstream.label.as_deref().unwrap_or("upstream"),
            &suite.upstream.source,
        ),
        (
            suite
                .experimental
                .label
                .as_deref()
                .unwrap_or("experimental"),
            &suite.experimental.source,
        ),
        ("prevtest", &suite.prevtest.source),
        (project.name.as_str(), &project.source),
    ] {
        writeln!(md, "| {name} | {} | `{}` |", source.repo, source.rev)?;
    }
    writeln!(
        md,
        "\nEdit: `{}` (test binary `{}`).",
        project.edit_patch.file_name().unwrap().to_string_lossy(),
        project.changed_binary_id
    )?;
    for patch in &project.setup_patches {
        writeln!(md, "Setup patch: `{}`.", patch.display())?;
    }
    let mut baseline_times = samples
        .iter()
        .filter(|s| s.scenario == Scenario::Reference && s.variant == "upstream")
        .map(|s| s.seconds)
        .collect::<Vec<_>>();
    baseline_times.sort_by(f64::total_cmp);
    let baseline = median(&baseline_times);
    for scenario in [
        Scenario::Reference,
        Scenario::Cold,
        Scenario::Hot,
        Scenario::Edited,
    ] {
        writeln!(
            md,
            "
## {scenario}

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
    writeln!(
        md,
        "\n## Commands\n\nFrom the project checkout, with the selected nextest build on `PATH`.\n\n```sh",
    )?;
    for variant in &runs.variants {
        let cmd = runs.nextest_command(variant, "run")?;
        let line = std::iter::once(cmd.get_program())
            .chain(cmd.get_args())
            .map(quote_shell_arg)
            .collect::<Vec<_>>()
            .join(" ");
        writeln!(
            md,
            "# {} (nextest {})\n{line}",
            variant.name, variant.nextest_commit
        )?;
    }
    writeln!(md, "```")?;
    Ok(md)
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
