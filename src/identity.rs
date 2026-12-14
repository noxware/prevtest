//! Identifies test inputs: content hashes of files and cache keys.

use crate::{
    hashing::{self, Digest, Hasher},
    invocation::TestId,
    storage::State,
};
use anyhow::{Context, Result, ensure};
use std::{
    ffi::OsString,
    fs::{File, Metadata},
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::Path,
};

/// Returns the hash of a file's contents. With local state, a hash saved for the
/// same file metadata is reused. A new hash is saved only if the file last changed
/// before it was read, according to the filesystem's own clock, so a later write
/// within the same timestamp tick can't leave the metadata unchanged. Problems
/// with the local state only cost a rehash.
#[cfg_attr(feature = "timings", tracing::instrument(name = "file.hash", skip_all))]
pub fn file_hash(path: &Path, state: Option<&State>) -> Result<Digest> {
    let metadata = FileMetadata::read(path)?;
    let Some(state) = state else {
        return hash_contents(path);
    };

    let stamp = metadata.to_stamp();
    if let Some(hash) = saved_hash(state, path, &stamp) {
        return Ok(hash);
    }

    // Read the clock before the contents. A write after the read gets a timestamp
    // no earlier than the clock, while saving requires a change strictly before
    // it, so the saved stamp can't match the rewritten file.
    let clock = match state.touch_clock() {
        Ok(clock) => FileMetadata::from(&clock),
        Err(error) => {
            on_state_error(path, &error);
            return hash_contents(path);
        }
    };
    if !metadata.changed_before(&clock) {
        return hash_contents(path);
    }

    let _lock = match state.lock_path(path) {
        Ok(lock) => lock,
        Err(error) => {
            on_state_error(path, &error);
            return hash_contents(path);
        }
    };

    // The file or its saved hash may have changed while we waited for the lock.
    if FileMetadata::read(path)?.to_stamp() != stamp {
        return hash_contents(path);
    }
    if let Some(hash) = saved_hash(state, path, &stamp) {
        return Ok(hash);
    }

    let hash = hash_contents(path)?;
    if let Err(error) = state.put_file_hash(path, &stamp, &hash) {
        on_state_error(path, &error);
    }
    Ok(hash)
}

fn hash_contents(path: &Path) -> Result<Digest> {
    let file = File::open(path)?;
    Ok(hashing::hash_reader(file)?)
}

fn saved_hash(state: &State, path: &Path, stamp: &FileStamp) -> Option<Digest> {
    match state.get_file_hash(path, stamp) {
        Ok(hash) => hash,
        Err(error) => {
            on_state_error(path, &error);
            None
        }
    }
}

fn on_state_error(path: &Path, error: &anyhow::Error) {
    eprintln!(
        "prevtest: file hash cache failed for {}: {error:#}",
        path.display()
    );
}

/// Metadata that changes when a file is rewritten or replaced, but not when it
/// is read.
struct FileMetadata {
    dev: u64,
    ino: u64,
    size: u64,
    mode: u32,
    uid: u32,
    gid: u32,
    /// Seconds and nanoseconds since the Unix epoch.
    mtime: (i64, i64),
    ctime: (i64, i64),
}

impl FileMetadata {
    fn read(path: &Path) -> Result<Self> {
        let metadata = path
            .metadata()
            .with_context(|| format!("reading {}", path.display()))?;
        ensure!(
            metadata.is_file(),
            "{} is not a regular file",
            path.display()
        );
        Ok(Self::from(&metadata))
    }

    /// Whether this file last changed before `other` was last modified. Timestamps
    /// from different filesystems may come from different clocks or granularities,
    /// so they never compare as earlier.
    fn changed_before(&self, other: &FileMetadata) -> bool {
        self.dev == other.dev && self.mtime.max(self.ctime) < other.mtime
    }

    /// Digest of the metadata, telling whether a hash saved for the file still
    /// applies.
    fn to_stamp(&self) -> FileStamp {
        let mut hasher = Hasher::new();
        for value in [self.dev, self.ino, self.size] {
            hasher.update(&value.to_le_bytes());
        }
        for value in [self.mode, self.uid, self.gid] {
            hasher.update(&value.to_le_bytes());
        }
        for value in [self.mtime.0, self.mtime.1, self.ctime.0, self.ctime.1] {
            hasher.update(&value.to_le_bytes());
        }
        FileStamp::new(hasher.finalize())
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct FileStamp(Digest);

impl FileStamp {
    pub fn new(digest: Digest) -> Self {
        Self(digest)
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        self.0.as_bytes()
    }
}

impl From<&Metadata> for FileMetadata {
    fn from(metadata: &Metadata) -> Self {
        Self {
            dev: metadata.dev(),
            ino: metadata.ino(),
            size: metadata.size(),
            mode: metadata.mode(),
            uid: metadata.uid(),
            gid: metadata.gid(),
            mtime: (metadata.mtime(), metadata.mtime_nsec()),
            ctime: (metadata.ctime(), metadata.ctime_nsec()),
        }
    }
}

/// Bump only if previously cached results can be wrong for the same inputs.
const CACHE_KEY_VERSION: u16 = 1;

#[derive(Debug, PartialEq, Eq)]
pub struct CacheKey([u8; 32]);

pub struct CacheKeyParts<'a> {
    pub test: &'a TestId,
    pub binary_hash: &'a Digest,
    pub declared_inputs_hash: Option<&'a Digest>,
    pub working_dir: &'a Path,
    pub workspace: &'a Path,
    pub args: &'a [OsString],
}

impl CacheKey {
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    pub fn compute(parts: CacheKeyParts<'_>) -> Self {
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
    use std::{fs, thread, time::Duration};

    fn stamp(path: &Path) -> FileStamp {
        FileMetadata::read(path).unwrap().to_stamp()
    }

    fn metadata(dev: u64, mtime: (i64, i64), ctime: (i64, i64)) -> FileMetadata {
        FileMetadata {
            dev,
            ino: 1,
            size: 6,
            mode: 0o100644,
            uid: 501,
            gid: 20,
            mtime,
            ctime,
        }
    }

    /// Waits until the state's clock passes the file's last change, which takes
    /// up to one timestamp tick of the filesystem.
    fn wait_for_clock(path: &Path, state: &State) {
        for _ in 0..5000 {
            let clock = FileMetadata::from(&state.touch_clock().unwrap());
            if FileMetadata::read(path).unwrap().changed_before(&clock) {
                return;
            }
            thread::sleep(Duration::from_millis(1));
        }
        panic!("the filesystem clock did not advance");
    }

    #[test]
    fn stamp_ignores_reads() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("input");
        fs::write(&path, b"contents").unwrap();
        let before = stamp(&path);
        hashing::hash_reader(File::open(&path).unwrap()).unwrap();
        assert_eq!(stamp(&path), before);
    }

