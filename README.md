# prevtest

prevtest (previous test) is a test caching solution for nextest.

## Status

Work in progress.

The main proposal is described in the [high-level design document](docs/high-level-design.md).

prevtest caches test results by test binary and declared inputs.

## Installation

From this crate's directory:

```sh
cargo install --path . --locked
```

## Usage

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

**Optional:** To see which test results came from the cache and how many hits you got, use [this patched version of nextest](https://github.com/noxware/nextest/tree/wrapper-report) for now.

```sh
cargo install --git https://github.com/noxware/nextest --branch wrapper-report --locked cargo-nextest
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

## Options

| Environment variable | CLI argument | Default | Description |
| --- | --- | --- | --- |
| `PREVTEST_FORCE` | `--force` | `false` | Run tests even when cached, still updating the cache. |
| `PREVTEST_CACHE_DIR` | `--cache-dir` | `.prevtest/cache` | Test results. Can be saved and restored in CI. |
| `PREVTEST_STATE_DIR` | `--state-dir` | `.prevtest/state` | Machine-local state. Do not restore in CI. |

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
