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

    let result = runner::run();
    #[cfg(feature = "timings")]
    if let Some(trace) = trace {
        trace.finish();
    }
    match result {
        Ok(code) => std::process::exit(code),
        Err(error) => {
            eprintln!("prevtest: {error:#}");
            std::process::exit(WRAPPER_ERROR_EXIT_CODE);
        }
    }
}
