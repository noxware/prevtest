use crate::command;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

pub const BENCH: &str = env!("CARGO_MANIFEST_DIR");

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
    pub upstream: NextestBuild,
    pub experimental: NextestBuild,
    pub prevtest: PrevtestBuild,
    pub projects: Vec<Project>,
}

impl Source {
    pub fn resolve(&mut self) -> Result<()> {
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

    pub fn checkout(&self, dest: &Path) -> Result<()> {
        command::run(Command::new("git").args(["init", "-q"]).arg(dest))?;
        command::run(Command::new("git").current_dir(dest).args([
            "fetch",
            "-q",
            "--depth=1",
            &self.repo,
            &self.rev,
        ]))?;
        command::run(
            Command::new("git")
                .current_dir(dest)
                .args(["checkout", "-q", "--detach", &self.rev]),
        )
    }

    pub fn install(&self, package: &str, tools: &Path) -> Result<PathBuf> {
        let root = tools.join(&self.rev);
        command::run(
            Command::new("cargo")
                .args([
                    "install", "--locked", "--git", &self.repo, "--rev", &self.rev, "--root",
                ])
                .arg(&root)
                .arg(package),
        )?;
        Ok(root.join("bin").join(package))
    }
}

pub fn tools_dir() -> Result<PathBuf> {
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

pub fn build_nop() -> Result<PathBuf> {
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

pub fn apply(project: &Path, patch: &Path) -> Result<()> {
    command::run(
        Command::new("git")
            .current_dir(project)
            .arg("apply")
            .arg(patch.canonicalize()?),
    )
}

pub fn copy_dir(src: &Path, dest: &Path) -> Result<()> {
    fs::create_dir(dest)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let to = dest.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &to)?;
        } else {
            fs::copy(entry.path(), to)?;
        }
    }
    Ok(())
}

pub fn wrapper_config(project: &Path, wrapper: &Path, dest: &Path) -> Result<()> {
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
    let text = format!(
        "{}\n[scripts.wrapper.prevtest-benchmark]\ncommand = {cmd}\ntarget-runner = \"overrides-wrapper\"\n\n[[profile.default.scripts]]\nfilter = \"all()\"\nrun-wrapper = \"prevtest-benchmark\"\n",
        toml::to_string(&config)?
    );
    fs::write(dest, text)?;
    Ok(())
}

pub fn shell_word(word: &OsStr) -> String {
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
