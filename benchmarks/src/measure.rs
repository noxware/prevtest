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
    TestEditWarmup,
    SharedLibraryEditWarmup,
    Reference,
    Cold,
    Hot,
    TestEdited,
    SharedLibraryEdited,
}

impl fmt::Display for Scenario {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Warmup => "warmup",
            Self::TestEditWarmup => "test-edit-warmup",
            Self::SharedLibraryEditWarmup => "shared-library-edit-warmup",
            Self::Reference => "reference",
            Self::Cold => "cold",
            Self::Hot => "hot",
            Self::TestEdited => "test-edited",
            Self::SharedLibraryEdited => "shared-library-edited",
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

pub struct Measurements {
    pub samples: Vec<Sample>,
    pub shared_edit_binaries: Vec<String>,
}

impl PreparedProject<'_> {
    /// Records each run in execution order, including warmups.
    pub fn measure(&self, rounds: usize) -> Result<Measurements> {
        let baseline = self
            .variants
            .iter()
            .find(|variant| variant.nextest_config_file.is_none())
            .context("missing nextest baseline without a wrapper")?;
        let original_hashes = self.binary_hashes(baseline)?;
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
        for (_, data_dir) in &prevtest_variants {
            copy_dir(data_dir, &data_dir.with_extension("snapshot"))?;
        }

        let test_edit = &self.project.test_edit;
        let test_patch = self.config_dir.join(&test_edit.patch);
        apply_patch(&self.checkout_dir, &test_patch)?;
        let changed = self.changed_test_binaries(baseline, &original_hashes)?;
        ensure!(
            changed == [test_edit.binary_id.as_str()],
            "test edit should only change {}, changed: {changed:?}",
            test_edit.binary_id
        );
        samples.push(self.measure_sample(baseline, Scenario::TestEditWarmup, 0)?);
        samples.extend(self.measure_edit(Scenario::TestEdited, rounds, &prevtest_variants)?);

        let mut shared_edit_binaries = Vec::new();
        if let Some(edit) = &self.project.shared_library_edit {
            command::run(
                Command::new("git")
                    .current_dir(&self.checkout_dir)
                    .args(["apply", "--reverse"])
                    .arg(&test_patch),
            )?;
            apply_patch(&self.checkout_dir, &self.config_dir.join(&edit.patch))?;
            shared_edit_binaries = self.changed_test_binaries(baseline, &original_hashes)?;
            ensure!(
                shared_edit_binaries.contains(&edit.dependent_binary_id),
                "shared library edit did not change the expected dependent {}, changed: {shared_edit_binaries:?}",
                edit.dependent_binary_id
            );
            samples.push(self.measure_sample(baseline, Scenario::SharedLibraryEditWarmup, 0)?);
            samples.extend(self.measure_edit(
                Scenario::SharedLibraryEdited,
                rounds,
                &prevtest_variants,
            )?);
        }
        Ok(Measurements {
            samples,
            shared_edit_binaries,
        })
    }

    fn changed_test_binaries(
        &self,
        baseline: &Variant,
        original: &BTreeMap<String, blake3::Hash>,
    ) -> Result<Vec<String>> {
        let edited = self.binary_hashes(baseline)?;
        ensure!(
            edited.keys().eq(original.keys()),
            "edit changed the set of binaries"
        );
        let mut changed = Vec::new();
        for (id, hash) in edited {
            if original[&id] != hash {
                ensure!(!id.starts_with("program:"), "edit changed {id}");
                changed.push(id);
            }
        }
        Ok(changed)
    }

    fn measure_edit(
        &self,
        scenario: Scenario,
        rounds: usize,
        variants: &[(&Variant, &PathBuf)],
    ) -> Result<Vec<Sample>> {
        let mut samples = Vec::new();
        for round in 0..rounds {
            for i in 0..variants.len() {
                let (variant, data_dir) = variants[(i + round) % variants.len()];
                fs::remove_dir_all(data_dir)?;
                copy_dir(&data_dir.with_extension("snapshot"), data_dir)?;
                samples.push(self.measure_sample(variant, scenario, round + 1)?);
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
            paths.contains_key(&self.project.test_edit.binary_id),
            "unknown test binary {}, available: {:?}",
            self.project.test_edit.binary_id,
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
            "executed" | "rerun" => counts.executed = count.parse()?,
            _ => anyhow::bail!("unexpected wrapper result: {item} ({})", log_file.display()),
        }
    }
    let tests_run: u64 = summary
        .split_once(']')
        .and_then(|(_, stats)| stats.split_whitespace().next())
        .context("missing test count in nextest summary")?
        .parse()?;
    ensure!(
        counts.cached + counts.executed == tests_run,
        "incomplete wrapper reporting in {summary}"
    );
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
