use std::{env, os::unix::process::ExitStatusExt, process};

fn main() -> std::io::Result<()> {
    let mut args = env::args_os().skip(1);
    let command = args.next().ok_or(std::io::ErrorKind::InvalidInput)?;
    let status = process::Command::new(command).args(args).status()?;
    if let Some(signal) = status.signal() {
        // SAFETY: the child returned a valid signal. Restore its default action
        // (Rust ignores SIGPIPE) and send it to this single-threaded wrapper.
        unsafe {
            libc::signal(signal, libc::SIG_DFL);
            libc::raise(signal);
        }
        process::exit(128 + signal);
    }
    process::exit(status.code().unwrap_or(1));
}