    #[test]
    fn stamp_changes_with_ctime_alone() {
        let original = metadata(1, (100, 5), (100, 5));
        let rewritten = metadata(1, (100, 5), (100, 6));
        assert_ne!(original.to_stamp(), rewritten.to_stamp());
    }

    #[test]
    fn changes_compare_with_a_clock_on_the_same_filesystem_only() {
        let clock = metadata(1, (100, 5), (100, 5));
        assert!(metadata(1, (100, 4), (100, 4)).changed_before(&clock));
        // Within the same tick, a later write could keep the same timestamps.
        assert!(!metadata(1, (100, 5), (100, 5)).changed_before(&clock));
        assert!(!metadata(1, (100, 4), (100, 5)).changed_before(&clock));
        assert!(!metadata(1, (101, 0), (101, 0)).changed_before(&clock));
        assert!(!metadata(2, (100, 4), (100, 4)).changed_before(&clock));
    }

    #[test]
    fn reuses_saved_file_hash_only_while_its_stamp_matches() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("input");
        fs::write(&path, b"contents").unwrap();
        let state = State::open(&dir.path().join("state")).unwrap();

        // A saved hash that differs from the contents shows it was reused.
        let saved = hash(b"saved");
        state.put_file_hash(&path, &stamp(&path), &saved).unwrap();
        assert_eq!(file_hash(&path, Some(&state)).unwrap(), saved);

        let other_stamp = FileStamp::new(Digest::from_bytes([0; 32]));
        state.put_file_hash(&path, &other_stamp, &saved).unwrap();
        assert_eq!(file_hash(&path, Some(&state)).unwrap(), hash(b"contents"));
    }

    #[test]
    fn saves_file_hash_once_the_clock_passes_the_last_change() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("input");
        fs::write(&path, b"contents").unwrap();
        let state = State::open(&dir.path().join("state")).unwrap();

        wait_for_clock(&path, &state);
        file_hash(&path, Some(&state)).unwrap();
        assert_eq!(
            state.get_file_hash(&path, &stamp(&path)).unwrap(),
            Some(hash(b"contents"))
        );
    }

    #[test]
    fn replaced_file_hash_is_not_saved_under_the_old_stamp() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("input");
        let replacement = dir.path().join("replacement");
        fs::write(&path, b"A").unwrap();
        fs::write(&replacement, b"B").unwrap();
        let original_stamp = stamp(&path);

        let state_dir = dir.path().join("state");
        let state = State::open(&state_dir).unwrap();
        wait_for_clock(&path, &state);
        let clock = state_dir.join("clock");
        fs::remove_file(&clock).unwrap();

        let digest = thread::scope(|scope| {
            let lock = state.lock_path(&path).unwrap();
            let reader = scope.spawn(|| {
                let state = State::open(&state_dir).unwrap();
                file_hash(&path, Some(&state)).unwrap()
            });

            // Recreating the clock means the reader already looked up A's stamp.
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while !clock.try_exists().unwrap() {
                assert!(
                    std::time::Instant::now() < deadline,
                    "reader never touched the clock"
                );
                thread::sleep(Duration::from_millis(1));
            }
            fs::rename(&replacement, &path).unwrap();
            drop(lock);
            reader.join().unwrap()
        });

        assert_eq!(digest, hash(b"B"));
        assert_eq!(state.get_file_hash(&path, &original_stamp).unwrap(), None);
    }

    #[test]
    fn hashes_without_saving_when_the_clock_is_unusable() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("input");
        fs::write(&path, b"contents").unwrap();
        let state_dir = dir.path().join("state");
        let state = State::open(&state_dir).unwrap();
        fs::create_dir(state_dir.join("clock")).unwrap();

        assert_eq!(file_hash(&path, Some(&state)).unwrap(), hash(b"contents"));
        assert_eq!(state.get_file_hash(&path, &stamp(&path)).unwrap(), None);
    }

    #[test]
    fn hashes_files_without_local_state() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("input");
        fs::write(&path, b"contents").unwrap();
        assert_eq!(file_hash(&path, None).unwrap(), hash(b"contents"));
    }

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
