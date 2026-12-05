// Copyright (c) 2026 Generative Bionics S.R.L.
// SPDX-License-Identifier: BSD-3-Clause

use miette::{Context, IntoDiagnostic};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    path::Path,
};

pub type Selection = BTreeSet<String>;

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Environment {
    pub packages: Selection,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct State {
    pub version: u32,
    #[serde(default)]
    pub environments: BTreeMap<String, Environment>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            version: 1,
            environments: BTreeMap::new(),
        }
    }
}

impl State {
    pub fn load(path: &Path) -> miette::Result<Self> {
        let contents = match fs::read_to_string(path) {
            Ok(contents) => contents,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => {
                return Err(e)
                    .into_diagnostic()
                    .wrap_err_with(|| format!("reading {}", path.display()));
            }
        };
        let state: Self = toml::from_str(&contents)
            .into_diagnostic()
            .wrap_err_with(|| format!("parsing {}", path.display()))?;
        if state.version != 1 {
            miette::bail!(
                "unsupported subset state version {} in {}",
                state.version,
                path.display()
            );
        }
        Ok(state)
    }

    pub fn selection(&self, environment: &str, fallback: &Selection) -> Selection {
        self.environments
            .get(environment)
            .map(|e| e.packages.clone())
            .unwrap_or_else(|| fallback.clone())
    }

    /// Persist atomically, including on Windows; callers hold the workspace lock.
    pub fn save(&self, path: &Path) -> miette::Result<()> {
        let mut file = tempfile::NamedTempFile::new_in(path.parent().expect("state has parent"))
            .into_diagnostic()?;
        file.write_all(toml::to_string_pretty(self).into_diagnostic()?.as_bytes())
            .into_diagnostic()?;
        file.as_file().sync_all().into_diagnostic()?;
        file.persist(path).into_diagnostic()?;
        Ok(())
    }
}

/// Workspace defaults from the manifest's `[tool.pixi-subset]` table, which maps
/// each environment name to its default package list.
pub fn workspace_defaults(manifest: &Path) -> miette::Result<State> {
    let legacy = manifest.with_file_name("pixi-subset.toml");
    if legacy.exists() {
        miette::bail!(
            "{} is no longer read; move its package lists to a [tool.pixi-subset] table in {}",
            legacy.display(),
            manifest.display()
        );
    }
    let text = fs::read_to_string(manifest)
        .into_diagnostic()
        .wrap_err_with(|| format!("reading {}", manifest.display()))?;
    parse_defaults(&text)
        .wrap_err_with(|| format!("reading [tool.pixi-subset] in {}", manifest.display()))
}

fn parse_defaults(text: &str) -> miette::Result<State> {
    let document: toml::Table = match toml::from_str(text) {
        Ok(document) => document,
        // Pixi accepts TOML 1.1 manifests, which this parser may reject. Only
        // fail when the manifest could contain subset defaults.
        Err(_) if !text.contains("pixi-subset") => return Ok(State::default()),
        Err(error) => return Err(error).into_diagnostic(),
    };
    let mut state = State::default();
    let Some(table) = document
        .get("tool")
        .and_then(|tool| tool.get("pixi-subset"))
    else {
        return Ok(state);
    };
    let table = table
        .as_table()
        .ok_or_else(|| miette::miette!("[tool.pixi-subset] must be a table"))?;
    for (environment, packages) in table {
        let packages = packages
            .as_array()
            .ok_or_else(|| miette::miette!("{environment} must be a list of package names"))?
            .iter()
            .map(|package| {
                package
                    .as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| miette::miette!("{environment} must be a list of package names"))
            })
            .collect::<miette::Result<Selection>>()?;
        state
            .environments
            .insert(environment.clone(), Environment { packages });
    }
    Ok(state)
}

pub fn validate(selection: &Selection, declared: &Selection) -> miette::Result<()> {
    let missing: Vec<_> = selection.difference(declared).cloned().collect();
    if !missing.is_empty() {
        miette::bail!(
            "packages not declared in this environment: {}. Use `exclude <PACKAGES>` or `reset` to repair a stale selection",
            missing.join(", ")
        );
    }
    Ok(())
}

pub fn canonical(selection: &Selection, declared: &Selection) -> Selection {
    selection
        .iter()
        .map(|name| {
            if declared.contains(name) {
                return name.clone();
            }
            let lower = name.to_ascii_lowercase();
            if declared.contains(&lower) {
                return lower;
            }
            let python = crate::normalize_python_name(name);
            if declared.contains(&python) {
                python
            } else {
                name.clone()
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn names(names: &[&str]) -> Selection {
        names.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn empty_override_is_distinct_from_reset_and_other_environments_survive() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("subset.toml");
        let mut state = State::default();
        state
            .environments
            .insert("dev".into(), Environment::default());
        state.environments.insert(
            "other".into(),
            Environment {
                packages: names(&["gui"]),
            },
        );
        state.save(&path).unwrap();
        let mut loaded = State::load(&path).unwrap();
        assert!(loaded.selection("dev", &names(&["planner"])).is_empty());
        loaded.environments.remove("dev");
        assert_eq!(
            loaded.selection("dev", &names(&["planner"])),
            names(&["planner"])
        );
        assert_eq!(
            loaded.selection("other", &Selection::new()),
            names(&["gui"])
        );
    }

    #[test]
    fn invalid_state_is_never_silently_reset() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("subset.toml");
        for text in ["version = 2", "not toml", "version = 1\ntypo = true"] {
            fs::write(&path, text).unwrap();
            assert!(State::load(&path).is_err());
        }
    }
    #[test]
    fn defaults_come_from_the_manifest_tool_table() {
        let state = parse_defaults(
            "[workspace]\nname = \"x\"\n[tool.pixi-subset]\ndefault = [\"planner\"]\ndev = []\n",
        )
        .unwrap();
        assert_eq!(
            state.selection("default", &Selection::new()),
            names(&["planner"])
        );
        assert!(state.selection("dev", &names(&["gui"])).is_empty());
        assert_eq!(state.selection("other", &names(&["gui"])), names(&["gui"]));
        assert!(
            parse_defaults("[workspace]\n")
                .unwrap()
                .environments
                .is_empty()
        );
        assert!(parse_defaults("not toml").unwrap().environments.is_empty());
        assert!(parse_defaults("[tool.pixi-subset]\ndefault = \"planner\"\n").is_err());
        assert!(parse_defaults("[tool.pixi-subset]\ndefault = [1]\n").is_err());
    }

    #[test]
    fn legacy_defaults_file_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let manifest = dir.path().join("pixi.toml");
        fs::write(&manifest, "[workspace]\n").unwrap();
        assert!(
            workspace_defaults(&manifest)
                .unwrap()
                .environments
                .is_empty()
        );
        fs::write(dir.path().join("pixi-subset.toml"), "version = 1\n").unwrap();
        assert!(workspace_defaults(&manifest).is_err());
    }

    #[test]
    fn snapshot_does_not_follow_new_declarations_and_names_are_canonicalized() {
        let snapshot = names(&["planner"]);
        let mut state = State::default();
        state.environments.insert(
            "dev".into(),
            Environment {
                packages: snapshot.clone(),
            },
        );
        let expanded = names(&["planner", "gui"]);
        assert_eq!(state.selection("dev", &expanded), snapshot);
        assert_eq!(
            canonical(
                &names(&["Py_YAML", "PLANNER"]),
                &names(&["py-yaml", "planner"])
            ),
            names(&["py-yaml", "planner"])
        );
        assert!(validate(&names(&["deleted"]), &expanded).is_err());
    }
}
