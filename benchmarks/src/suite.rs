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
    pub args: Vec<String>,
    pub edit: PathBuf,
    pub changed_binary: String,
    #[serde(default)]
    pub unchanged_programs: Vec<PathBuf>,
    #[serde(default)]
    pub patches: Vec<PathBuf>,
}

#[derive(Deserialize, Serialize)]
pub struct Suite {
    #[serde(skip)]
    pub dir: PathBuf,
    pub upstream: NextestBuild,
    pub experimental: NextestBuild,
    pub prevtest: PrevtestBuild,
    pub projects: Vec<Project>,
}

impl Suite {
    pub fn load(path: &Path) -> Result<Self> {
        let path = path.canonicalize()?;
        let mut suite: Suite = toml::from_str(&fs::read_to_string(&path)?)?;
        suite.dir = path.parent().context("missing suite directory")?.to_owned();
        suite.upstream.source.resolve()?;
        suite.experimental.source.resolve()?;
        suite.prevtest.source.resolve()?;
        ensure!(!suite.projects.is_empty(), "no projects configured");
        for project in &mut suite.projects {
            project.source.resolve()?;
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
    fn resolve(&mut self) -> Result<()> {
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
