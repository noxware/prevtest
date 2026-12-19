//! Hashes declared inputs by logical name and current contents.

use super::file;
use crate::{
    declared_inputs::{ResolvedInputs, WorkspacePath},
    hashing::{Digest, Hasher},
    storage::State,
};
use anyhow::{Context, Result, ensure};
use std::{os::unix::ffi::OsStrExt, path::Path};

#[cfg_attr(
    feature = "timings",
    tracing::instrument(name = "inputs.hash", skip_all)
)]
pub(super) fn hash(
    inputs: &ResolvedInputs,
    workspace: &Path,
    state: &State,
) -> Result<Option<Digest>> {
    if inputs.paths.is_empty() && inputs.binaries.is_empty() && inputs.env.is_empty() {
        return Ok(None);
    }

    let mut hasher = Hasher::new();

    for input in &inputs.paths {
        let digest = hash_tree(input, workspace, state)
            .with_context(|| format!("reading declared input {}", input.name))?;
        hasher
            .update_field(b"path")
            .update_field(input.name.as_bytes())
            .update_field(digest.as_bytes());
    }

    for binary in &inputs.binaries {
        let digest = file::hash(&binary.path, state)?;
        hasher
            .update_field(b"bin")
            .update_field(binary.name.as_bytes())
            .update_field(digest.as_bytes());
    }

    for var in &inputs.env {
        hasher
            .update_field(b"env")
            .update_field(var.name.as_bytes());

        match &var.value {
            Some(value) => hasher.update_field(b"set").update_field(value.as_bytes()),
            None => hasher.update_field(b"unset"),
        };
    }

    Ok(Some(hasher.finalize()))
}

fn hash_tree(input: &WorkspacePath, workspace: &Path, state: &State) -> Result<Digest> {
    let mut hasher = Hasher::new();
    let entries = walkdir::WalkDir::new(&input.path)
        .follow_links(true)
        .sort_by_file_name();

    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        hasher.update_field(path.strip_prefix(&input.path)?.as_os_str().as_bytes());

        if entry.path_is_symlink() {
            let target = if entry.depth() == 0 {
                &input.canonical
            } else {
                &path.canonicalize()?
            };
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
                .update_field(file::hash(path, state)?.as_bytes());
        }
    }

    Ok(hasher.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::declared_inputs::{DeclaredFile, DeclaredInputs};
    use std::{collections::BTreeSet, fs, os::unix::fs::symlink};

    fn digest(workspace: &Path, name: &str, state: &State) -> Result<Digest> {
        let declarations = DeclaredInputs {
            files: BTreeSet::from([DeclaredFile::Path(name.into())]),
            ..Default::default()
        };
        let inputs = declarations.resolve(workspace)?;

        hash(&inputs, workspace, state)?.context("expected a digest")
    }

    #[test]
    fn directory_digest_tracks_relative_paths_and_file_contents() {
        let project = tempfile::tempdir().unwrap();
        let root = project.path().canonicalize().unwrap();
        let original = root.join("original");
        let relocated = root.join("relocated");
        let state = State::open(&root.join("state")).unwrap();
        let fixtures = |workspace: &Path| digest(workspace, "fixtures", &state).unwrap();

        for root in [&original, &relocated] {
            fs::create_dir_all(root.join("fixtures/nested")).unwrap();
            fs::write(root.join("fixtures/nested/value"), "one").unwrap();
        }

        let initial = fixtures(&original);
        assert_eq!(fixtures(&relocated), initial);

        let file = relocated.join("fixtures/nested/value");
        fs::write(&file, "two").unwrap();
        let edited = fixtures(&relocated);
        assert_ne!(edited, initial);

        fs::rename(&file, file.with_file_name("other")).unwrap();
        assert_ne!(fixtures(&relocated), edited);

        fs::remove_file(file.with_file_name("other")).unwrap();
        let empty = fixtures(&relocated);
        assert_ne!(empty, edited);

        fs::create_dir(relocated.join("fixtures/added")).unwrap();
        assert_ne!(fixtures(&relocated), empty);
    }

    #[test]
    fn symlink_targets_affect_both_file_and_directory_digests() {
        let project = tempfile::tempdir().unwrap();
        let root = project.path().canonicalize().unwrap();
        let state = State::open(&root.join("state")).unwrap();
        let link = root.join("fixtures/link");
        fs::create_dir(root.join("fixtures")).unwrap();
        fs::write(root.join("a"), "same").unwrap();
        fs::write(root.join("b"), "same").unwrap();

        symlink("../a", &link).unwrap();
        let file = digest(&root, "fixtures/link", &state).unwrap();
        let directory = digest(&root, "fixtures", &state).unwrap();

        fs::remove_file(&link).unwrap();
        symlink("../b", &link).unwrap();
        assert_ne!(digest(&root, "fixtures/link", &state).unwrap(), file);
        assert_ne!(digest(&root, "fixtures", &state).unwrap(), directory);
    }
}
