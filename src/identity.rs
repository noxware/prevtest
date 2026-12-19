//! Builds the cache key for one test invocation.

mod file;
mod inputs;

pub use file::FileStamp;

use crate::{
    declared_inputs::ResolvedInputs,
    hashing::{Digest, Hasher},
    invocation::{Invocation, TestId},
    storage::State,
};
use anyhow::{Context, Result};
use std::{ffi::OsString, os::unix::ffi::OsStrExt, path::Path};

#[cfg_attr(
    feature = "timings",
    tracing::instrument(name = "identity.cache_key", skip_all)
)]
pub fn cache_key(invocation: &Invocation, inputs: &ResolvedInputs) -> Result<CacheKey> {
    let binary_path = invocation.working_dir.join(&invocation.executable);
    let state = State::open(&invocation.state_dir)
        .with_context(|| format!("opening local state in {}", invocation.state_dir.display()))?;

    let declared_inputs_hash = inputs::hash(inputs, &invocation.workspace, &state)
        .with_context(|| format!("declared inputs for {}", invocation.test))?;
    let binary_hash = file::hash(&binary_path, &state)
        .with_context(|| format!("hashing test binary {}", binary_path.display()))?;

    // Only file hashing needs the state connection.
    drop(state);

    Ok(CacheKey::compute(CacheKeyParts {
        test: &invocation.test,
        binary_hash: &binary_hash,
        declared_inputs_hash: declared_inputs_hash.as_ref(),
        working_dir: &invocation.working_dir,
        workspace: &invocation.workspace,
        args: &invocation.args,
    }))
}

/// Bump only if previously cached results can be wrong for the same inputs.
const CACHE_KEY_VERSION: u16 = 1;

#[derive(Debug, PartialEq, Eq)]
pub struct CacheKey([u8; 32]);

struct CacheKeyParts<'a> {
    test: &'a TestId,
    binary_hash: &'a Digest,
    declared_inputs_hash: Option<&'a Digest>,
    working_dir: &'a Path,
    workspace: &'a Path,
    args: &'a [OsString],
}

impl CacheKey {
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    fn compute(parts: CacheKeyParts<'_>) -> Self {
        let mut hasher = Hasher::new();
        hasher.update_field(&CACHE_KEY_VERSION.to_le_bytes());

        if let Some(inputs) = parts.declared_inputs_hash {
            hasher
                .update_field(b"inputs")
                .update_field(inputs.as_bytes());
        }

        hasher.update_field(parts.binary_hash.as_bytes());
        hasher.update_field(parts.test.binary_id.as_str().as_bytes());
        hasher.update_field(parts.test.test_name.as_str().as_bytes());

        let cwd = parts
            .working_dir
            .strip_prefix(parts.workspace)
            .unwrap_or(parts.working_dir);
        hasher.update_field(cwd.as_os_str().as_bytes());

        for arg in parts.args {
            hasher.update_field(arg.as_bytes());
        }

        Self(*hasher.finalize().as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        hashing::hash,
        invocation::{BinaryId, TestName},
    };

    fn key_parts<'a>(test: &'a TestId, binary_hash: &'a Digest) -> CacheKeyParts<'a> {
        CacheKeyParts {
            test,
            binary_hash,
            declared_inputs_hash: None,
            working_dir: Path::new("/workspace"),
            workspace: Path::new("/workspace"),
            args: &[],
        }
    }

    #[test]
    fn key_distinguishes_binary_content_and_test_context() {
        let mut test = TestId {
            binary_id: BinaryId::new("binary".into()),
            test_name: TestName::new("first".into()),
        };
        let binary_hash = hash(b"before");
        let original = CacheKey::compute(key_parts(&test, &binary_hash));

        assert_ne!(
            original,
            CacheKey::compute(key_parts(&test, &hash(b"after")))
        );
        assert_ne!(
            original,
            CacheKey::compute(CacheKeyParts {
                working_dir: Path::new("/workspace/package"),
                ..key_parts(&test, &binary_hash)
            })
        );

        test.binary_id = BinaryId::new("other".into());
        assert_ne!(original, CacheKey::compute(key_parts(&test, &binary_hash)));

        test.binary_id = BinaryId::new("binary".into());
        test.test_name = TestName::new("second".into());
        assert_ne!(original, CacheKey::compute(key_parts(&test, &binary_hash)));
    }

    #[test]
    fn argument_boundaries_and_order_affect_the_key() {
        let test = TestId {
            binary_id: BinaryId::new("binary".into()),
            test_name: TestName::new("test".into()),
        };
        let binary_hash = hash(b"contents");
        let key = |args: &[&str]| {
            let args: Vec<_> = args.iter().map(OsString::from).collect();
            CacheKey::compute(CacheKeyParts {
                args: &args,
                ..key_parts(&test, &binary_hash)
            })
        };

        assert_ne!(key(&["ab", "c"]), key(&["a", "bc"]));
        assert_ne!(key(&["a", "b"]), key(&["b", "a"]));
        assert_ne!(key(&[]), key(&[""]));
    }
}
