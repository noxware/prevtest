//! Resolves declared dependencies to workspace paths, helper binaries and environment values.

use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{
    collections::BTreeSet,
    env,
    ffi::OsString,
    path::{Path, PathBuf},
};

#[derive(Debug, Default)]
pub struct DeclaredInputs {
    pub files: BTreeSet<DeclaredFile>,
    pub env: BTreeSet<String>,
}

#[derive(Clone, Debug, Ord, PartialOrd, PartialEq, Eq, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum DeclaredFile {
    Path(String),
    Binary { bin: String },
}

#[derive(Default)]
pub struct ResolvedInputs {
    pub paths: Vec<WorkspacePath>,
    pub binaries: Vec<ResolvedBinary>,
    pub env: Vec<ResolvedEnvVar>,
}

pub struct WorkspacePath {
    pub name: String,
    pub path: PathBuf,
    pub canonical: PathBuf,
}

pub struct ResolvedBinary {
    pub name: String,
    pub path: PathBuf,
}

pub struct ResolvedEnvVar {
    pub name: String,
    pub value: Option<OsString>,
}

impl DeclaredInputs {
    #[cfg_attr(
        feature = "timings",
        tracing::instrument(name = "inputs.resolve", skip_all)
    )]
    pub fn resolve(self, workspace: &Path) -> Result<ResolvedInputs> {
        let mut inputs = ResolvedInputs::default();

        for file in self.files {
            match file {
                DeclaredFile::Path(name) => {
                    inputs.paths.push(WorkspacePath::resolve(workspace, name)?);
                }
                DeclaredFile::Binary { bin } => {
                    ensure!(
                        !bin.is_empty() && !bin.contains(['=', '\0', '/']),
                        "invalid Cargo target name: {bin:?}"
                    );

                    let var = format!("NEXTEST_BIN_EXE_{bin}");
                    let path = env::var_os(&var)
                        .with_context(|| format!("declared binary {bin}: {var} is missing"))?;
                    inputs.binaries.push(ResolvedBinary {
                        name: bin,
                        path: path.into(),
                    });
                }
            }
        }

        for name in self.env {
            ensure!(
                !name.is_empty() && !name.contains(['=', '\0']),
                "invalid environment variable name: {name:?}"
            );

            let value = env::var_os(&name);
            inputs.env.push(ResolvedEnvVar { name, value });
        }

        Ok(inputs)
    }
}

impl WorkspacePath {
    fn resolve(workspace: &Path, name: String) -> Result<Self> {
        ensure!(
            !name.is_empty() && Path::new(&name).is_relative(),
            "expected a workspace-relative input: {name:?}"
        );

        let path = workspace.join(&name);
        let canonical = path
            .canonicalize()
            .with_context(|| format!("reading declared input {name}"))?;

        ensure!(
            canonical.starts_with(workspace),
            "reading declared input {name}: input resolves outside the workspace"
        );

        Ok(Self {
            name,
            path,
            canonical,
        })
    }
}
