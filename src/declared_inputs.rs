//! Fingerprints declared inputs by logical name and current contents.

use crate::{
    hashing::{Digest, Hasher},
    identity::file_hash,
    storage::State,
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{collections::BTreeSet, env, os::unix::ffi::OsStrExt, path::Path};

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

/// Computes a digest of the test's declared inputs.
#[cfg_attr(
    feature = "timings",
    tracing::instrument(name = "inputs.hash", skip_all)
)]
pub fn fingerprint(
    inputs: &DeclaredInputs,
    workspace: &Path,
    state: &State,
) -> Result<Option<Digest>> {
    if inputs.files.is_empty() && inputs.env.is_empty() {
        return Ok(None);
    }

    let mut hasher = Hasher::new();
    for input in &inputs.files {
        match input {
            DeclaredFile::Path(name) => {
                ensure!(
                    !name.is_empty() && Path::new(name).is_relative(),
                    "expected a workspace-relative input: {name:?}"
                );
                let digest = hash_tree(workspace, Path::new(name), state)
                    .with_context(|| format!("reading declared input {name}"))?;
                hasher
                    .update_field(b"path")
                    .update_field(name.as_bytes())
                    .update_field(digest.as_bytes());
            }
            DeclaredFile::Binary { bin } => {
                ensure!(
                    !bin.is_empty() && !bin.contains(['=', '\0', '/']),
                    "invalid Cargo target name: {bin:?}"
                );
                let var = format!("NEXTEST_BIN_EXE_{bin}");
                let path = env::var_os(&var)
                    .with_context(|| format!("declared binary {bin}: {var} is missing"))?;
                let digest = file_hash(Path::new(&path), state)?;
                hasher
                    .update_field(b"bin")
                    .update_field(bin.as_bytes())
                    .update_field(digest.as_bytes());
            }
        }
    }

    for name in &inputs.env {
        ensure!(
            !name.is_empty() && !name.contains(['=', '\0']),
            "invalid environment variable name: {name:?}"
        );

        hasher.update_field(b"env").update_field(name.as_bytes());
        match env::var_os(name) {
            Some(value) => hasher.update_field(b"set").update_field(value.as_bytes()),
            None => hasher.update_field(b"unset"),
        };
    }

    Ok(Some(hasher.finalize()))
}

fn hash_tree(workspace: &Path, name: &Path, state: &State) -> Result<Digest> {
    let mut hasher = Hasher::new();
    let root = workspace.join(name);
    let resolved = root.canonicalize()?;
    ensure!(
        resolved.starts_with(workspace),
        "input resolves outside the workspace"
    );
    for entry in walkdir::WalkDir::new(&root)
        .follow_links(true)
        .sort_by_file_name()
    {
        let entry = entry?;
        let path = entry.path();
        hasher.update_field(path.strip_prefix(&root)?.as_os_str().as_bytes());
        if entry.path_is_symlink() {
            let target = path.canonicalize()?;
            let relative = target
                .strip_prefix(workspace)
                .context("symlink resolves outside the workspace")?;
            hasher
                .update_field(b"link")
                .update_field(relative.as_os_str().as_bytes());
        }
        if entry.file_type().is_dir() {
            hasher.update_field(b"directory");
        } else {
            ensure!(
                entry.file_type().is_file(),
                "expected a regular file at {}",
                path.display()
            );
            hasher
                .update_field(b"file")
                .update_field(file_hash(path, state)?.as_bytes());
        }
    }
    Ok(hasher.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn directory_digest_tracks_relative_paths_and_file_contents() {
        let project = tempfile::tempdir().unwrap();
        let inputs = DeclaredInputs {
            files: BTreeSet::from([DeclaredFile::Path("fixtures".into())]),
            ..Default::default()
        };
        let root = project.path().canonicalize().unwrap();
        let original = root.join("original");
        let relocated = root.join("relocated");
        let state = State::open(&root.join("state")).unwrap();
        let digest = |workspace: &Path| fingerprint(&inputs, workspace, &state).unwrap().unwrap();
        for root in [&original, &relocated] {
            fs::create_dir_all(root.join("fixtures/nested")).unwrap();
            fs::write(root.join("fixtures/nested/value"), "one").unwrap();
        }
        let initial = digest(&original);
        assert_eq!(digest(&relocated), initial);

        let file = relocated.join("fixtures/nested/value");
        fs::write(&file, "two").unwrap();
        let edited = digest(&relocated);
        assert_ne!(edited, initial);
        fs::rename(&file, file.with_file_name("other")).unwrap();
        assert_ne!(digest(&relocated), edited);
        fs::remove_file(file.with_file_name("other")).unwrap();
        let empty = digest(&relocated);
        assert_ne!(empty, edited);
        fs::create_dir(relocated.join("fixtures/added")).unwrap();
        assert_ne!(digest(&relocated), empty);
    }
}
