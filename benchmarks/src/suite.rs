//! The tools and projects selected for a benchmark run.

use crate::command;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Deserialize, Serialize)]
pub struct Source {
    pub repo: String,
    pub rev: String,
}

#[derive(Deserialize, Serialize)]
pub struct NextestBuild {
    #[serde(flatten)]
    pub source: Source,
    pub label: Option<String>,
    #[serde(default)]
    pub wrapper_reporting: bool,
}

#[derive(Deserialize, Serialize)]
pub struct PrevtestBuild {
    #[serde(flatten)]
    pub source: Source,
}

#[derive(Deserialize, Serialize)]
pub struct Project {
    pub name: String,
    #[serde(flatten)]
    pub source: Source,
    pub nextest_args: Vec<String>,
    pub test_edit: TestEdit,
    pub shared_library_edit: Option<SharedLibraryEdit>,
    #[serde(default)]
    pub unchanged_programs: Vec<PathBuf>,
    #[serde(default)]
    pub setup_patches: Vec<PathBuf>,
}

#[derive(Deserialize, Serialize)]
pub struct TestEdit {
    pub patch: PathBuf,
    pub binary_id: String,
}

#[derive(Deserialize, Serialize)]
pub struct SharedLibraryEdit {
    pub patch: PathBuf,
    pub crate_name: String,
    pub dependent_binary_id: String,
}

#[derive(Deserialize, Serialize)]
pub struct Suite {
    #[serde(skip)]
    pub config_dir: PathBuf,
    pub upstream: NextestBuild,
    pub experimental: NextestBuild,
    pub prevtest: Option<PrevtestBuild>,
    pub projects: Vec<Project>,
}

impl Suite {
    /// Reads the suite TOML and resolves branch names to the commits this run will use.
    pub fn load(path: &Path) -> Result<Self> {
        let path = path.canonicalize()?;
        let mut suite: Suite = toml::from_str(&fs::read_to_string(&path)?)?;
        suite.config_dir = path.parent().context("missing suite directory")?.to_owned();
        suite.upstream.source.resolve_revision()?;
        suite.experimental.source.resolve_revision()?;
        if let Some(prevtest) = &mut suite.prevtest {
            prevtest.source.resolve_revision()?;
        }
        ensure!(!suite.projects.is_empty(), "no projects configured");
        for project in &mut suite.projects {
            project.source.resolve_revision()?;
            ensure!(
                Path::new(&project.name).components().count() == 1
                    && Path::new(&project.name).file_name().is_some(),
                "invalid project name"
            );
        }
        Ok(suite)
    }
}

impl Source {
    fn resolve_revision(&mut self) -> Result<()> {
        if self.rev.len() == 40 && self.rev.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Ok(());
        }
        let branch = format!("refs/heads/{}", self.rev);
        let refs = command::output(Command::new("git").args([
            "ls-remote",
            "--exit-code",
            &self.repo,
            &branch,
        ]))?;
        self.rev = refs
            .split_once('\t')
            .context("missing branch SHA")?
            .0
            .to_owned();
        Ok(())
    }
}
