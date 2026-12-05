// Copyright (c) 2026 Generative Bionics S.R.L.
// SPDX-License-Identifier: BSD-3-Clause
mod cli;
mod distributions;
mod locked;
mod operations;
mod pixi;
mod state;
mod views;

use clap::{Args, Parser, Subcommand};
use miette::IntoDiagnostic;
use state::{Selection, State};
use std::{
    ffi::OsString,
    fs::{self, OpenOptions},
};

fn normalize_python_name(name: &str) -> String {
    let mut result = String::new();
    for c in name.to_ascii_lowercase().chars() {
        if matches!(c, '-' | '_' | '.') {
            if !result.ends_with('-') {
                result.push('-');
            }
        } else {
            result.push(c);
        }
    }
    result
}

#[derive(Parser)]
struct Management {
    #[arg(long, short = 'm', global = true, conflicts_with = "workspace")]
    manifest_path: Option<OsString>,
    #[arg(long, short = 'w', global = true)]
    workspace: Option<OsString>,
    #[arg(long, short = 'e', global = true)]
    environment: Option<String>,
    #[arg(long, global = true)]
    config_file: Option<OsString>,
    #[arg(long, global = true)]
    no_config: bool,
    /// Accepted for symmetry with wrapped commands; selection output is plain.
    #[allow(dead_code)]
    #[arg(long, global = true)]
    color: Option<String>,
    #[command(subcommand)]
    command: SelectionCommand,
}
#[derive(Subcommand)]
enum SelectionCommand {
    Include(Packages),
    Exclude(Packages),
    Reset,
    Show {
        #[arg(long)]
        json: bool,
    },
}
#[derive(Args)]
#[group(required = true, multiple = false)]
struct Packages {
    #[arg(num_args=1..)]
    packages: Vec<String>,
    #[arg(long)]
    all: bool,
}

fn main() -> miette::Result<()> {
    let Some(invocation) = cli::Invocation::parse(std::env::args_os().skip(1))? else {
        return Ok(());
    };
    if invocation.verb == "doctor" {
        return doctor(invocation);
    }
    if cli::MANAGEMENT.contains(&invocation.verb.as_str()) {
        return manage(invocation);
    }
    let native = pixi::help(&invocation.pixi, &invocation.verb)?;
    let materializes =
        ["install", "run", "shell", "shell-hook"].contains(&invocation.verb.as_str());
    let scan = native.scan(&invocation.args, invocation.verb == "run", materializes)?;
    if scan.has("help") || scan.has("h") || scan.has("script") {
        return pixi::run(pixi::child(
            &invocation.pixi,
            &invocation.verb,
            &invocation.args,
        ));
    }
    let no_install = ["run", "shell", "shell-hook"].contains(&invocation.verb.as_str())
        && (scan.has("no-install")
            || env_flag("PIXI_NO_INSTALL")
            || scan.has("as-is")
            || (invocation.verb == "run" && (scan.has("dry-run") || scan.positionals.is_empty())));
    if no_install {
        if scan.prune {
            miette::bail!("--prune cannot be combined with a non-installing operation");
        }
        let mut forwarded = Vec::new();
        if !scan.has("as-is") && !scan.has("no-install") {
            forwarded.push("--no-install".into());
        }
        if !scan.has("frozen")
            && !scan.has("locked")
            && !env_flag("PIXI_FROZEN")
            && !env_flag("PIXI_LOCKED")
        {
            forwarded.push("--frozen".into());
        }
        forwarded.extend(scan.args);
        return pixi::run(pixi::child(&invocation.pixi, &invocation.verb, &forwarded));
    }
    let workspace = pixi::Workspace::discover(&invocation.pixi, &scan.discovery())?;
    let name = operations::environment_name(&scan);
    let directory = workspace.root()?.join(".pixi");
    fs::create_dir_all(&directory).into_diagnostic()?;
    let guard = state_lock(&directory)?;
    let state = State::load(&directory.join("subset.toml"))?;
    let defaults = state::workspace_defaults(workspace.manifest_path()?)?;
    drop(guard);
    // Like native list/tree, first bring the (subset) environment up to date
    // unless installation is disabled.
    let views_install = ["list", "tree"].contains(&invocation.verb.as_str())
        && !(scan.has("no-install") || scan.has("as-is") || env_flag("PIXI_NO_INSTALL"));
    if views_install {
        operations::prepare(
            &invocation,
            &scan,
            &native,
            &workspace,
            &state,
            &defaults,
            &Selection::from([name.clone()]),
        )?;
    }
    if invocation.verb == "list" {
        operations::validate_locked(&invocation, &scan, &workspace, &name)?;
        let (graph, roots) = operations::selected(
            &workspace,
            &state,
            &defaults,
            &name,
            &scan,
            &invocation.pixi,
        )?;
        return views::list(
            &invocation,
            &scan,
            &native,
            &workspace,
            &name,
            &graph,
            &roots,
        );
    }
    if invocation.verb == "tree" {
        operations::validate_locked(&invocation, &scan, &workspace, &name)?;
        let (graph, roots) = operations::selected(
            &workspace,
            &state,
            &defaults,
            &name,
            &scan,
            &invocation.pixi,
        )?;
        return views::tree(
            &invocation,
            &scan,
            &native,
            &workspace,
            &name,
            &graph,
            &roots,
        );
    }
    operations::materialize(&invocation, &scan, &native, &workspace, &state, &defaults)
}

