//! Selects the test's declared inputs from workspace-root prevtest.toml.

use crate::{
    declared_inputs::DeclaredInput,
    invocation::{ProfileName, TestId},
};
use anyhow::{Context, Result, anyhow, bail};
use nextest_filtering::{ParsedExpr, ParsedLeaf};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::Path,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    #[serde(default)]
    profile: BTreeMap<String, Profile>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Profile {
    files: Option<BTreeSet<DeclaredInput>>,
    #[serde(default)]
    overrides: Vec<Override>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Override {
    filter: String,
    files: Option<BTreeSet<DeclaredInput>>,
}

/// Loads and resolves declarations before looking up a cached result.
pub fn declared_inputs(
    workspace: &Path,
    profile: &ProfileName,
    test: &TestId,
) -> Result<BTreeSet<DeclaredInput>> {
    let path = workspace.join("prevtest.toml");
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(BTreeSet::new()),
        Err(error) => return Err(error).with_context(|| format!("reading {}", path.display())),
    };
    resolve(&text, profile, test).with_context(|| format!("loading {}", path.display()))
}

#[cfg_attr(
    feature = "timings",
    tracing::instrument(name = "inputs.resolve", skip_all)
)]
fn resolve(text: &str, profile: &ProfileName, test: &TestId) -> Result<BTreeSet<DeclaredInput>> {
    let config: Config = toml::from_str(text)?;
    let mut overrides = BTreeMap::new();
    for (name, settings) in &config.profile {
        for rule in &settings.overrides {
            let expr = ParsedExpr::parse(&rule.filter)
                .map_err(|errors| anyhow!("invalid filter '{}': {}", rule.filter, errors[0]))?;
            if matches_test(&expr, test)?
                && let Some(files) = &rule.files
            {
                overrides.entry(name.as_str()).or_insert(files);
            }
        }
    }
    let profiles = [profile.as_str(), "default"];
    let files = profiles
        .iter()
        .find_map(|name| overrides.get(name).copied())
        .or_else(|| {
            profiles
                .iter()
                .find_map(|name| config.profile.get(*name)?.files.as_ref())
        });
    Ok(files.cloned().unwrap_or_default())
}

fn matches_test(expr: &ParsedExpr, test: &TestId) -> Result<bool> {
    let matches = |expr| matches_test(expr, test);
    // Evaluate both branches so an unsupported predicate always reports an error.
    Ok(match expr {
        ParsedExpr::Parens(inner) => matches(inner)?,
        ParsedExpr::Not(_, inner) => !matches(inner)?,
        ParsedExpr::Intersection(_, a, b) => matches(a)? & matches(b)?,
        ParsedExpr::Union(_, a, b) => matches(a)? | matches(b)?,
        ParsedExpr::Difference(_, a, b) => matches(a)? & !matches(b)?,
        ParsedExpr::Set(leaf) => match leaf {
            ParsedLeaf::All => true,
            ParsedLeaf::None => false,
            ParsedLeaf::Test(matcher, _) => matcher.is_match(test.test_name.as_str()),
            ParsedLeaf::BinaryId(matcher, _) => matcher.is_match(test.binary_id.as_str()),
            ParsedLeaf::Package(matcher, _) => {
                let binary_id = test.binary_id.as_str();
                let package = binary_id.split_once("::").map_or(binary_id, |(pkg, _)| pkg);
                matcher.is_match(package)
            }
            _ => bail!("unsupported prevtest filter predicate: {leaf}"),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::invocation::{BinaryId, TestName};

    fn test_id(name: &str) -> TestId {
        TestId {
            binary_id: BinaryId::new("my-crate::integration".into()),
            test_name: TestName::new(name.into()),
        }
    }

    #[test]
    fn first_matching_override_wins_even_when_it_clears_inherited_files() {
        let text = r#"
            [profile.default]
            files = ["fallback"]
            [[profile.default.overrides]]
            filter = 'all()'
            files = ["inherited"]
            [[profile.ci.overrides]]
            filter = 'package(=my-crate) and (test(#parser::*) - test(=parser::slow))'
            files = []
            [[profile.ci.overrides]]
            filter = 'binary_id(=my-crate::integration) and not test(=parser::slow)'
            files = ["later"]
        "#;
        let files = |test| resolve(text, &ProfileName::new("ci".into()), &test_id(test)).unwrap();
        assert!(files("parser::fast").is_empty());
        assert!(files("parser::slow").contains(&DeclaredInput::Path("inherited".into())));
        assert!(files("other").contains(&DeclaredInput::Path("later".into())));
    }

    #[test]
    fn unsupported_predicate_is_rejected_even_in_an_unselected_profile() {
        let text = "[[profile.ci.overrides]]\nfilter = 'all() or deps(my-crate)'\nfiles = []";
        let err = resolve(
            text,
            &ProfileName::new("default".into()),
            &test_id("example"),
        )
        .unwrap_err();
        assert!(err.to_string().contains("deps(my-crate)"));
    }
}
