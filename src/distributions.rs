// Copyright (c) 2026 Generative Bionics S.R.L.
// SPDX-License-Identifier: BSD-3-Clause
//! Read installed Python metadata without executing Python, .pth or setup code.
use miette::{Context, IntoDiagnostic};
use rattler_conda_types::PrefixRecord;
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

#[derive(Debug, Serialize)]
pub struct Distribution {
    pub name: String,
    pub version: String,
    pub conda_owned: bool,
}

pub fn inventory(
    prefix: &Path,
    conda: &BTreeMap<String, PrefixRecord>,
) -> miette::Result<BTreeMap<String, Distribution>> {
    let owned: BTreeSet<PathBuf> = conda
        .values()
        .flat_map(|p| {
            p.files
                .iter()
                .chain(p.paths_data.paths.iter().map(|entry| &entry.relative_path))
                .cloned()
        })
        .collect();
    let mut sites = vec![prefix.join("Lib/site-packages")];
    let lib = prefix.join("lib");
    if lib.is_dir() {
        for entry in std::fs::read_dir(lib).into_diagnostic()? {
            let path = entry.into_diagnostic()?.path();
            if path
                .file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("python"))
            {
                sites.push(path.join("site-packages"));
            }
        }
    }
    let mut result = BTreeMap::new();
    for site in sites.into_iter().filter(|p| p.is_dir()) {
        for entry in std::fs::read_dir(site).into_diagnostic()? {
            let path = entry.into_diagnostic()?.path();
            let name = path.file_name().unwrap().to_string_lossy();
            let metadata = if name.ends_with(".dist-info") {
                path.join("METADATA")
            } else if name.ends_with(".egg-info") {
                if path.is_file() {
                    path.clone()
                } else {
                    path.join("PKG-INFO")
                }
            } else if name.ends_with(".egg-link") {
                miette::bail!(
                    "legacy editable metadata {} cannot be verified without executing Python",
                    path.display()
                );
            } else {
                continue;
            };
            let contents = std::fs::read_to_string(&metadata)
                .into_diagnostic()
                .wrap_err_with(|| {
                    format!("reading installed Python metadata {}", metadata.display())
                })?;
            let (name, version) = parse_metadata(&contents).wrap_err_with(|| {
                format!("reading installed Python metadata {}", metadata.display())
            })?;
            let conda_owned = owned.contains(metadata.strip_prefix(prefix).unwrap());
            if result
                .insert(
                    name.clone(),
                    Distribution {
                        name: name.clone(),
                        version,
                        conda_owned,
                    },
                )
                .is_some()
            {
                miette::bail!(
                    "multiple installed Python distributions named {name}; cannot verify an ambiguous prefix"
                );
            }
        }
    }
    Ok(result)
}

/// Read the normalized Name and the Version from core metadata headers.
fn parse_metadata(contents: &str) -> miette::Result<(String, String)> {
    let mut fields = BTreeMap::<String, String>::new();
    let mut previous = String::new();
    for line in contents.lines().take_while(|line| !line.is_empty()) {
        if line.starts_with([' ', '\t']) {
            if let Some(value) = fields.get_mut(&previous) {
                value.push_str(line.trim());
            }
        } else if let Some((key, value)) = line.split_once(':') {
            previous = key.to_ascii_lowercase();
            if fields
                .insert(previous.clone(), value.trim().into())
                .is_some()
                && ["name", "version"].contains(&previous.as_str())
            {
                miette::bail!("ambiguous Name or Version header");
            }
        }
    }
    let name = crate::normalize_python_name(
        fields
            .get("name")
            .ok_or_else(|| miette::miette!("missing Name header"))?,
    );
    let version = fields
        .remove("version")
        .ok_or_else(|| miette::miette!("missing Version header"))?;
    Ok((name, version))
}

#[cfg(test)]
mod tests {
    use super::parse_metadata;

    #[test]
    fn metadata_headers() {
        assert_eq!(
            parse_metadata("Metadata-Version: 2.1\nName: Extra_Pkg\nVersion: 1.0\n\nName: body\n")
                .unwrap(),
            ("extra-pkg".to_string(), "1.0".to_string())
        );
        assert!(parse_metadata("Name: a\nName: b\nVersion: 1\n").is_err());
        assert!(parse_metadata("Version: 1\n").is_err());
        assert!(parse_metadata("Name: a\n").is_err());
    }
}
