mod command;
mod measure;
mod report;
mod setup;
mod suite;

use anyhow::{Context, Result};
use clap::Parser;
use setup::Tools;
use std::{
    num::NonZeroUsize,
    path::{Path, PathBuf},
};
use suite::Suite;

const BENCH: &str = env!("CARGO_MANIFEST_DIR");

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
    let suite = Suite::load(&args.config)?;
    let env = report::Environment::collect()?;
    let out = report::create_dir(&args.output)?;
    let tools = Tools::build(&suite)?;
    for project in &suite.projects {
        let results = out.join(&project.name);
        let work = tempfile::tempdir()?;
        let run = setup::prepare(project, &suite, &tools, work.path(), &results)?;
        let samples = run.measure(args.rounds.get()).with_context(|| {
            format!(
                "benchmarking {} (logs at {})",
                project.name,
                run.logs.display()
            )
        })?;
        report::write(&results, &env, &suite, &run, &samples)?;
    }
    Ok(())
}
