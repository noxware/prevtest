# Wrapper benchmarks

Run from the workspace root:

```sh
cargo run --locked -p prevtest-bench
```

The runner builds prevtest from this checkout in release mode, including uncommitted changes.
To benchmark a Git revision instead, set `repo` and `rev` under `[prevtest]` in [suite.toml](suite.toml).
The runner measures three rounds after warmup. Pass `-- --rounds 1` for one round.

Results: `benchmarks/reports/<run>/report.md`. Each project's raw timings and logs sit alongside it.
