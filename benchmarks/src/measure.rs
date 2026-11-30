use crate::command;
use crate::setup::{Project, apply, copy_dir, shell_word};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    time::Instant,
};

pub struct Variant<'a> {
    pub name: &'static str,
    pub nextest: &'a Path,
    pub config: Option<PathBuf>,
    pub cache: Option<PathBuf>,
    pub reporting: bool,
}

#[derive(Serialize)]
pub struct Sample {
    pub round: usize,
    pub scenario: &'static str,
    pub variant: &'static str,
    pub seconds: f64,
    pub cached: Option<u64>,
    pub executed: Option<u64>,
}

pub struct Runs<'a> {
    pub project: &'a Project,
    pub checkout: &'a Path,
    pub target: PathBuf,
    pub logs: &'a Path,
    pub variants: Vec<Variant<'a>>,
}

impl Runs<'_> {
    fn command(&self, v: &Variant, action: &str) -> Result<Command> {
        let paths = env::var_os("PATH").unwrap_or_default();
        let bin = v.nextest.parent().context("nextest binary directory")?;
        let mut cmd = Command::new("cargo");
        cmd.current_dir(self.checkout)
            .env("CARGO_TARGET_DIR", &self.target)
            .env(
                "PATH",
                env::join_paths(std::iter::once(bin.to_owned()).chain(env::split_paths(&paths)))?,
            )
            .env_remove("PREVTEST_FORCE")
            .args([
                "nextest",
                action,
                "--locked",
                "--color",
                "never",
                "--profile",
                "default",
            ])
            .args(&self.project.args);
        if let Some(path) = &v.config {
            cmd.arg("--config-file").arg(path);
        }
        if let Some(cache) = &v.cache {
            cmd.env("PREVTEST_CACHE_DIR", cache.join("results"))
                .env("PREVTEST_STATE_DIR", cache.join("state"));
        }
        Ok(cmd)
    }

    pub fn command_line(&self, v: &Variant) -> Result<String> {
        let cmd = self.command(v, "run")?;
        let mut words = vec!["cargo".into()];
        words.extend(cmd.get_args().map(shell_word));
        Ok(words.join(" "))
    }

    fn time(&self, v: &Variant, scenario: &'static str, round: usize) -> Result<Sample> {
        let mut cmd = self.command(v, "run")?;
        let path = self.logs.join(format!("{}-{scenario}-{round}.log", v.name));
        let file = fs::File::create(&path)?;
        cmd.stdout(file.try_clone()?).stderr(file);
        let start = Instant::now();
        let status = cmd.status()?;
        let seconds = start.elapsed().as_secs_f64();
        eprintln!(
            "{} {scenario} {} #{round}: {seconds:.3}s",
            self.project.name, v.name
        );
        ensure!(
            status.success(),
            "nextest failed ({status}), see {}",
            path.display()
        );
        let (cached, executed) = if v.reporting {
            let log = fs::read_to_string(&path)?;
            let summary = log
                .lines()
                .rev()
                .find(|l| l.trim_start().starts_with("Summary"))
                .with_context(|| format!("missing summary in {}", path.display()))?;
            let counts = summary
                .split_once("wrapper: ")
                .and_then(|(_, s)| s.split_once(')'))
                .with_context(|| format!("missing wrapper counts in {summary}"))?
                .0;
            let (mut hits, mut runs) = (0, 0);
            for item in counts.split(", ") {
                let (n, category) = item
                    .split_once(' ')
                    .context("invalid wrapper category count")?;
                match category {
                    "cached" => hits = n.parse()?,
                    "rerun" => runs = n.parse()?,
                    _ => anyhow::bail!("unexpected wrapper result: {item} ({})", path.display()),
                }
            }
            (Some(hits), Some(runs))
        } else {
            (None, None)
        };
        Ok(Sample {
            round,
            scenario,
            variant: v.name,
            seconds,
            cached,
            executed,
        })
    }

    fn binaries(&self) -> Result<BTreeMap<String, blake3::Hash>> {
        #[derive(Deserialize)]
        #[serde(rename_all = "kebab-case")]
        struct List {
            rust_binaries: BTreeMap<String, Binary>,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "kebab-case")]
        struct Binary {
            binary_path: PathBuf,
        }

        let mut cmd = self.command(&self.variants[0], "list")?;
        let list: List = serde_json::from_str(&command::output(cmd.args([
            "--list-type",
            "binaries-only",
            "--message-format",
            "json",
        ]))?)?;
        let mut paths: BTreeMap<_, _> = list
            .rust_binaries
            .into_iter()
            .map(|(id, b)| (id, b.binary_path))
            .collect();
        ensure!(
            paths.contains_key(&self.project.changed_binary),
            "unknown test binary {}, available: {:?}",
            self.project.changed_binary,
            paths.keys()
        );
        for path in &self.project.unchanged_programs {
            paths.insert(
                format!("program:{}", path.display()),
                self.target.join(path),
            );
        }
        paths
            .into_iter()
            .map(|(id, path)| {
                let hash = blake3::Hasher::new()
                    .update_reader(
                        fs::File::open(&path)
                            .with_context(|| format!("opening {}", path.display()))?,
                    )?
                    .finalize();
                Ok((id, hash))
            })
            .collect()
    }

    pub fn measure(&self, rounds: usize, edit: &Path) -> Result<Vec<Sample>> {
        let before = self.binaries()?;
        for v in &self.variants {
            self.time(v, "warmup", 0)?;
        }

        let mut samples = Vec::new();
        for round in 0..rounds {
            for i in 0..self.variants.len() {
                let v = &self.variants[(i + round) % self.variants.len()];
                if let Some(path) = &v.cache {
                    fs::remove_dir_all(path)?;
                    samples.push(self.time(v, "cold", round + 1)?);
                    samples.push(self.time(v, "hot", round + 1)?);
                } else {
                    samples.push(self.time(v, "reference", round + 1)?);
                }
            }
        }

        let cached: Vec<_> = self
            .variants
            .iter()
            .filter_map(|v| v.cache.as_ref().map(|p| (v, p)))
            .collect();
        if rounds > 1 {
            for (_, path) in &cached {
                copy_dir(path, &path.with_extension("snapshot"))?;
            }
        }
        apply(self.checkout, edit)?;
        let mut after = self.binaries()?;
        let mut unchanged = before;
        let id = &self.project.changed_binary;
        ensure!(
            after.remove(id) != unchanged.remove(id),
            "edit did not change {id}"
        );
        ensure!(
            after == unchanged,
            "edit changed additional binaries: {:?}",
            after
                .keys()
                .chain(unchanged.keys())
                .filter(|k| after.get(*k) != unchanged.get(*k))
                .collect::<std::collections::BTreeSet<_>>()
        );
        for round in 0..rounds {
            for i in 0..cached.len() {
                let (v, path) = cached[(i + round) % cached.len()];
                if round > 0 {
                    fs::remove_dir_all(path)?;
                    copy_dir(&path.with_extension("snapshot"), path)?;
                }
                samples.push(self.time(v, "edited", round + 1)?);
            }
        }
        Ok(samples)
    }
}
