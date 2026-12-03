//! Writes span durations to a profiling log shared by the wrappers.

use std::{env, fs::OpenOptions, sync::Mutex};
use tracing_subscriber::fmt::format::FmtSpan;

pub fn init() {
    let Some(path) = env::var_os("PREVTEST_TIMINGS_FILE") else {
        return;
    };
    match OpenOptions::new().create(true).append(true).open(&path) {
        Ok(file) => tracing_subscriber::fmt()
            .with_target(false)
            .with_span_events(FmtSpan::CLOSE)
            .with_writer(Mutex::new(file))
            .init(),
        Err(error) => eprintln!("prevtest: could not open timings file {path:?}: {error}"),
    }
}
