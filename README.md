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

A test can read a fixture at runtime. Editing that fixture leaves the test binary
unchanged, so prevtest could reuse a stale result. Declare the fixture in
`prevtest.toml` at the workspace root so its contents count toward the test's
cache key.

```toml
[[profile.default.overrides]]
filter = 'package(=my-crate) and test(=tests::loads_defaults)'
files = ["fixtures/defaults.json"]
```

- Paths are relative to the workspace root.
- If a path is a directory, prevtest tracks file names and contents recursively.
- For a Cargo binary target named `helper`, use `files = [{ bin = "helper" }]`. Nextest supplies its path in `NEXTEST_BIN_EXE_helper` for integration tests and benchmarks.
- If a declared input is missing or unreadable, prevtest reports it and fails before launching the test.
- Filters use a subset of nextest filtersets: `package()`, `binary_id()`, `test()`, `all()` and `none()`, with nextest's operators and name matchers. Other predicates are rejected.

Profiles fall back directly to `default`. Custom `inherits` chains are unsupported.
For example, if you define a nextest profile named `ci` and run `cargo nextest run --profile ci`,
prevtest takes the first applicable `files` list in this order:

1. A matching `[[profile.ci.overrides]]`, in declaration order.
2. A matching `[[profile.default.overrides]]`, in declaration order.
3. `[profile.ci]`'s `files`.
4. `[profile.default]`'s `files`.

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
