// Copyright (c) 2026 Generative Bionics S.R.L.
// SPDX-License-Identifier: BSD-3-Clause
use crate::{
    cli::{Invocation, NativeHelp, Scan},
    locked::Graph,
    pixi::{self, Workspace},
    state::Selection,
};
use miette::IntoDiagnostic;
use regex::Regex;
use serde_json::Value;
use std::ffi::OsString;

fn pattern(scan: &Scan) -> miette::Result<Option<Regex>> {
    if scan.positionals.len() > 1 {
        miette::bail!("expected at most one package regex");
    }
    scan.positionals
        .first()
        .map(|value| Regex::new(&value.to_string_lossy()).into_diagnostic())
        .transpose()
}
fn json_output(scan: &Scan) -> bool {
    scan.has("json") || scan.has("json-pretty")
}
fn cell(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(a)) => a
            .iter()
            .map(|v| cell(Some(v)))
            .collect::<Vec<_>>()
            .join(", "),
        Some(value) => value.to_string(),
    }
}

/// List the selected packages and their dependency closure from the lockfile,
/// whether or not they are installed. Native `list --no-install` supplies the
/// locked metadata; the selected closure decides which entries are shown.
pub fn list(
    invocation: &Invocation,
    scan: &Scan,
    help: &NativeHelp,
    workspace: &Workspace,
    name: &str,
    graph: &Graph,
    roots: &Selection,
) -> miette::Result<()> {
    let pattern = pattern(scan)?;
    let closure = graph.closure(roots, &Selection::new(), &Selection::new())?;
    let mut packages = Vec::new();
    if !closure.is_empty() {
        let mut args = scan.project(
            help,
            &[
                "environment",
                "manifest-path",
                "workspace",
                "json",
                "fields",
                "explicit",
                "no-install",
            ],
        );
        crate::operations::lock_policy(scan, &mut args);
        args.extend([
            "--manifest-path".into(),
            workspace.manifest_path()?.as_os_str().to_os_string(),
            "--environment".into(),
            name.into(),
            "--json".into(),
            "--no-install".into(),
        ]);
        let values: Vec<Value> = serde_json::from_slice(&pixi::capture(pixi::child(
            &invocation.pixi,
            "list",
            &args,
        ))?)
        .into_diagnostic()?;
        for mut package in values {
            let Some(package_name) = package["name"].as_str().map(str::to_owned) else {
                continue;
            };
            // Locked PyPI names are normalized; native display names may not be.
            let key = if closure.contains(&package_name) {
                package_name.clone()
            } else {
                crate::normalize_python_name(&package_name)
            };
            if !closure.contains(&key)
                || pattern
                    .as_ref()
                    .is_some_and(|pattern| !pattern.is_match(&package_name))
            {
                continue;
            }
            let explicit = roots.contains(&key);
            if scan.has("explicit") && !explicit {
                continue;
            }
            package["is_explicit"] = explicit.into();
            packages.push(package);
        }
    }
    let sort = scan.value("sort-by").unwrap_or_else(|| "name".into());
    match sort.as_str() {
        "name" => packages.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str())),
        "kind" => packages.sort_by(|a, b| {
            a["kind"]
                .as_str()
                .cmp(&b["kind"].as_str())
                .then(a["name"].as_str().cmp(&b["name"].as_str()))
        }),
        "size" => packages.sort_by(|a, b| {
            b["size_bytes"]
                .as_u64()
                .cmp(&a["size_bytes"].as_u64())
                .then(a["name"].as_str().cmp(&b["name"].as_str()))
        }),
        _ => {
            miette::bail!("unsupported inventory sort {sort}");
        }
    }
    if json_output(scan) {
        if scan.has("fields") {
            miette::bail!("--fields conflicts with --json");
        }
        println!(
            "{}",
            serde_json::to_string_pretty(&packages).into_diagnostic()?
        );
    } else {
        let fields: Vec<_> = if scan.has("fields") {
            scan.values("fields")
                .into_iter()
                .flat_map(|s| s.split(',').map(str::to_owned).collect::<Vec<_>>())
                .collect()
        } else {
            ["name", "version", "build", "size", "kind", "source"]
                .map(str::to_string)
                .to_vec()
        };
        let allowed = help.allowed_values("fields");
        for field in &fields {
            if !allowed.contains(field) {
                miette::bail!("unknown native inventory field {field}");
            }
        }
        for package in packages {
            println!(
                "{}",
                fields
                    .iter()
                    .map(|field| {
                        let key = match field.as_str() {
                            "size" => "size_bytes".into(),
                            "is-editable" => "is_editable".into(),
                            field => field.replace('-', "_"),
                        };
                        cell(package.get(&key))
                    })
                    .collect::<Vec<_>>()
                    .join("\t")
            );
        }
    }
    Ok(())
}

pub fn tree(
    invocation: &Invocation,
    scan: &Scan,
    help: &NativeHelp,
    workspace: &Workspace,
    name: &str,
    graph: &Graph,
    roots: &Selection,
) -> miette::Result<()> {
    let allowed = graph.closure(roots, &Selection::new(), &Selection::new())?;
    let _ = pattern(scan)?;
    if roots.is_empty() {
        if json_output(scan) {
            println!("[]");
        }
        return Ok(());
    }
    let mut args = scan.project(
        help,
        &[
            "environment",
            "manifest-path",
            "workspace",
            "json",
            "no-install",
        ],
    );
    crate::operations::lock_policy(scan, &mut args);
    args.extend([
        "--manifest-path".into(),
        workspace.manifest_path()?.as_os_str().to_os_string(),
        "--environment".into(),
        name.into(),
        "--json".into(),
        "--no-install".into(),
    ]);
    let regex = scan.positionals.first().cloned().or_else(|| {
        if scan.has("invert") {
            None
        } else {
            Some(
                format!(
                    "^(?:{})$",
                    roots
                        .iter()
                        .map(|r| regex::escape(r))
                        .collect::<Vec<_>>()
                        .join("|")
                )
                .into(),
            )
        }
    });
    if let Some(regex) = regex {
        args.extend([OsString::from("--"), regex]);
    }
    let mut trees: Vec<Value> = serde_json::from_slice(&pixi::capture(pixi::child(
        &invocation.pixi,
        "tree",
        &args,
    ))?)
    .into_diagnostic()?;
    trees.retain_mut(|node| filter(node, &allowed));
    if json_output(scan) {
        println!(
            "{}",
            serde_json::to_string_pretty(&trees).into_diagnostic()?
        );
    } else {
        for tree in trees {
            print_tree(&tree, "", true, true);
        }
    }
    Ok(())
}
fn filter(node: &mut Value, allowed: &Selection) -> bool {
    if !node["name"]
        .as_str()
        .is_some_and(|name| allowed.contains(name))
    {
        return false;
    }
    for key in ["dependencies", "required_by"] {
        if let Some(children) = node[key].as_array_mut() {
            children.retain_mut(|child| filter(child, allowed));
        }
    }
    true
}
fn print_tree(node: &Value, prefix: &str, last: bool, root: bool) {
    println!(
        "{}{}{} {}",
        prefix,
        if root {
            ""
        } else if last {
            "└── "
        } else {
            "├── "
        },
        cell(node.get("name")),
        cell(node.get("version"))
    );
    let next = format!(
        "{}{}",
        prefix,
        if root {
            ""
        } else if last {
            "    "
        } else {
            "│   "
        }
    );
    for key in ["dependencies", "required_by"] {
        if let Some(children) = node[key].as_array() {
            for (index, child) in children.iter().enumerate() {
                print_tree(child, &next, index + 1 == children.len(), false);
            }
        }
    }
}
