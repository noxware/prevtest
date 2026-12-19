//! Nextest wrapper reporting.

use anyhow::{Context, Result};
use std::{fs, path::Path};

pub enum Outcome {
    Cached,
    CacheMiss,
    Forced,
}

pub fn write(path: Option<&Path>, outcome: Outcome) -> Result<()> {
    let Some(path) = path else {
        return Ok(());
    };

    let json = match outcome {
        Outcome::Cached => r#"{"label":"cached","category":"cached"}"#,
        Outcome::CacheMiss => r#"{"label":"rerun: cache miss","category":"rerun"}"#,
        Outcome::Forced => r#"{"label":"rerun: forced","category":"rerun"}"#,
    };

    #[cfg(feature = "timings")]
    let _span = tracing::info_span!("report.write").entered();

    fs::write(path, json).with_context(|| format!("writing wrapper report to {}", path.display()))
}
