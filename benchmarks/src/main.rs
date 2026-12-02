mod command;
mod measure;
mod report;
mod setup;
mod suite;

use anyhow::{Context, Result};
use clap::Parser;
use setup::Executables;
use std::{
    num::NonZeroUsize,
    path::{Path, PathBuf},
    time::Instant,
};
use suite::Suite;

const BENCHMARK_DIR: &str = env!("CARGO_MANIFEST_DIR");

#[derive(Parser)]
#[command(about = "Benchmark nextest with and without prevtest")]
struct Args {
    #[arg(long, default_value_os_t = Path::new(BENCHMARK_DIR).join("suite.toml"))]
    config: PathBuf,
    #[arg(long, default_value_t = NonZeroUsize::new(3).unwrap())]
    rounds: NonZeroUsize,
    /// Parent directory for dated reports and logs.
    #[arg(long, default_value_os_t = Path::new(BENCHMARK_DIR).join("reports"))]
    output: PathBuf,
}

fn main() -> Result<()> {
    let start = Instant::now();
    let args = Args::parse();
    let suite = Suite::load(&args.config)?;
    let env = report::Environment::collect()?;
    let report_dir = report::create_run_dir(&args.output, &env)?;
    let mut markdown = report::header(&env, &suite, args.rounds.get())?;
    let tools = Executables::build(&suite)?;
    for project in &suite.projects {
        let project_report_dir = report_dir.join(&project.name);
        let work_dir = tempfile::tempdir()?;
        let run = setup::prepare(
            project,
            &suite,
            &tools,
            work_dir.path(),
            &project_report_dir,
        )?;
        let measurements = run.measure(args.rounds.get()).with_context(|| {
            format!(
                "benchmarking {} (logs at {})",
                project.name,
                run.log_dir.display()
            )
        })?;
        report::record_project(
            &mut markdown,
            &project_report_dir,
            &env,
            &suite,
            &run,
            &measurements,
        )?;
    }
    let path = report_dir.join("report.md");
    std::fs::write(&path, markdown)?;
    let seconds = start.elapsed().as_secs();
    eprintln!("Total time: {}m {:02}s", seconds / 60, seconds % 60);
    eprintln!("{}", path.display());
    Ok(())
}
