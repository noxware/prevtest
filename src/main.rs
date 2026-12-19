mod config;
mod declared_inputs;
mod execution;
mod hashing;
mod identity;
mod invocation;
mod reporting;
mod runner;
mod storage;
#[cfg(feature = "timings")]
mod timings;

// By convention, commands like `timeout` use 125 for their own errors. Tests may return it too.
const WRAPPER_ERROR_EXIT_CODE: i32 = 125;

fn main() {
    #[cfg(feature = "timings")]
    let trace = timings::init();

    let mut exit_code = 0;
    let mut errors = Vec::new();

    match runner::run() {
        Ok(code) => exit_code = code,
        Err(error) => errors.push(error),
    }

    #[cfg(feature = "timings")]
    if let Some(trace) = trace
        && let Err(error) = trace.finish()
    {
        errors.push(error);
    }

    if !errors.is_empty() {
        for error in errors {
            eprintln!("prevtest: {error:#}");
        }

        exit_code = WRAPPER_ERROR_EXIT_CODE;
    }

    std::process::exit(exit_code);
}
