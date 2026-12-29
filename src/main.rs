mod config;
mod declared_inputs;
mod execution;
mod hashing;
mod identity;
mod invocation;
mod reporting;
mod runner;
mod sandbox;
mod storage;
#[cfg(feature = "timings")]
mod timings;

// By convention, commands like `timeout` use 125 for their own errors. Tests may return it too.
const WRAPPER_ERROR_EXIT_CODE: i32 = 125;

fn main() {
    #[cfg(feature = "timings")]
    let started_at = timings::monotonic_ns();
    let invocation = invocation::Invocation::parse();
    #[cfg(feature = "timings")]
    let parsed_at = timings::monotonic_ns();

    #[cfg(feature = "timings")]
    let trace = if let Ok(invocation) = &invocation
        && let Some(path) = &invocation.timings_file
    {
        let trace = timings::init(path.clone());
        trace.record("invocation.parse", started_at, parsed_at);
        Some(trace)
    } else {
        None
    };

    let mut exit_code = 0;
    let mut errors = Vec::new();

    match invocation.and_then(runner::run) {
        Ok(code) => exit_code = code,
        Err(error) => errors.push(error),
    }

    #[cfg(feature = "timings")]
    if let Some(trace) = trace {
        trace.record("wrapper.run", started_at, timings::monotonic_ns());
        if let Err(error) = trace.finish() {
            errors.push(error);
        }
    }

    if !errors.is_empty() {
        for error in errors {
            eprintln!("prevtest: {error:#}");
        }

        exit_code = WRAPPER_ERROR_EXIT_CODE;
    }

    std::process::exit(exit_code);
}
