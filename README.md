# prevtest

prevtest (previous test) is a test caching solution for nextest on Linux and macOS.

## How it works

It caches individual test results based on the test binary and its declared dependencies, including files, directories, executables and environment variables.

An optional filesystem sandbox helps catch missing dependency declarations.

See the [high-level design document](docs/high-level-design.md) for the design, limitations and possible future improvements.

## Installation

From this crate's directory:

```sh
cargo install --path . --locked
```

## Basic usage

Add this to your project's `.config/nextest.toml`:

```toml
experimental = ["wrapper-scripts"]

[scripts.wrapper.prevtest]
command = "prevtest"
target-runner = "overrides-wrapper"

[[profile.default.scripts]]
filter = "all()"
run-wrapper = "prevtest"
```

Then run:

```sh
cargo nextest run
```

> [!TIP]
> Caching fast tests, like those without heavy I/O or expensive computations, might not be worth it. You may end up adding significant overhead on cache misses with little to no improvement on hits.
>
> Consider caching a specific subset of slower tests instead. For example, replace `"all()"` with `"binary_id(=my-crate::integration)"` to cache only the `integration` test binary in `my-crate`.
>
> You can add as many `[[profile.default.scripts]]` blocks as you need. Nextest will run the remaining tests directly.

> [!WARNING]
> On macOS, incremental builds can embed random object file names in debug info, which changes the binary hash and causes cache misses.
>
> This can happen even if you only edit a comment or add an unused function. Rebuilding an older commit can also produce a different hash, preventing reuse of its cached results.
>
> **For CI:** Set `CARGO_INCREMENTAL=0` before building your tests. This is generally good practice in CI anyway. GitHub Actions like `dtolnay/rust-toolchain` and `Swatinem/rust-cache` already do this by default.
>
> **For local development:** Disabling incremental builds can slow down recompilation. Alternatively, you can set `CARGO_PROFILE_TEST_STRIP=debuginfo`, but you'll lose file names and line numbers in backtraces. Neither option may be worth the trade-off for local development.

## Using prevtest in CI

To reuse test results across CI runs, save and restore `.prevtest/cache`.
Leave out `.prevtest/state` because it contains machine-local data.

For example, with GitHub Actions, add these steps after installing nextest and prevtest.

```yaml
- uses: actions/cache@v6.1.0
  with:
    path: .prevtest/cache
    key: prevtest-${{ runner.os }}-${{ runner.arch }}-${{ github.run_id }}-${{ github.run_attempt }}
    restore-keys: prevtest-${{ runner.os }}-${{ runner.arch }}-

- run: cargo nextest run
```

GitHub Actions restores the latest matching cache, if any, and saves an updated copy when the job succeeds.
prevtest decides which individual test results it can reuse.

## Showing cache status

By default, cache hits and misses look the same in nextest's output.

You have two ways to tell them apart.

### In nextest's output

