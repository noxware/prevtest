//! Measures the elapsed time of complete nextest runs.

use crate::{
    command,
    setup::{PreparedProject, Variant, apply_patch},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    env, fmt, fs,
    path::{Path, PathBuf},
    process::Command,
    time::Instant,
};

#[derive(Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Scenario {
    Warmup,
    EditedWarmup,
    Reference,
    Cold,
    Hot,
    Edited,
}

impl fmt::Display for Scenario {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Warmup => "warmup",
            Self::EditedWarmup => "edited-warmup",
            Self::Reference => "reference",
            Self::Cold => "cold",
            Self::Hot => "hot",
            Self::Edited => "edited",
        })
    }
}

#[derive(Serialize)]
pub struct Sample {
    pub round: usize,
    pub scenario: Scenario,
    pub variant: &'static str,
    pub seconds: f64,
    pub cached: Option<u64>,
    pub executed: Option<u64>,
}

impl PreparedProject<'_> {
    /// Records each run in execution order, including warmups.
    pub fn measure(&self, rounds: usize) -> Result<Vec<Sample>> {
        let baseline = self
            .variants
            .iter()
            .find(|variant| variant.nextest_config_file.is_none())
            .context("missing nextest baseline without a wrapper")?;
        let mut original_hashes = self.binary_hashes(baseline)?;
        let mut samples = Vec::new();
        for variant in &self.variants {
            samples.push(self.measure_sample(variant, Scenario::Warmup, 0)?);
        }

        for round in 0..rounds {
            for i in 0..self.variants.len() {
                let variant = &self.variants[(i + round) % self.variants.len()];
                if let Some(data_dir) = &variant.data_dir {
                    fs::remove_dir_all(data_dir)?;
                    samples.push(self.measure_sample(variant, Scenario::Cold, round + 1)?);
                    samples.push(self.measure_sample(variant, Scenario::Hot, round + 1)?);
                } else {
                    samples.push(self.measure_sample(variant, Scenario::Reference, round + 1)?);
                }
            }
        }

        let prevtest_variants: Vec<_> = self
            .variants
            .iter()
            .filter_map(|variant| variant.data_dir.as_ref().map(|dir| (variant, dir)))
            .collect();
        if rounds > 1 {
            for (_, data_dir) in &prevtest_variants {
                copy_dir(data_dir, &data_dir.with_extension("snapshot"))?;
            }
        }
        apply_patch(&self.checkout_dir, &self.edit_patch)?;
        let mut edited_hashes = self.binary_hashes(baseline)?;
        let changed_binary_id = &self.project.changed_binary_id;
        ensure!(
            edited_hashes.remove(changed_binary_id) != original_hashes.remove(changed_binary_id),
            "edit did not change {changed_binary_id}"
        );
        ensure!(
            edited_hashes == original_hashes,
            "edit changed additional binaries: {:?}",
            edited_hashes
                .keys()
                .chain(original_hashes.keys())
                .filter(|k| edited_hashes.get(*k) != original_hashes.get(*k))
                .collect::<std::collections::BTreeSet<_>>()
        );
        // Run the rebuilt tests once while both prevtest caches still hold the original results.
        samples.push(self.measure_sample(baseline, Scenario::EditedWarmup, 0)?);
        for round in 0..rounds {
            for i in 0..prevtest_variants.len() {
                let (variant, data_dir) = prevtest_variants[(i + round) % prevtest_variants.len()];
                if round > 0 {
                    fs::remove_dir_all(data_dir)?;
                    copy_dir(&data_dir.with_extension("snapshot"), data_dir)?;
                }
                samples.push(self.measure_sample(variant, Scenario::Edited, round + 1)?);
            }
        }
        Ok(samples)
    }

    /// Constructs a Cargo command that uses the variant's nextest build and configuration.
    pub fn nextest_command(&self, variant: &Variant, subcommand: &str) -> Result<Command> {
        let inherited_path = env::var_os("PATH").unwrap_or_default();
        let nextest_bin_dir = variant
            .nextest_executable
            .parent()
            .context("nextest binary directory")?;
        let mut cmd = Command::new("cargo");
        cmd.current_dir(&self.checkout_dir)
            .env("CARGO_TARGET_DIR", &self.target_dir)
            .env(
                "PATH",
                env::join_paths(
                    std::iter::once(nextest_bin_dir.to_owned())
                        .chain(env::split_paths(&inherited_path)),
                )?,
            )
            .env_remove("PREVTEST_FORCE")
            .args([
                "nextest",
                subcommand,
                "--locked",
                "--color",
                "never",
                "--profile",
                "default",
            ])
            .args(&self.project.nextest_args);
        if let Some(path) = &variant.nextest_config_file {
            cmd.arg("--config-file").arg(path);
        }
        if let Some(data_dir) = &variant.data_dir {
            cmd.env("PREVTEST_CACHE_DIR", data_dir.join("results"))
                .env("PREVTEST_STATE_DIR", data_dir.join("state"));
        }
        Ok(cmd)
    }

    fn measure_sample(
        &self,
        variant: &Variant,
        scenario: Scenario,
        round: usize,
    ) -> Result<Sample> {
        let mut cmd = self.nextest_command(variant, "run")?;
        let log_file = self
            .log_dir
            .join(format!("{}-{scenario}-{round}.log", variant.name));
        let log = fs::File::create(&log_file)?;
        cmd.stdout(log.try_clone()?).stderr(log);
        let start = Instant::now();
        let status = cmd.status()?;
        let seconds = start.elapsed().as_secs_f64();
        eprintln!(
            "{} {scenario} {} #{round}: {seconds:.3}s",
            self.project.name, variant.name
        );
        ensure!(
            status.success(),
            "nextest failed ({status}), see {}",
            log_file.display()
        );
        let counts = if variant.expect_reporting {
            Some(wrapper_counts(&log_file)?)
        } else {
            None
        };
        Ok(Sample {
            round,
            scenario,
            variant: variant.name,
            seconds,
            cached: counts.map(|counts| counts.cached),
            executed: counts.map(|counts| counts.executed),
        })
    }

    fn binary_hashes(&self, baseline: &Variant) -> Result<BTreeMap<String, blake3::Hash>> {
        #[derive(Deserialize)]
        #[serde(rename_all = "kebab-case")]
        struct BinaryList {
            rust_binaries: BTreeMap<String, Binary>,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "kebab-case")]
        struct Binary {
            binary_path: PathBuf,
        }

        let mut cmd = self.nextest_command(baseline, "list")?;
        let list: BinaryList = serde_json::from_str(&command::output(cmd.args([
            "--list-type",
            "binaries-only",
            "--message-format",
            "json",
        ]))?)?;
        let mut paths: BTreeMap<_, _> = list
            .rust_binaries
            .into_iter()
            .map(|(binary_id, binary)| (binary_id, binary.binary_path))
            .collect();
        ensure!(
            paths.contains_key(&self.project.changed_binary_id),
            "unknown test binary {}, available: {:?}",
            self.project.changed_binary_id,
            paths.keys()
        );
        for path in &self.project.unchanged_programs {
            paths.insert(
                format!("program:{}", path.display()),
                self.target_dir.join(path),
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
}

#[derive(Clone, Copy, Default)]
struct WrapperCounts {
    cached: u64,
    executed: u64,
}

fn wrapper_counts(log_file: &Path) -> Result<WrapperCounts> {
    let log = fs::read_to_string(log_file)?;
    let summary = log
        .lines()
        .rev()
        .find(|l| l.trim_start().starts_with("Summary"))
        .with_context(|| format!("missing summary in {}", log_file.display()))?;
    let categories = summary
        .split_once("wrapper: ")
        .and_then(|(_, s)| s.split_once(')'))
        .with_context(|| format!("missing wrapper counts in {summary}"))?
        .0;
    let mut counts = WrapperCounts::default();
    for item in categories.split(", ") {
        let (count, category) = item
            .split_once(' ')
            .context("invalid wrapper category count")?;
        match category {
            "cached" => counts.cached = count.parse()?,
            "rerun" => counts.executed = count.parse()?,
            _ => anyhow::bail!("unexpected wrapper result: {item} ({})", log_file.display()),
        }
    }
    Ok(counts)
}

fn copy_dir(src: &Path, dest: &Path) -> Result<()> {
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
