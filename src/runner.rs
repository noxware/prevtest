//! Coordinates the test caching workflow.

use crate::{
    config, execution, identity,
    invocation::Invocation,
    reporting::{self, Outcome},
    storage::Cache,
};
use anyhow::{Context, Result};

#[cfg_attr(feature = "timings", tracing::instrument(name = "wrapper.run"))]
pub fn run() -> Result<i32> {
    let invocation = Invocation::parse()?;
    let declarations = config::resolve(&invocation)?;
    let inputs = declarations
        .resolve(&invocation.workspace)
        .with_context(|| format!("declared inputs for {}", invocation.test))?;
    let key = identity::cache_key(&invocation, &inputs)?;

    let cache = Cache::open(&invocation.cache_dir)
        .with_context(|| format!("opening cache in {}", invocation.cache_dir.display()))?;

    if !invocation.force
        && let Some(output) = cache.get_result(&key).context("loading cached result")?
    {
        drop(cache);

        execution::replay(&output)?;
        reporting::write(invocation.report_path.as_deref(), Outcome::Cached)?;

        return Ok(0);
    }

    let executed = execution::run(&invocation.executable, &invocation.args)?;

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

    let outcome = if invocation.force {
        Outcome::Forced
    } else {
        Outcome::CacheMiss
    };
    reporting::write(invocation.report_path.as_deref(), outcome)?;

    Ok(executed.exit_code())
}
