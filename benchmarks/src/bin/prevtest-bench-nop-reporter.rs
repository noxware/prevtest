//! A pass-through wrapper that sends a nextest report for each executed test.

use std::{env, os::unix::process::ExitStatusExt, process};

fn main() -> std::io::Result<()> {
    let mut args = env::args_os().skip(1);
    let command = args.next().ok_or(std::io::ErrorKind::InvalidInput)?;
    let status = process::Command::new(command).args(args).status()?;
    let code = status
        .code()
        .unwrap_or_else(|| 128 + status.signal().unwrap_or(0));
    let path = env::var_os("NEXTEST_RUN_WRAPPER_REPORT")
        .ok_or_else(|| std::io::Error::other("missing NEXTEST_RUN_WRAPPER_REPORT"))?;
    std::fs::write(path, r#"{"label":"executed","category":"executed"}"#)?;
    process::exit(code);
}
