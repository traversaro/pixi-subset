// Copyright (c) 2026 Generative Bionics S.R.L.
// SPDX-License-Identifier: BSD-3-Clause
//! Read-only lock traversal and prefix inventory using published Rattler APIs.
use crate::state::Selection;
use miette::{Context, IntoDiagnostic};
use rattler_conda_types::{MatchSpec, PrefixRecord};
use rattler_lock::{CondaPackageData, LockFile, LockedPackage};
use std::{collections::BTreeMap, path::Path};

pub struct Graph {
    pub packages: BTreeMap<String, LockedPackage>,
    pub pypi_edges: BTreeMap<String, Selection>,
}
impl Graph {
    pub fn load(path: &Path, environment: &str, platform: &str) -> miette::Result<Self> {
        let lock = LockFile::from_path(path).into_diagnostic().wrap_err(
            "reading pixi.lock without modifying it; run `pixi lock` separately if needed",
        )?;
        let env = lock
            .environment(environment)
            .ok_or_else(|| miette::miette!("missing locked environment {environment}"))?;
        let platform = lock
            .platform(platform)
            .ok_or_else(|| miette::miette!("missing locked platform {platform}"))?;
        let packages = env.packages(platform).ok_or_else(|| {
            miette::miette!(
                "environment {environment} is not locked for {}",
                platform.name()
            )
        })?;
        let mut records = BTreeMap::new();
        for package in packages {
            if records
                .insert(package.name().to_string(), package.clone())
                .is_some()
            {
                miette::bail!(
                    "ambiguous Conda/PyPI name {} in locked environment {environment}",
                    package.name()
                );
            }
        }
        Ok(Self {
            packages: records,
            pypi_edges: BTreeMap::new(),
        })
    }
    pub fn dependencies(&self, name: &str) -> miette::Result<Selection> {
        match self.packages.get(name) {
            Some(LockedPackage::Conda(data)) => data
                .depends()
                .iter()
                .map(|spec| {
                    let parsed: MatchSpec = spec
                        .parse()
                        .into_diagnostic()
                        .wrap_err_with(|| format!("reading dependency {spec} of {name}"))?;
                    parsed
                        .name
                        .as_exact()
                        .map(|name| name.as_normalized().to_owned())
                        .ok_or_else(|| {
                            miette::miette!("dependency {spec} does not have an exact package name")
                        })
                })
                .filter_map(|result| match result {
                    Ok(name) if name.starts_with("__") => None,
                    other => Some(other),
                })
                .collect(),
            Some(LockedPackage::Pypi(_)) => {
                let mut dependencies = self.pypi_edges.get(name).cloned().ok_or_else(|| {
                    miette::miette!(
                        "native marker-aware tree export did not describe PyPI package {name}"
                    )
                })?;
                if !self.packages.contains_key("python") {
                    miette::bail!("PyPI package {name} has no locked Python interpreter to verify");
                }
                dependencies.insert("python".into());
                Ok(dependencies)
            }
            None => Err(miette::miette!(
                "package {name} is absent from this locked environment/platform"
            )),
        }
    }
    pub fn closure(
        &self,
        roots: &Selection,
        skip: &Selection,
        hard_skip: &Selection,
    ) -> miette::Result<Selection> {
        let mut pending: Vec<_> = roots.iter().cloned().collect();
        let mut seen = Selection::new();
        let mut result = Selection::new();
        while let Some(name) = pending.pop() {
            if !seen.insert(name.clone()) || hard_skip.contains(&name) {
                continue;
            }
            pending.extend(self.dependencies(&name)?);
            if !skip.contains(&name) {
                result.insert(name);
            }
        }
        Ok(result)
    }
    pub fn names(&self) -> Selection {
        self.packages.keys().cloned().collect()
    }
    pub fn is_pypi(&self, name: &str) -> bool {
        matches!(self.packages.get(name), Some(LockedPackage::Pypi(_)))
    }
    pub fn has_pypi(&self) -> bool {
        self.packages
            .values()
            .any(|p| matches!(p, LockedPackage::Pypi(_)))
    }
}

pub fn inventory(prefix: &Path) -> miette::Result<BTreeMap<String, PrefixRecord>> {
    let mut result = BTreeMap::new();
    for record in PrefixRecord::collect_from_prefix::<PrefixRecord>(prefix)
        .into_diagnostic()
        .wrap_err("reading installed Conda inventory")?
    {
        let name = record
            .repodata_record
            .package_record
            .name
            .as_normalized()
            .to_string();
        if result.insert(name.clone(), record).is_some() {
            miette::bail!(
                "multiple installed Conda records named {name}; cannot verify an ambiguous prefix"
            );
        }
    }
    Ok(result)
}

pub fn verify(
    graph: &Graph,
    required: &Selection,
    prefix: &Path,
    environment: &str,
) -> miette::Result<()> {
    let actual = inventory(prefix)?;
    let distributions = crate::distributions::inventory(prefix, &actual)?;
    let mut wrong = Vec::new();
    for name in required {
        let matching = match graph.packages.get(name) {
            Some(LockedPackage::Conda(CondaPackageData::Binary(data))) => {
                let expected = &data.package_record;
                actual.get(name).is_some_and(|record| {
                    let installed = &record.repodata_record.package_record;
                    installed.version == expected.version
                        && installed.build == expected.build
                        && installed.build_number == expected.build_number
                        && expected
                            .sha256
                            .is_none_or(|hash| installed.sha256 == Some(hash))
                        && expected.md5.is_none_or(|hash| installed.md5 == Some(hash))
                })
            }
            Some(LockedPackage::Conda(CondaPackageData::Source(data))) => {
                actual.get(name).is_some_and(|record| {
                    data.record().is_none_or(|expected| {
                        let installed = &record.repodata_record.package_record;
                        installed.version == expected.version && installed.build == expected.build
                    })
                })
            }
            Some(LockedPackage::Pypi(data)) => {
                distributions.get(name).is_some_and(|distribution| {
                    data.version().is_none_or(|expected| {
                        distribution
                            .version
                            .parse::<pep440_rs::Version>()
                            .is_ok_and(|version| &version == expected)
                    })
                })
            }
            None => false,
        };
        if !matching {
            wrong.push(name.clone());
        }
    }
    if !wrong.is_empty() {
        miette::bail!(
            "`pixi install --only` returned success, but the prefix does not contain the requested locked packages: {}. Pixi 0.86 can skip packages added to an already installed selection. The command/shell was not started. To recover, run `pixi clean -e {environment}` and then `pixi subset install -e {environment}`. See docs/pixi-cli-gaps.md",
            wrong.join(", ")
        );
    }
    Ok(())
}
