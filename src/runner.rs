//! Coordinates the test caching workflow.

use crate::{
    config, declared_inputs,
    execution::{self, CapturedOutput},
    identity::{self, CacheKey, CacheKeyParts},
    invocation::Invocation,
    reporting::{self, Outcome},
    storage::{Cache, State},
};
use anyhow::{Context, Result};

#[cfg_attr(feature = "timings", tracing::instrument(name = "wrapper.run"))]
pub fn run() -> Result<i32> {
    let invocation = Invocation::parse()?;
    let binary_path = invocation.working_dir.join(&invocation.executable);
    let declarations =
        config::declared_inputs(&invocation.workspace, &invocation.profile, &invocation.test)?;
    let state = State::open(&invocation.state_dir)
        .inspect_err(|error| eprintln!("prevtest: local state unavailable: {error:#}"))
        .ok();
    let declared_inputs_hash =
        declared_inputs::fingerprint(&declarations, &invocation.workspace, state.as_ref())
            .with_context(|| {
                format!(
                    "declared inputs for {} {}",
                    invocation.test.binary_id.as_str(),
                    invocation.test.test_name.as_str()
                )
            })?;
    let binary_hash = identity::file_hash(&binary_path, state.as_ref());
    // Release the state connection before running the test, which may take a while.
    drop(state);
    let binary_hash = match binary_hash {
        Ok(hash) => hash,
        Err(error) => return on_cache_unavailable(&invocation, error),
    };
    let key = CacheKey::compute(CacheKeyParts {
        test: &invocation.test,
        binary_hash: &binary_hash,
        declared_inputs_hash: declared_inputs_hash.as_ref(),
        working_dir: &invocation.working_dir,
        workspace: &invocation.workspace,
        args: &invocation.args,
    });
    let cache = match Cache::open(&invocation.cache_dir) {
        Ok(cache) => cache,
        Err(error) => return on_cache_unavailable(&invocation, error),
    };

    if invocation.force {
        return on_force(&invocation, &cache, &key);
    }

    let cached_result = cache
        .get_result(&key)
        .with_context(|| format!("loading cached result for {}", binary_path.display()));
    match cached_result {
        Ok(Some(output)) => on_cache_hit(&invocation, &output),
        Ok(None) => on_cache_miss(&invocation, &cache, &key),
        Err(error) => {
            drop(cache);
            on_cache_unavailable(&invocation, error)
        }
    }
}

fn on_force(invocation: &Invocation, cache: &Cache, key: &CacheKey) -> Result<i32> {
    let result = execute_and_update_cache(invocation, cache, key)?;
    match result.cache_update {
        Ok(()) => {
            reporting::write(invocation.report_path.as_deref(), Outcome::Forced);
            Ok(result.exit_code)
        }
        Err(error) => on_cache_update_failed(invocation, error, result.exit_code),
    }
}

fn on_cache_hit(invocation: &Invocation, output: &CapturedOutput) -> Result<i32> {
    execution::replay(output)?;
    reporting::write(invocation.report_path.as_deref(), Outcome::Cached);
    Ok(0)
}

fn on_cache_miss(invocation: &Invocation, cache: &Cache, key: &CacheKey) -> Result<i32> {
    let result = execute_and_update_cache(invocation, cache, key)?;
    match result.cache_update {
        Ok(()) => {
            reporting::write(invocation.report_path.as_deref(), Outcome::CacheMiss);
            Ok(result.exit_code)
        }
        Err(error) => on_cache_update_failed(invocation, error, result.exit_code),
    }
}

fn on_cache_unavailable(invocation: &Invocation, error: anyhow::Error) -> Result<i32> {
    eprintln!("prevtest: cache unavailable, executing test: {error:#}");
    let executed = execution::run(&invocation.executable, &invocation.args)?;
    reporting::write(invocation.report_path.as_deref(), Outcome::CacheUnavailable);
    Ok(executed.exit_code())
}

fn on_cache_update_failed(
    invocation: &Invocation,
    error: anyhow::Error,
    exit_code: i32,
) -> Result<i32> {
    eprintln!("prevtest: could not update cache: {error:#}");
    reporting::write(
        invocation.report_path.as_deref(),
        Outcome::CacheUpdateFailed,
    );
    Ok(exit_code)
}

struct RunResult {
    exit_code: i32,
    cache_update: Result<()>,
}

fn execute_and_update_cache(
    invocation: &Invocation,
    cache: &Cache,
    key: &CacheKey,
) -> Result<RunResult> {
    let executed = execution::run(&invocation.executable, &invocation.args)?;
    let cache_update = if executed.status.success() {
        cache.put_result(key, &invocation.test, &executed.output)
    } else {
        cache.delete_result(key)
    };
    Ok(RunResult {
        exit_code: executed.exit_code(),
        cache_update,
    })
}
