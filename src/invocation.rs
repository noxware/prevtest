//! Parses command-line arguments and environment variables into a test invocation.

use anyhow::{Context, Result, ensure};
use clap::{Parser, builder::BoolishValueParser};
use std::{env, ffi::OsString, fmt, path::PathBuf};

const DEFAULT_CACHE_DIR: &str = ".prevtest/cache";
// Separate from the cache directory, which CI may save and restore.
const DEFAULT_STATE_DIR: &str = ".prevtest/state";

#[derive(Parser)]
#[command(version, about = "Reuse previous test results with nextest.")]
struct Args {
    /// Execute again and replace any cached result for this key.
    // Match nextest's boolean environment variable parsing.
    #[arg(long, env = "PREVTEST_FORCE", value_parser = BoolishValueParser::new())]
    force: bool,

    /// Directory for cached test results.
    #[arg(long, env = "PREVTEST_CACHE_DIR", default_value = DEFAULT_CACHE_DIR)]
    cache_dir: OsString,

    /// Directory for machine-local state.
    #[arg(long, env = "PREVTEST_STATE_DIR", default_value = DEFAULT_STATE_DIR)]
    state_dir: OsString,

    /// Test executable followed by its arguments.
    #[arg(required = true, num_args = 1.., trailing_var_arg = true)]
    command: Vec<OsString>,
}

pub struct ProfileName(String);

impl ProfileName {
    pub fn new(value: String) -> Self {
        Self(value)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

pub struct BinaryId(String);

impl BinaryId {
    pub fn new(value: String) -> Self {
        Self(value)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

pub struct TestName(String);

impl TestName {
    pub fn new(value: String) -> Self {
        Self(value)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

pub struct TestId {
    pub binary_id: BinaryId,
    pub test_name: TestName,
}

impl fmt::Display for TestId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.binary_id.as_str(), self.test_name.as_str())
    }
}

pub struct Invocation {
    pub executable: OsString,
    pub args: Vec<OsString>,
    pub profile: ProfileName,
    pub test: TestId,
    pub workspace: PathBuf,
    pub working_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub state_dir: PathBuf,
    pub force: bool,
    pub report_path: Option<PathBuf>,
}

impl Invocation {
    #[cfg_attr(feature = "timings", tracing::instrument(name = "invocation.parse"))]
    pub fn parse() -> Result<Self> {
        let args = Args::parse();
        ensure!(
            env::var("NEXTEST_EXECUTION_MODE").as_deref() == Ok("process-per-test"),
            "prevtest must be configured as a nextest run wrapper"
        );
        let workspace = PathBuf::from(
            env::var_os("NEXTEST_WORKSPACE_ROOT").context("NEXTEST_WORKSPACE_ROOT is missing")?,
        );
        ensure!(workspace.is_absolute(), "workspace root must be absolute");
        let workspace = workspace
            .canonicalize()
            .context("resolving workspace root")?;

        // Relative directories resolve from the workspace root.
        let cache_dir = workspace.join(args.cache_dir);
        let state_dir = workspace.join(args.state_dir);
        let mut command = args.command.into_iter();

        Ok(Self {
            executable: command.next().context("test executable is missing")?,
            args: command.collect(),
            profile: ProfileName::new(
                env::var("NEXTEST_PROFILE").context("NEXTEST_PROFILE is missing")?,
            ),
            test: TestId {
                binary_id: BinaryId::new(
                    env::var("NEXTEST_BINARY_ID").context("NEXTEST_BINARY_ID is missing")?,
                ),
                test_name: TestName::new(
                    env::var("NEXTEST_TEST_NAME").context("NEXTEST_TEST_NAME is missing")?,
                ),
            },
            workspace,
            working_dir: env::current_dir()?,
            cache_dir,
            state_dir,
            force: args.force
                || env::var("NEXTEST_ATTEMPT").is_ok_and(|value| value != "1")
                || env::var("NEXTEST_STRESS_CURRENT").is_ok_and(|value| value != "none"),
            report_path: env::var_os("NEXTEST_RUN_WRAPPER_REPORT").map(PathBuf::from),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::{CommandFactory, FromArgMatches};

    fn parse(args: &[&str]) -> Result<Args, clap::Error> {
        let matches = Args::command()
            .mut_arg("force", |arg| arg.env(None::<&str>))
            .try_get_matches_from(args)?;
        Args::from_arg_matches(&matches)
    }

    #[test]
    fn force_is_a_flag_before_the_executable() {
        assert!(!parse(&["prevtest", "binary"]).unwrap().force);
        assert!(parse(&["prevtest", "--force", "binary"]).unwrap().force);
        assert!(parse(&["prevtest", "--force=true", "binary"]).is_err());
    }

    #[test]
    fn arguments_after_the_executable_are_passed_through() {
        let args = parse(&[
            "prevtest",
            "--cache-dir=cache",
            "--state-dir=state",
            "binary",
            "--force",
            "--cache-dir=other",
            "--exact",
        ])
        .unwrap();

        assert_eq!(args.cache_dir, "cache");
        assert_eq!(args.state_dir, "state");
        assert!(!args.force);
        assert_eq!(
            args.command,
            ["binary", "--force", "--cache-dir=other", "--exact"]
        );
    }
}
