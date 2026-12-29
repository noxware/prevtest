//! Coordinates test execution and caching.

use crate::{
    config, execution, identity,
    invocation::Invocation,
    reporting::{self, CacheStatus},
    storage::Cache,
};
use anyhow::{Context, Result};

pub fn run(invocation: Invocation) -> Result<i32> {
    let settings = config::resolve(&invocation)?;
    let inputs = settings
        .inputs
        .resolve(&invocation.workspace)
        .with_context(|| format!("declared inputs for {}", invocation.test))?;
    let key = identity::cache_key(&invocation, &inputs, settings.sandbox)?;

    let cache = Cache::open(&invocation.cache_dir)
        .with_context(|| format!("opening cache in {}", invocation.cache_dir.display()))?;

    if !invocation.force
        && let Some(output) = cache.get_result(&key).context("loading cached result")?
    {
        drop(cache);

        execution::replay(&output)?;
        reporting::write(&invocation, CacheStatus::Hit)?;

        return Ok(0);
    }

    let executed = execution::run(&invocation, &inputs, settings.sandbox)?;

    if executed.status.success() {
        cache
            .put_result(&key, &invocation.test, &executed.output)
            .context("saving passed test result")?;
    } else {
        cache
            .delete_result(&key)
            .context("invalidating cached result after test failure")?;
    }

    drop(cache);

    let cache_status = if invocation.force {
        CacheStatus::Bypass
    } else {
        CacheStatus::Miss
    };
    reporting::write(&invocation, cache_status)?;

    Ok(executed.exit_code())
}
