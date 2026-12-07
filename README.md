# prevtest

prevtest (previous test) is a test caching solution for nextest.

## Status

Work in progress.

The main proposal is described in the [high-level design document](docs/high-level-design.md).

So far, prevtest implements only the first increment (binary-based caching).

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

## Options

| Environment variable | Default | Description |
| --- | --- | --- |
| `PREVTEST_FORCE` | `false` | Run tests even when cached, still updating the cache. Same as `--force`. |
| `PREVTEST_CACHE_DIR` | `.prevtest/cache` | Test results. |
| `PREVTEST_STATE_DIR` | `.prevtest/state` | Machine-local state. |

- Relative directories resolve from the workspace root.
- **Only the cache directory is meant to be saved and restored in CI.** The state directory holds information that only applies to the machine that wrote it.

## Development

To profile individual wrapper operations, install prevtest with timing spans enabled:

```sh
cargo install --path . --locked --features timings
PREVTEST_TIMINGS_FILE="$PWD/timings.json" cargo nextest run
```

Open the trace in [Perfetto](https://ui.perfetto.dev/) to see the spans for each test. Each run appends to the file.

**Note:** The spans exclude wrapper startup and time spent in nextest.

To see whether caching makes the suite faster, run the [benchmarks](benchmarks/README.md).
