# Wrapper benchmarks

From the workspace root:

```sh
cargo run --locked -p prevtest-bench
```

The runner builds the tools in release mode and runs each project's suite using
Cargo's test profile. Each variant gets a warmup, followed by three timed samples per
case. The edit and rebuild happen outside the timer, in a temporary checkout
with its own target directory. After the rebuild, upstream nextest runs the
edited suite once without a wrapper before sampling starts.

[suite.toml](suite.toml) selects the repositories and revisions. A revision
can be a full commit SHA or a branch. Each project entry specifies its
nextest arguments, an edit patch, the test binary it changes, and any other
executables to check. Patch paths are relative to the config file. Pass runner
options after `--`, for example `cargo run -p prevtest-bench -- --config other.toml --rounds 5`.

Each run writes one `report.md` covering all projects under `benchmarks/reports/<run>/`.
Each project's subdirectory holds its raw timings and logs. Use `--output DIR` to choose another destination.
The runner keeps installed tools under `prevtest-bench/tools/` in Cargo's target directory.
