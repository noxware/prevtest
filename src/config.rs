//! Selects the test's declared inputs from workspace-root prevtest.toml.

use crate::{
    declared_inputs::{DeclaredFile, DeclaredInputs},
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
    files: Option<BTreeSet<DeclaredFile>>,
    env: Option<BTreeSet<String>>,
    #[serde(default)]
    overrides: Vec<Override>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Override {
    filter: String,
    files: Option<BTreeSet<DeclaredFile>>,
    env: Option<BTreeSet<String>>,
}

/// Loads and resolves declarations before looking up a cached result.
pub fn declared_inputs(
    workspace: &Path,
    profile: &ProfileName,
    test: &TestId,
) -> Result<DeclaredInputs> {
    let path = workspace.join("prevtest.toml");
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(DeclaredInputs::default());
        }
        Err(error) => return Err(error).with_context(|| format!("reading {}", path.display())),
    };
    resolve(&text, profile, test).with_context(|| format!("loading {}", path.display()))
}

#[cfg_attr(
    feature = "timings",
    tracing::instrument(name = "inputs.resolve", skip_all)
)]
fn resolve(text: &str, profile: &ProfileName, test: &TestId) -> Result<DeclaredInputs> {
    let config: Config = toml::from_str(text)?;
    let mut matching = BTreeMap::<_, Vec<_>>::new();

    for (name, settings) in &config.profile {
        for rule in &settings.overrides {
            let expr = ParsedExpr::parse(&rule.filter)
                .map_err(|errors| anyhow!("invalid filter '{}': {}", rule.filter, errors[0]))?;
            if matches_test(&expr, test)? {
                matching.entry(name.as_str()).or_default().push(rule);
            }
        }
    }

    let order = [profile.as_str(), "default"];
    let mut overrides = order.iter().filter_map(|name| matching.get(name)).flatten();
    let mut profiles = order.iter().filter_map(|name| config.profile.get(*name));

    let files = overrides
        .clone()
        .find_map(|rule| rule.files.as_ref())
        .or_else(|| profiles.clone().find_map(|profile| profile.files.as_ref()));
    let env = overrides
        .find_map(|rule| rule.env.as_ref())
        .or_else(|| profiles.find_map(|profile| profile.env.as_ref()));

    Ok(DeclaredInputs {
        files: files.cloned().unwrap_or_default(),
        env: env.cloned().unwrap_or_default(),
    })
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
        let files = |test| {
            resolve(text, &ProfileName::new("ci".into()), &test_id(test))
                .unwrap()
                .files
        };
        assert!(files("parser::fast").is_empty());
        assert!(files("parser::slow").contains(&DeclaredFile::Path("inherited".into())));
        assert!(files("other").contains(&DeclaredFile::Path("later".into())));
    }

    #[test]
    fn files_and_env_follow_override_precedence_independently() {
        let text = r#"
            [profile.default]
            env = ["LANG"]

            [[profile.default.overrides]]
            filter = 'all()'
            files = ["defaults.json"]

            [[profile.ci.overrides]]
            filter = 'test(=test_a)'
            env = []

            [[profile.ci.overrides]]
            filter = 'all()'
            env = ["APP_MODE"]
        "#;

        let ci = ProfileName::new("ci".into());
        let default = ProfileName::new("default".into());

        let ci_test_a = resolve(text, &ci, &test_id("test_a")).unwrap();
        assert!(ci_test_a.env.is_empty());
        assert!(
            ci_test_a
                .files
                .contains(&DeclaredFile::Path("defaults.json".into()))
        );

        let ci_test_b = resolve(text, &ci, &test_id("test_b")).unwrap();
        assert_eq!(ci_test_b.env, BTreeSet::from(["APP_MODE".into()]));

        let default_test_b = resolve(text, &default, &test_id("test_b")).unwrap();
        assert_eq!(default_test_b.env, BTreeSet::from(["LANG".into()]));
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