To see the cache status next to each test, install [this patched version of nextest](https://github.com/noxware/nextest/tree/wrapper-report).

```sh
cargo install --git https://github.com/noxware/nextest --branch wrapper-report --locked cargo-nextest
```

### In a standalone report

With stock nextest, prevtest can write a JSONL (JSON Lines) file with one line per test attempt.
You can then process and display the results however you like.

For example, this script uses `jq` to show the cache status of each test after nextest finishes.

```bash
report=$(mktemp) || exit 1
trap 'rm -f "$report"' EXIT

status=0
PREVTEST_REPORT_FILE="$report" cargo nextest run || status=$?

jq -sr '
  (.[] | "[\(.cache_status)] \(.binary_id) \(.test_name)"),
  "",
  (group_by(.category) | map("\(length) \(.[0].category)") | join(", "))
' "$report"

exit "$status"
```

## Declaring test dependencies

You need to declare your tests' external runtime dependencies so prevtest invalidates the cached results when those dependencies change.

To do so, you can declare them in `prevtest.toml` at the root of the workspace, using a subset of nextest filters and profile rules. For example:

```toml
# The `default` profile is special. It's a fallback for other profiles.
# All tests will depend on `APP_MODE` unless `env` as a whole is overridden.
[profile.default]
env = ["APP_MODE"]

# The specific test `loads_defaults` will depend on `defaults.json` and the `my-app` Cargo binary target.
[[profile.default.overrides]]
filter = 'binary_id(=my-crate::cli) and test(=tests::loads_defaults)'
files = ["fixtures/defaults.json", { bin = "my-app" }]

# Other tests will depend on `my-app` and the whole `fixtures/` directory.
[[profile.default.overrides]]
filter = 'binary_id(=my-crate::cli)'
files = ["fixtures/", { bin = "my-app" }]

# In this custom `ci` profile, we add `CI_REGION` as an env var dependency.
# This profile is used when you run `cargo nextest run --profile ci`.
[[profile.ci.overrides]]
filter = 'binary_id(=my-crate::cli)'
env = ["APP_MODE", "CI_REGION"]
```

Limitations:
- Custom `inherits` is not supported. Profiles fall back to `default` directly.
- Filters support nextest's operators and name matchers, but only the predicates `package()`, `binary_id()`, `test()`, `all()` and `none()`. Other predicates are rejected.

### Checking for missing declarations

If you forget to declare a dependency, prevtest may reuse a cached result even after that dependency changes.

To help you catch tests that rely on undeclared workspace files, prevtest can run each test in a sandbox.
The sandbox blocks access to those files, causing tests that depend on them to fail.

The following example shows how to turn sandboxing on in `prevtest.toml` for all but one specific test.

```toml
[profile.default]
sandbox = true

[[profile.default.overrides]]
filter = 'test(=tests::needs_checkout)'
sandbox = false
```

> [!IMPORTANT]
> Sandboxing adds overhead on cache misses, doesn't work out of the box for every test or project, and requires `bwrap` on Linux or `sandbox-exec` on macOS.

> [!WARNING]
> The sandbox has blind spots. See the [filesystem policy and limitations](docs/high-level-design.md#filesystem-isolation) for details.

The workspace is read-only, so if your tests write files, they should write to `TMPDIR`. On Unix, [`std::env::temp_dir()`](https://doc.rust-lang.org/std/env/fn.temp_dir.html#platform-specific-behavior) and [`tempfile`](https://docs.rs/tempfile/latest/tempfile/env/fn.temp_dir.html) both pick it up by default.

Sandboxed runs are cached separately, so they never reuse results from unsandboxed runs.

## Options

| Environment variable | CLI argument | Default | Description |
| --- | --- | --- | --- |
| `PREVTEST_FORCE` | `--force` | `false` | Run tests even when cached, still updating the cache. |
| `PREVTEST_CACHE_DIR` | `--cache-dir` | `.prevtest/cache` | Test results. Can be saved and restored in CI. |
| `PREVTEST_STATE_DIR` | `--state-dir` | `.prevtest/state` | Machine-local state. Do not restore in CI. |
| `PREVTEST_REPORT_FILE` | `--report-file` | Unset | Append cache decisions to a JSONL file. |
| `PREVTEST_TIMINGS_FILE` | `--timings-file` | Unset | Append wrapper timings to a [trace file](#development). Requires the `timings` feature. |
| | `-h`, `--help` | | Print help. |
| | `-V`, `--version` | | Print version. |

CLI args take precedence over env vars. Relative paths start at the workspace root.

> [!WARNING]
>
> If the cache key is unchanged, and you force the run, but the tool fails to update the cache, prevtest may reuse a stale cache entry on subsequent runs. Address the problem and run with `--force` again.

## Development

To profile individual wrapper operations, install prevtest with timing spans enabled:

```sh
cargo install --path . --locked --features timings
PREVTEST_TIMINGS_FILE="$PWD/timings.json" cargo nextest run
```

Open the trace in [Perfetto](https://ui.perfetto.dev/) to see the spans for each test. Each run appends to the file.

**Note:** The spans exclude wrapper startup and time spent in nextest.

To see whether caching makes the suite faster, run the [benchmarks](benchmarks/README.md).