/// Mirror clap's falsey parsing of boolean environment flags: any value other
/// than an explicit false spelling enables the flag.
fn env_flag(name: &str) -> bool {
    std::env::var(name).is_ok_and(|value| is_truthy(&value))
}

fn is_truthy(value: &str) -> bool {
    !matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "" | "0" | "n" | "no" | "f" | "false" | "off"
    )
}

fn state_lock(directory: &std::path::Path) -> miette::Result<std::fs::File> {
    let guard = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(directory.join("subset.lock"))
        .into_diagnostic()?;
    fs2::FileExt::lock_exclusive(&guard).into_diagnostic()?;
    Ok(guard)
}

fn manage(invocation: cli::Invocation) -> miette::Result<()> {
    let parsed = Management::parse_from(
        std::iter::once(OsString::from("pixi-subset"))
            .chain(std::iter::once(invocation.verb.into()))
            .chain(invocation.args),
    );
    let mut discovery = Vec::new();
    for (flag, value) in [
        ("--manifest-path", parsed.manifest_path),
        ("--workspace", parsed.workspace),
        ("--config-file", parsed.config_file),
    ] {
        if let Some(value) = value {
            discovery.extend([flag.into(), value]);
        }
    }
    if parsed.no_config {
        discovery.push("--no-config".into());
    }
    let workspace = pixi::Workspace::discover(&invocation.pixi, &discovery)?;
    let name = parsed.environment.unwrap_or_else(|| "default".into());
    let declared = workspace.environment(&name)?.declared();
    let directory = workspace.root()?.join(".pixi");
    fs::create_dir_all(&directory).into_diagnostic()?;
    let _guard = state_lock(&directory)?;
    let path = directory.join("subset.toml");
    let mut state = State::load(&path)?;
    let defaults = state::workspace_defaults(workspace.manifest_path()?)?;
    let default_selection = state::canonical(&defaults.selection(&name, &declared), &declared);
    let mut selected = state::canonical(&state.selection(&name, &default_selection), &declared);
    match parsed.command {
        SelectionCommand::Show { json } => {
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&selected).into_diagnostic()?
                );
            } else {
                for package in &selected {
                    println!("{package}");
                }
            }
            if state.environments.contains_key(&name) && selected != default_selection {
                eprintln!(
                    "note: local selection for {name} differs from the workspace default; `pixi subset reset` restores it"
                );
            }
            return Ok(());
        }
        SelectionCommand::Reset => {
            state.environments.remove(&name);
        }
        SelectionCommand::Include(packages) => {
            if packages.all {
                selected = declared;
            } else {
                let requested = state::canonical(
                    &packages.packages.into_iter().collect::<Selection>(),
                    &declared,
                );
                state::validate(&requested, &declared)?;
                selected.extend(requested);
            }
            state
                .environments
                .insert(name, state::Environment { packages: selected });
        }
        SelectionCommand::Exclude(packages) => {
            if packages.all {
                selected.clear();
            } else {
                let requested = state::canonical(
                    &packages.packages.into_iter().collect::<Selection>(),
                    &declared,
                );
                let unknown: Vec<_> = requested.difference(&selected).cloned().collect();
                if !unknown.is_empty() {
                    eprintln!("warning: not selected, ignored: {}", unknown.join(", "));
                }
                selected.retain(|name| !requested.contains(name));
            }
            state
                .environments
                .insert(name, state::Environment { packages: selected });
        }
    }
    state.save(&path)
}

fn doctor(invocation: cli::Invocation) -> miette::Result<()> {
    let json = invocation.args == [OsString::from("--json")];
    if !json && !invocation.args.is_empty() {
        miette::bail!("usage: pixi subset [--pixi PATH] doctor [--json]");
    }
    let help = pixi::help(&invocation.pixi, "install")?;
    let report = serde_json::json!({
        "lockfile_and_conda_inventory": "published Rattler crates",
        "installation": "external pixi install --only, with preflight and post-verification",
        "install_only": help.supports("only"),
        "prune": help.supports("prune"),
        "no_prune": help.supports("no-prune"),
        "source_and_pypi_installation": "delegated to Pixi; versioned records checked, partial/local sources checked for presence only",
        "limitations": ["changed --only selection can return success without installing requested packages on Pixi 0.86", "inventory absent from the lock blocks installation unless native --no-prune is supported", "source rebuild freshness stays with Pixi; partial/local sources have no locked version to compare", "complex/templated task planning is rejected when it cannot be resolved from native JSON"]
    });
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).into_diagnostic()?
        );
    } else {
        println!(
            "Lockfile/inventory: released Rattler crates; install: external Pixi --only with verification."
        );
        println!(
            "Native --only: {}; --prune: {}; --no-prune: {}",
            help.supports("only"),
            help.supports("prune"),
            help.supports("no-prune")
        );
        println!(
            "Source builds and PyPI stay with Pixi. Cache/retention limitations are checked, not bypassed. See docs/pixi-cli-gaps.md and `pixi run probe-pixi`."
        );
    }
    if !help.supports("only") {
        miette::bail!("installed Pixi lacks install --only");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn environment_flags_follow_clap_falsey_parsing() {
        for value in ["1", "true", "TRUE", "yes", "on"] {
            assert!(super::is_truthy(value), "{value}");
        }
        for value in ["", "0", "false", "False", "no", "off", "n", "f"] {
            assert!(!super::is_truthy(value), "{value}");
        }
    }
}
