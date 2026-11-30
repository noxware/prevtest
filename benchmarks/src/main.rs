mod command;
mod measure;
mod report;
mod setup;

use anyhow::{Context, Result, ensure};
use clap::Parser;
use measure::{Runs, Variant};
use setup::{BENCH, Suite, apply, build_nop, tools_dir, wrapper_config};
use std::{
    fs,
    num::NonZeroUsize,
    path::{Path, PathBuf},
};

#[derive(Parser)]
#[command(about = "Benchmark nextest with and without prevtest")]
struct Args {
    #[arg(long, default_value_os_t = Path::new(BENCH).join("suite.toml"))]
    config: PathBuf,
    #[arg(long, default_value_t = NonZeroUsize::new(3).unwrap())]
    rounds: NonZeroUsize,
    /// Parent directory for dated reports and logs.
    #[arg(long, default_value_os_t = Path::new(BENCH).join("reports"))]
    output: PathBuf,
}

fn main() -> Result<()> {
    let args = Args::parse();
    let mut suite: Suite = toml::from_str(&fs::read_to_string(&args.config)?)?;
    let config_dir = args.config.canonicalize()?.parent().unwrap().to_owned();
    suite.upstream.source.resolve()?;
    suite.experimental.source.resolve()?;
    suite.prevtest.source.resolve()?;
    ensure!(!suite.projects.is_empty(), "no projects configured");
    for p in &mut suite.projects {
        p.source.resolve()?;
        ensure!(
            Path::new(&p.name).components().count() == 1
                && Path::new(&p.name).file_name().is_some(),
            "invalid project name"
        );
    }

    let env = report::Environment::collect()?;
    fs::create_dir_all(&args.output)?;
    let stamp =
        command::output(std::process::Command::new("date").args(["-u", "+%Y%m%dT%H%M%SZ"]))?;
    let out = tempfile::Builder::new()
        .prefix(&format!("{stamp}-"))
        .tempdir_in(args.output.canonicalize()?)?
        .keep();
    eprintln!("Benchmark results: {}", out.display());
    let tools = tools_dir()?;
    let up = suite.upstream.source.install("cargo-nextest", &tools)?;
    let exp = suite.experimental.source.install("cargo-nextest", &tools)?;
    let prev = suite.prevtest.source.install("prevtest", &tools)?;
    let nop = build_nop()?;
    for project in &suite.projects {
        let results = out.join(&project.name);
        fs::create_dir(&results)?;
        let logs = results.join("logs");
        fs::create_dir(&logs)?;
        let work = tempfile::tempdir()?;
        let checkout = work.path().join("checkout");
        project.source.checkout(&checkout)?;
        for patch in &project.patches {
            apply(&checkout, &config_dir.join(patch))?;
        }
        let conf = |name, wrapper: &Path| -> Result<PathBuf> {
            let name = format!("{name}.toml");
            let path = work.path().join(&name);
            wrapper_config(&checkout, wrapper, &path)?;
            fs::copy(path, results.join(&name))?;
            Ok(Path::new("..").join(name))
        };
        let nop_config = conf("nop", &nop)?;
        let prev_config = conf("prevtest", &prev)?;
        let upstream = (&up, &suite.upstream);
        let experimental = (&exp, &suite.experimental);
        let variants = [
            ("upstream", upstream, None, false),
            ("upstream + nop", upstream, Some(nop_config.clone()), false),
            ("experimental + nop", experimental, Some(nop_config), false),
            (
                "upstream + prevtest",
                upstream,
                Some(prev_config.clone()),
                true,
            ),
            (
                "experimental + prevtest",
                experimental,
                Some(prev_config),
                true,
            ),
        ]
        .into_iter()
        .map(|(name, (nextest, build), config, caching)| Variant {
            name,
            nextest,
            config,
            cache: caching.then(|| work.path().join(name)),
            reporting: caching && build.wrapper_reporting,
        })
        .collect();
        // Isolate artifacts because the edit deliberately rebuilds a test binary.
        let runs = Runs {
            project,
            checkout: &checkout,
            target: work.path().join("target"),
            logs: &logs,
            variants,
        };
        let edit = config_dir.join(&project.edit);
        let samples = runs.measure(args.rounds.get(), &edit).with_context(|| {
            format!("benchmarking {} (logs at {})", project.name, logs.display())
        })?;
        for (i, patch) in project.patches.iter().chain([&project.edit]).enumerate() {
            fs::copy(config_dir.join(patch), results.join(format!("{i}.patch")))?;
        }
        fs::write(
            results.join("samples.json"),
            serde_json::to_vec_pretty(&serde_json::json!({
                "environment":env, "suite":suite, "samples":samples
            }))?,
        )?;
        let report = results.join("report.md");
        fs::write(
            &report,
            report::markdown(&env, &suite, project, &runs, &samples)?,
        )?;
        eprintln!("{}", report.display());
    }
    Ok(())
}
