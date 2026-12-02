# Wrapper benchmarks

From the workspace root:

```sh
cargo run --locked -p prevtest-bench
```

The runner builds the tools in release mode and runs each project's suite using
Cargo's test profile. Each variant gets a warmup, followed by three timed samples per
case. The reference runs include a pass-through wrapper (`nop`). On a nextest
build with wrapper reporting, `nop-reporter` also writes one JSON report per test.

Both edit scenarios start with results from the original build. `test-edited`
changes one test binary. In rust-analyzer, `shared-library-edited` edits shared
code in `parser` and checks that the `syntax` test binary changes too. Keeping
that edit fixed lets us compare how many tests each version of prevtest reuses
and how long the suite takes.
Each rebuild and its warmup happen before timing.

[suite.toml](suite.toml) selects the repositories and revisions. A revision
can be a full commit SHA or a branch. Each project entry specifies its
nextest arguments and a test edit. A project can also specify a shared library
edit and a dependent test binary. Patch paths are relative to the config file. Pass runner
options after `--`, for example `cargo run -p prevtest-bench -- --config other.toml --rounds 5`.

Each run writes one `report.md` covering all projects under `benchmarks/reports/<run>/`.
Each project's subdirectory holds its raw timings and logs. Use `--output DIR` to choose another destination.
The runner keeps installed tools under `prevtest-bench/tools/` in Cargo's target directory.
