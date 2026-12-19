//! Hashes file contents and reuses saved hashes based on filesystem metadata.

use crate::{
    hashing::{self, Digest, Hasher},
    storage::State,
};
use anyhow::{Context, Result, ensure};
use std::{
    fs::{File, Metadata},
    os::unix::fs::MetadataExt,
    path::Path,
};

/// Returns the file's content hash, reusing it when the metadata matches.
///
/// A new hash is saved only if the file's last change strictly predates
/// the filesystem timestamp taken before reading it.
#[cfg_attr(feature = "timings", tracing::instrument(name = "file.hash", skip_all))]
pub(super) fn hash(path: &Path, state: &State) -> Result<Digest> {
    let metadata = FileMetadata::read(path)?;
    let stamp = metadata.to_stamp();

    if let Some(hash) = state.get_file_hash(path, &stamp)? {
        return Ok(hash);
    }

    // Read the clock before the contents. A write after the read gets a timestamp
    // no earlier than the clock, while saving requires a change strictly before
    // it, so the saved stamp can't match the rewritten file.
    let clock = FileMetadata::from(&state.touch_clock()?);

    if !metadata.changed_before(&clock) {
        return hash_contents(path);
    }

    let _lock = state.lock_path(path)?;

    // The file or its saved hash may have changed while we waited for the lock.
    if FileMetadata::read(path)?.to_stamp() != stamp {
        return hash_contents(path);
    }

    if let Some(hash) = state.get_file_hash(path, &stamp)? {
        return Ok(hash);
    }

    let hash = hash_contents(path)?;
    state.put_file_hash(path, &stamp, &hash)?;

    Ok(hash)
}

fn hash_contents(path: &Path) -> Result<Digest> {
    let file = File::open(path)?;
    Ok(hashing::hash_reader(file)?)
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

#[cfg(test)]
mod tests {
    use super::*;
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
        let saved = hashing::hash(b"saved");
        state.put_file_hash(&path, &stamp(&path), &saved).unwrap();
        assert_eq!(hash(&path, &state).unwrap(), saved);

        let other_stamp = FileStamp::new(Digest::from_bytes([0; 32]));
        state.put_file_hash(&path, &other_stamp, &saved).unwrap();
        assert_eq!(hash(&path, &state).unwrap(), hashing::hash(b"contents"));
    }

    #[test]
    fn saves_file_hash_once_the_clock_passes_the_last_change() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("input");
        fs::write(&path, b"contents").unwrap();
        let state = State::open(&dir.path().join("state")).unwrap();

        wait_for_clock(&path, &state);

        hash(&path, &state).unwrap();
        assert_eq!(
            state.get_file_hash(&path, &stamp(&path)).unwrap(),
            Some(hashing::hash(b"contents"))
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
                hash(&path, &state).unwrap()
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

        assert_eq!(digest, hashing::hash(b"B"));
        assert_eq!(state.get_file_hash(&path, &original_stamp).unwrap(), None);
    }

    #[test]
    fn reports_an_unusable_state_clock() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("input");
        fs::write(&path, b"contents").unwrap();
        let state_dir = dir.path().join("state");
        let state = State::open(&state_dir).unwrap();
        fs::create_dir(state_dir.join("clock")).unwrap();

        assert!(hash(&path, &state).is_err());
    }
}
