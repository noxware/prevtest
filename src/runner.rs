//! Coordinates the test caching workflow.

use crate::{
    config, declared_inputs, execution,
    identity::{self, CacheKey, CacheKeyParts},
    invocation::Invocation,
    reporting::{self, Outcome},
    storage::{Cache, State},
};
use anyhow::{Context, Result};

#[cfg_attr(feature = "timings", tracing::instrument(name = "wrapper.run"))]
pub fn run() -> Result<i32> {
    let invocation = Invocation::parse()?;
    let key = cache_key(&invocation)?;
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

fn cache_key(invocation: &Invocation) -> Result<CacheKey> {
    let binary_path = invocation.working_dir.join(&invocation.executable);
    let declarations =
        config::declared_inputs(&invocation.workspace, &invocation.profile, &invocation.test)?;

    let state = State::open(&invocation.state_dir)
        .with_context(|| format!("opening local state in {}", invocation.state_dir.display()))?;
    let declared_inputs_hash =
        declared_inputs::fingerprint(&declarations, &invocation.workspace, &state).with_context(
            || {
                format!(
                    "declared inputs for {} {}",
                    invocation.test.binary_id.as_str(),
                    invocation.test.test_name.as_str()
                )
            },
        )?;
    let binary_hash = identity::file_hash(&binary_path, &state)
        .with_context(|| format!("hashing test binary {}", binary_path.display()))?;

    // Only file hashing needs the state connection.
    drop(state);

    Ok(CacheKey::compute(CacheKeyParts {
        test: &invocation.test,
        binary_hash: &binary_hash,
        declared_inputs_hash: declared_inputs_hash.as_ref(),
        working_dir: &invocation.working_dir,
        workspace: &invocation.workspace,
        args: &invocation.args,
    }))
}
