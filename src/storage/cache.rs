//! Results of passed tests, which CI can save and restore.

use crate::{execution::CapturedOutput, identity::CacheKey, invocation::TestId};
use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};
use std::path::Path;

const DATABASE_FILENAME: &str = "cache.sqlite3";
const MIGRATIONS: &[&str] = &[include_str!("../../migrations/cache/001.sql")];

pub struct Cache(Connection);

impl Cache {
    #[cfg_attr(
        feature = "timings",
        tracing::instrument(name = "cache.open", skip_all)
    )]
    pub fn open(directory: &Path) -> Result<Self> {
        Ok(Self(super::open(directory, DATABASE_FILENAME, MIGRATIONS)?))
    }

    #[cfg_attr(
        feature = "timings",
        tracing::instrument(name = "cache.lookup", skip_all)
    )]
    pub fn get_result(&self, key: &CacheKey) -> Result<Option<CapturedOutput>> {
        Ok(self
            .0
            .query_row(
                "SELECT stdout, stderr FROM passed_test_results WHERE cache_key = ?1",
                [key.as_bytes()],
                |row| {
                    Ok(CapturedOutput {
                        stdout: row.get(0)?,
                        stderr: row.get(1)?,
                    })
                },
            )
            .optional()?)
    }

    #[cfg_attr(
        feature = "timings",
        tracing::instrument(name = "cache.store", skip_all)
    )]
    pub fn put_result(&self, key: &CacheKey, test: &TestId, output: &CapturedOutput) -> Result<()> {
        self.0.execute(
            "INSERT INTO passed_test_results (cache_key, binary_id, name, stdout, stderr)
             VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT(cache_key) DO UPDATE SET
             stdout = excluded.stdout, stderr = excluded.stderr",
            params![
                key.as_bytes(),
                test.binary_id.as_str(),
                test.test_name.as_str(),
                output.stdout,
                output.stderr
            ],
        )?;
        Ok(())
    }

    #[cfg_attr(
        feature = "timings",
        tracing::instrument(name = "cache.delete", skip_all)
    )]
    pub fn delete_result(&self, key: &CacheKey) -> Result<()> {
        self.0.execute(
            "DELETE FROM passed_test_results WHERE cache_key = ?1",
            [key.as_bytes()],
        )?;
        Ok(())
    }
}
