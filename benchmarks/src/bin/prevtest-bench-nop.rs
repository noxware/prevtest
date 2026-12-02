//! A pass-through wrapper for measuring the cost of wrapping a test.

use std::{env, os::unix::process::ExitStatusExt, process};

fn main() -> std::io::Result<()> {
    let mut args = env::args_os().skip(1);
    let command = args.next().ok_or(std::io::ErrorKind::InvalidInput)?;
    let status = process::Command::new(command).args(args).status()?;
    let code = status
        .code()
        .unwrap_or_else(|| 128 + status.signal().unwrap_or(0));
    process::exit(code);
}
