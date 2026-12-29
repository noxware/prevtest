//! Collects one wrapper's spans and appends them to a shared Chrome trace.

use anyhow::Context as _;
use serde_json::{Value, json};
use std::{
    env,
    fs::OpenOptions,
    io::{self, Read, Seek, SeekFrom, Write},
    path::PathBuf,
    process,
    sync::{Arc, Mutex},
};
use tracing::{
    Subscriber,
    span::{Attributes, Id},
};
use tracing_subscriber::{Layer, layer::Context, prelude::*, registry::LookupSpan};

// Match Instant on macOS and Linux so system sleep is excluded from spans.
#[cfg(target_vendor = "apple")]
const MONOTONIC_CLOCK_ID: libc::clockid_t = libc::CLOCK_UPTIME_RAW;
#[cfg(not(target_vendor = "apple"))]
const MONOTONIC_CLOCK_ID: libc::clockid_t = libc::CLOCK_MONOTONIC;

pub fn monotonic_ns() -> Option<i128> {
    let mut now = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: clock_gettime writes to a valid timespec and does not retain the pointer.
    let result = unsafe { libc::clock_gettime(MONOTONIC_CLOCK_ID, &mut now) };
    (result == 0).then(|| i128::from(now.tv_sec) * 1_000_000_000 + i128::from(now.tv_nsec))
}

#[derive(Clone, Default)]
struct Spans(Arc<Mutex<Vec<Value>>>);

impl<S: Subscriber + for<'a> LookupSpan<'a>> Layer<S> for Spans {
    fn on_new_span(&self, _: &Attributes<'_>, id: &Id, ctx: Context<'_, S>) {
        if let Some(start) = monotonic_ns() {
            ctx.span(id).unwrap().extensions_mut().insert(start);
        }
    }

    fn on_close(&self, id: Id, ctx: Context<'_, S>) {
        let Some(end) = monotonic_ns() else { return };
        let span = ctx.span(&id).unwrap();
        let Some(start) = span.extensions().get::<i128>().copied() else {
            return;
        };

        self.record(span.name(), start, end);
    }
}

impl Spans {
    fn record(&self, name: &str, start: i128, end: i128) {
        // These spans cover synchronous operations on the wrapper's main thread.
        self.0.lock().unwrap().push(json!({
            "name": name, "ph": "X", "pid": process::id(), "tid": 1,
            "ts": start as f64 / 1000.0, "dur": (end - start) as f64 / 1000.0,
        }));
    }
}

pub struct Trace {
    path: PathBuf,
    spans: Spans,
}

pub fn init(path: PathBuf) -> Trace {
    let spans = Spans::default();
    tracing_subscriber::registry().with(spans.clone()).init();

    Trace { path, spans }
}

impl Trace {
    pub fn record(&self, name: &str, start: Option<i128>, end: Option<i128>) {
        if let (Some(start), Some(end)) = (start, end) {
            self.spans.record(name, start, end);
        }
    }

    pub fn finish(self) -> anyhow::Result<()> {
        self.write()
            .with_context(|| format!("writing timings to {}", self.path.display()))
    }

    fn write(&self) -> io::Result<()> {
        let binary = env::var("NEXTEST_BINARY_ID").unwrap_or_default();
        let test = env::var("NEXTEST_TEST_NAME").unwrap_or_default();
        let mut events = self.spans.0.lock().unwrap();
        for event in events.iter_mut() {
            event["args"] = json!({"binary": binary, "test": test});
        }
        events.push(json!({
            "ph": "M", "name": "process_name", "pid": process::id(), "tid": 1,
            "args": {"name": format!("{binary} {test}")}
        }));
        let mut batch = serde_json::to_vec(&*events)?;

        // Serialize only the final append. All span measurement is already finished.
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&self.path)?;
        file.lock()?;
        if file.metadata()?.len() > 0 {
            file.seek(SeekFrom::End(-1))?;
            let mut end = [0];
            file.read_exact(&mut end)?;
            if end != *b"]" {
                return Err(io::Error::other("expected a prevtest JSON trace"));
            }
            file.seek(SeekFrom::End(-1))?;
            batch[0] = b',';
        }
        file.write_all(&batch)
    }
}
