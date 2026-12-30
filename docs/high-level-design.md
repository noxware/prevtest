# Nextest caching: High level design

## Objective

Integrate an optional test caching solution with nextest.

## Naming

`prevtest` plays on the "next" in nextest and refers to reusing previous test results.

I may use this name elsewhere in the document.

## Requirements

- Support Linux and macOS.
- Store results per test.
- Support saving and restoring the cache between CI runs.
- Determine cache inputs before executing the test.
- Allow users to bypass caching and force execution.

## Increments

Each increment provides usable value with explicit limitations and can be tried
without waiting for later increments. Caching uses nextest's existing run-wrapper
interface. Displaying cache labels and category counts requires
[wrapper reporting](https://github.com/nextest-rs/nextest/pull/3650). This and other
proposed integrations may require a patched build of nextest until released.
Implementation order is flexible.

### Binary-based caching

A nextest run wrapper stores and reuses results by test and binary identity.
Initially, only successful test results would be cached.

We use a hash of the entire test executable as its identity. This covers
both the compiled code and data embedded in the binary, such as fixtures
loaded with `include_str!`.

> [!WARNING]
> Changing one test invalidates every test in the same binary.
> [Finer-grained invalidation](#finer-grained-code-change-invalidation) could
> preserve results for unaffected tests.

> [!WARNING]
> With Cargo's defaults, incremental builds on macOS embed random object file
> names in the binary's debug information. Linux builds normally omit them.
>
> Editing a comment or adding an unused function can change the hash on macOS.
> If you check out an older commit and rebuild it, a different hash can
> prevent prevtest from reusing results still cached for that commit.
>
> In CI, setting `CARGO_INCREMENTAL=0` avoids this issue. GitHub Actions like
> [dtolnay/rust-toolchain](https://github.com/dtolnay/rust-toolchain/blob/e3de266d830a87de7ef0d2a8fd0427848d6e58f1/action.yml#L129-L134)
> and [Swatinem/rust-cache](https://github.com/Swatinem/rust-cache/blob/d1527c8f67ef9af357290475d4af4b0fab8f12e0/src/restore.ts#L30)
> already do this by default. For local development, giving up incremental
> builds or debug information is less practical.
>
> Finer-grained invalidation would make this issue irrelevant if we hashed only the
> code and data each test depends on.

We can start with SQLite as a safe, balanced storage choice and move to another
mechanism if needed.

The cache storage path should be configurable so CI jobs running different
subsets of tests can maintain separate caches.

### Filesystem isolation

With `sandbox = true`, prevtest restricts workspace access for the test and
its children. The workspace is read-only. Each attempt gets a fresh writable
`TMPDIR`.

The test runs in its package directory, so it can read declared files using
relative paths or absolute paths built with `env!("CARGO_MANIFEST_DIR")`.

Declaring a file lets the test traverse its parent directories. To list a
directory, declare the whole directory. This keeps tests that loop over
fixtures from silently skipping undeclared files.

Tests can read their own executable. Prevtest blocks undeclared Cargo binaries
at the paths nextest reports through `NEXTEST_BIN_EXE_<name>`, even outside
the workspace.

On Linux, `bwrap` mounts an empty filesystem over the workspace and binds the
allowed paths back at their original locations. A directory takes one mount,
so declaring a whole directory can be cheaper than listing many files.

On macOS, `sandbox-exec` applies Seatbelt rules to the original paths.

> [!WARNING]
> The sandbox still allows some reads of undeclared inputs. These blind spots
> can lead to false cache hits.
>
> - On macOS, `getcwd()` needs permission to list the working directory's
>   ancestors. Tests can use `read_dir()` on those directories and see the
>   full listing even when prevtest isn't tracking it.
> - Tests can read most files outside the workspace.
> - Tests can read unrelated files in directories exposed for loading shared
>   libraries (`LD_LIBRARY_PATH` on Linux and `NEXTEST_DYLD_FALLBACK_LIBRARY_PATH`
>   on macOS).

The sandbox also has a few practical limitations.

- Tests can't write to `CARGO_TARGET_TMPDIR` if it's inside the workspace.
- The sandbox can't tell you if you've declared more files than you need.
- If a test passes even when a file is missing, the sandbox won't catch the
  missing declaration.
- Nextest reports the test's own output and exit status. A failure alone
  doesn't tell you whether the sandbox caused it.

### Declared inputs

Users can declare fixtures and other inputs needed by their tests. These inputs
are made available during restricted execution and included in cache validation.
Changes invalidate the results of the tests that depend on them.

Declarations live in a single `prevtest.toml` at the workspace
root, following nextest's [filtersets](https://nexte.st/docs/filtersets/reference/)
and [profile overrides](https://nexte.st/docs/configuration/per-test-overrides/).
Rules can select individual tests, modules, or entire binaries. For example:

```toml
[profile.default]
sandbox = false

[[profile.default.overrides]]
filter = 'binary_id(=my-crate) and test(=tests::loads_defaults)'
files = ["fixtures/defaults.json"]
env = ["APP_MODE"]
sandbox = true

[[profile.ci.overrides]]
filter = 'all()'
sandbox = true
```

The wrapper uses `NEXTEST_PROFILE` to select the profile, falling back directly
to `default`. It resolves `sandbox`, `files` and `env` independently. The first
matching override that defines a setting wins. If none does, the profile
setting applies. Overrides replace the entire list for `files` or `env`.

In this example CI enables the sandbox for all tests while
retaining the files and environment variables declared in `default`.

> [!NOTE]
> Pending decision:
>
> Filters reduce repetition, but keeping declarations in sync with test renames
> and moves could still become cumbersome. We may prefer
> [using macros](#input-declarations-through-macros) for input declarations,
> keeping profiles and general settings in TOML.

## Optional increments to consider

### Client-server wrapper

Nextest would still start a wrapper process per test. Each wrapper would act as
a client, using IPC to share cache state and coordinate writes through a prevtest
server.

This fits the existing wrapper interface, but needs server startup and shutdown
management. A nextest teardown hook could signal the end of a run, requiring
an additional upstream change.

### Persistent wrapper managed by nextest

Nextest could instead start prevtest once per run and send test execution
requests over stdio. Nextest would manage the process's lifecycle, avoiding a
wrapper process per test.

This requires a new execution interface in nextest beyond the
[wrapper reporting PR](https://github.com/nextest-rs/nextest/pull/3650), which adds
file-based reports to the existing per-test wrappers.

### Network isolation

Blocking external network access helps identify tests that depend on remote
services. This restriction can be enabled independently of filesystem isolation.

### Input declarations through macros

A Rust attribute macro could emit a record with the test's full name and declared
inputs. The linker would collect these records in a dedicated executable section.
The wrapper would then read it to find the test's declarations before execution.
This preserves the standard test harness, avoiding a custom main with `harness = false`.

Users would need a macro dependency, and declaration changes would require
recompilation. We would need to support ELF and Mach-O metadata sections and ensure
records survive linker optimizations and symbol stripping.

### Finer-grained code-change invalidation

Finer invalidation could distinguish changes confined to one test from changes
to shared code.

### Declaration assistance

An optional tracing tool could generate candidate input declarations for users
to review.

Without runtime support like Go's standard library hooks, we need another
way to observe which inputs a test uses. See [Dependency tracking](dependency-tracking.md)
for the options and their limitations on Linux and macOS.

## Cache invalidation

Cache validation uses the content hashes of the binary and declared files.
The key also includes each declared environment variable's name and runtime
value. An unset variable is distinct from an empty one.
Sandboxed and direct runs have separate cache keys, so a direct cache hit
cannot skip validation when the sandbox is first enabled.

The wrapper runs once per test, so prevtest avoids rehashing the same binary each
time. It reuses a file's hash while its metadata stays the same, including inode,
size, and nanosecond mtime and ctime. That metadata only describes the local
filesystem, so these hashes live in a separate database that CI doesn't restore.

For the same reason, cache keys use the content hash rather than the metadata:
the same contents hash the same on any machine, but the metadata changes with
every build, checkout, or copy.

A second write within the same timestamp tick could leave the metadata unchanged,
so a hash is only saved if the file changed before prevtest started reading it.
Like Git and Mercurial, prevtest asks the filesystem for the time: before reading,
it writes to a file in its state directory and compares timestamps. Files on
another filesystem are hashed every time.

Reusing hashes would matter less with a persistent server that hashes each binary
once per run and shares the result across tests.

Inputs are assumed to remain stable during test execution.

Changes to declared input paths or effective execution settings invalidate the
result.

The key includes the arguments passed to the test, in order.

## Challenges

Nextest invokes the run wrapper separately for each test. This makes optimizations
such as grouping cached results by binary harder to coordinate, and may require
each invocation to reload declarations and cache metadata.

## Benchmarks

We would compare total suite time with and without prevtest, measuring cache hits,
misses, and isolation overhead separately. Short tests are worth checking because
validation and setup could cost more than running the test.

A small fixture would provide controlled cases. Candidates for larger trials are
rust-analyzer for its many tests, and ripgrep for tests that create files and
launch subprocesses, exercising filesystem isolation and input declarations.
Measurements would exclude compilation and cover reuse after restoring the cache
in CI.
