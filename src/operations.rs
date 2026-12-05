// Copyright (c) 2026 Generative Bionics S.R.L.
// SPDX-License-Identifier: BSD-3-Clause
//! Materialization remains a native Pixi subprocess, with read-only planning and
//! postconditions. No installation, metadata invalidation or lock rewriting here.
use crate::{
    cli::{Invocation, NativeHelp, Scan},
    locked::{self, Graph},
    pixi::{self, Workspace},
    state::{self, Selection, State},
};
use miette::IntoDiagnostic;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    path::PathBuf,
};

/// Options the wrapper sets itself on the native install call.
const ROUTING: &[&str] = &[
    "environment",
    "all",
    "manifest-path",
    "workspace",
    "only",
    "no-prune",
    "prune",
];

/// Installed inventory outside the requested closure that must stay unchanged.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Retained {
    Conda(String),
    Pypi(String),
}

impl std::fmt::Display for Retained {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Conda(name) => write!(f, "conda:{name}"),
            Self::Pypi(name) => write!(f, "pypi:{name}"),
        }
    }
}

pub struct Plan {
    pub name: String,
    pub prefix: PathBuf,
    pub graph: Graph,
    pub roots: Selection,
    pub required: Selection,
    /// Version and build (empty for PyPI) recorded before installation.
    pub retained: BTreeMap<Retained, (String, String)>,
}

pub fn environment_name(scan: &Scan) -> String {
    scan.value("environment")
        .unwrap_or_else(|| "default".into())
}

fn fresh_prefix_hint(environment: &str) -> String {
    format!(
        "To start from a fresh prefix containing only your selection, run `pixi clean -e {environment}` and then `pixi subset install -e {environment}`"
    )
}

pub fn selected(
    workspace: &Workspace,
    state: &State,
    defaults: &State,
    name: &str,
    scan: &Scan,
    pixi_executable: &std::path::Path,
) -> miette::Result<(Graph, Selection)> {
    let environment = workspace.environment(name)?;
    let requested = scan.value("platform");
    let platform = environment.platform(requested.as_deref())?;
    // Native info roots describe its selected platform, not an arbitrary target.
    if environment
        .selected_platform
        .as_ref()
        .is_none_or(|p| p.name != platform.name)
        && !state.environments.contains_key(name)
        && !defaults.environments.contains_key(name)
    {
        miette::bail!(
            "target-platform defaults cannot be inferred from host-platform `pixi info`; save an explicit selection for {name} first"
        );
    }
    let mut graph = Graph::load(&workspace.root()?.join("pixi.lock"), name, &platform.name)?;
    let declared = environment.declared();
    let roots = state::canonical(
        &state.selection(name, &defaults.selection(name, &declared)),
        &graph.names(),
    );
    if environment
        .selected_platform
        .as_ref()
        .is_some_and(|p| p.name == platform.name)
    {
        state::validate(&roots, &declared)?;
    }
    state::validate(&roots, &graph.names())?;
    if graph.has_pypi() && !roots.is_empty() {
        // Pixi's public tree export owns marker/extras interpretation. Do not
        // import its internal crates or reimplement its PyPI marker environment.
        let mut args = scan.discovery();
        args.extend([
            "--environment".into(),
            name.into(),
            "--platform".into(),
            platform.name.clone().into(),
            "--json".into(),
            "--no-install".into(),
        ]);
        lock_policy(scan, &mut args);
        let trees: Vec<Value> =
            serde_json::from_slice(&pixi::capture(pixi::child(pixi_executable, "tree", &args))?)
                .into_diagnostic()?;
        fn edges(node: &Value, result: &mut BTreeMap<String, Selection>) {
            if let Some(name) = node["name"].as_str() {
                let adjacent = result.entry(name.to_string()).or_default();
                for child in node["dependencies"].as_array().into_iter().flatten() {
                    if let Some(name) = child["name"].as_str() {
                        adjacent.insert(name.to_string());
                    }
                }
            }
            for child in node["dependencies"].as_array().into_iter().flatten() {
                edges(child, result);
            }
        }
        for tree in trees {
            edges(&tree, &mut graph.pypi_edges);
        }
    }
    Ok((graph, roots))
}

fn make_plan(
    workspace: &Workspace,
    state: &State,
    defaults: &State,
    name: &str,
    scan: &Scan,
    install_help: &NativeHelp,
    pixi_executable: &std::path::Path,
) -> miette::Result<Plan> {
    let (graph, mut roots) = selected(workspace, state, defaults, name, scan, pixi_executable)?;
    if roots.is_empty() && scan.prune {
        miette::bail!(
            "native --only cannot express an empty pruned selection; an upstream empty-roots control is needed"
        );
    }
    let allowed = graph.closure(&roots, &Selection::new(), &Selection::new())?;
    let only: Selection = scan
        .values("only")
        .into_iter()
        .map(|n| n.to_ascii_lowercase())
        .collect();
    if !only.is_empty() {
        if !only.is_subset(&allowed) {
            miette::bail!("--only must stay within the saved selection's dependency closure");
        }
        roots = only;
    }
    let skip = scan
        .values("skip")
        .into_iter()
        .map(|n| n.to_ascii_lowercase())
        .collect();
    let hard_skip = scan
        .values("skip-with-deps")
        .into_iter()
        .map(|n| n.to_ascii_lowercase())
        .collect();
    let required = graph.closure(&roots, &skip, &hard_skip)?;
    let prefix = workspace.environment(name)?.prefix()?.to_path_buf();
    if workspace
        .environment(name)?
        .selected_platform
        .as_ref()
        .is_some_and(|p| {
            scan.value("platform")
                .is_some_and(|requested| requested != p.name && requested != p.subdir)
        })
        && prefix.is_dir()
        && std::fs::read_dir(&prefix)
            .into_diagnostic()?
            .next()
            .is_some()
    {
        miette::bail!(
            "refusing to switch the platform of a populated prefix: native Pixi may replace that prefix, violating retention of unmanaged files"
        );
    }
    let mut retained = BTreeMap::new();
    // An empty additive operation makes no native install call, and therefore
    // cannot remove or change any inventory (including foreign inventory).
    if !roots.is_empty() {
        let installed = locked::inventory(&prefix)?;
        let distributions = crate::distributions::inventory(&prefix, &installed)?;
        if !scan.prune {
            for (name, record) in &installed {
                if !required.contains(name) {
                    let record = &record.repodata_record.package_record;
                    retained.insert(
                        Retained::Conda(name.clone()),
                        (record.version.to_string(), record.build.to_string()),
                    );
                }
            }
            for distribution in distributions
                .values()
                .filter(|p| !p.conda_owned && !required.contains(&p.name))
            {
                retained.insert(
                    Retained::Pypi(distribution.name.clone()),
                    (distribution.version.clone(), String::new()),
                );
            }
        }
        let foreign: Vec<_> = distributions
            .values()
            .filter(|p| !p.conda_owned && !graph.packages.contains_key(&p.name))
            .map(|p| p.name.clone())
            .collect();
        if !scan.prune && !foreign.is_empty() && !install_help.supports("no-prune") {
            miette::bail!(
                "independently installed Python distributions absent from the lock could be removed: {}; native --no-prune is unavailable. The prefix was not changed. {}",
                foreign.join(", "),
                fresh_prefix_hint(name)
            );
        }
        let unknown: Vec<_> = installed
            .keys()
            .filter(|n| !graph.packages.contains_key(*n))
            .cloned()
            .collect();
        if !scan.prune && !unknown.is_empty() && !install_help.supports("no-prune") {
            miette::bail!(
                "refusing `pixi install --only`: installed packages absent from the lock could be removed: {}. Native --no-prune is unavailable. The prefix was not changed. {}",
                unknown.join(", "),
                fresh_prefix_hint(name)
            );
        }
    }
    Ok(Plan {
        name: name.into(),
        prefix,
        graph,
        roots,
        required,
        retained,
    })
}

pub fn lock_policy(scan: &Scan, args: &mut Vec<OsString>) {
    if !scan.has("locked")
        && !scan.has("frozen")
        && !crate::env_flag("PIXI_LOCKED")
        && !crate::env_flag("PIXI_FROZEN")
    {
        args.push("--frozen".into());
    }
}

pub fn validate_locked(
    invocation: &Invocation,
    scan: &Scan,
    workspace: &Workspace,
    name: &str,
) -> miette::Result<()> {
    if scan.has("locked") || crate::env_flag("PIXI_LOCKED") {
        let list = pixi::help(&invocation.pixi, "list")?;
        let mut args = scan.project(
            &list,
            &[
                "environment",
                "manifest-path",
                "workspace",
                "json",
                "fields",
                "explicit",
                "sort-by",
                "no-install",
                "frozen",
                "locked",
            ],
        );
        args.extend([
            "--manifest-path".into(),
            workspace.manifest_path()?.as_os_str().to_os_string(),
            "--environment".into(),
            name.into(),
            "--locked".into(),
            "--no-install".into(),
            "--json".into(),
        ]);
        pixi::capture(pixi::child(&invocation.pixi, "list", &args))?;
    }
    Ok(())
}

pub fn materialize(
    invocation: &Invocation,
    scan: &Scan,
    native: &NativeHelp,
    workspace: &Workspace,
    state: &State,
    defaults: &State,
) -> miette::Result<()> {
    if invocation.verb == "install" && scan.has("all") && scan.has("environment") {
        miette::bail!("--all conflicts with --environment");
    }
    if scan.has("locked") && scan.has("frozen") {
        miette::bail!("--locked conflicts with --frozen");
    }
    if invocation.verb == "run" {
        let mut args = vec!["--dry-run".into(), "--no-install".into()];
        lock_policy(scan, &mut args);
        args.extend(scan.without(&["dry-run", "no-install", "as-is"]));
        // Validate native arguments/task resolution before materialization. A dry
        // run with installation disabled cannot start the requested command.
        let output = pixi::child(&invocation.pixi, "run", &args)
            .output()
            .into_diagnostic()?;
        if !output.status.success() {
            use std::io::Write;
            std::io::stdout()
                .write_all(&output.stdout)
                .into_diagnostic()?;
            std::io::stderr()
                .write_all(&output.stderr)
                .into_diagnostic()?;
            pixi::exit_status(output.status);
        }
    }
    let mut name = environment_name(scan);
    let environments = if invocation.verb == "install" && scan.has("all") {
        workspace
            .environments_info
            .iter()
            .filter(|e| scan.has("platform") || e.selected_platform.is_some())
            .map(|e| e.name.clone())
            .collect()
    } else if invocation.verb == "install" && scan.has("environment") {
        scan.values("environment").into_iter().collect()
    } else if invocation.verb == "run" {
        task_environments(invocation, scan, workspace, &mut name)?
    } else {
        Selection::from([name.clone()])
    };
    prepare(
        invocation,
        scan,
        native,
        workspace,
        state,
        defaults,
        &environments,
    )?;
    if invocation.verb == "install" {
        return Ok(());
    }
    let mut args = vec!["--no-install".into()];
    lock_policy(scan, &mut args);
    // Keep an inferred task environment stable between planning and execution.
    if !scan.has("environment") {
        args.extend(["--environment".into(), name.into()]);
    }
    args.extend(scan.args.iter().cloned());
    pixi::run(pixi::child(&invocation.pixi, &invocation.verb, &args))
}

/// Install and verify the selected closure of each environment, as native
/// Pixi does before install/run/shell/list/tree unless installation is disabled.
pub fn prepare(
    invocation: &Invocation,
    scan: &Scan,
    native: &NativeHelp,
    workspace: &Workspace,
    state: &State,
    defaults: &State,
    environments: &Selection,
) -> miette::Result<()> {
    let fetched;
    let install_help = if invocation.verb == "install" {
        native
    } else {
        fetched = pixi::help(&invocation.pixi, "install")?;
        &fetched
    };
    if !install_help.supports("only") {
        miette::bail!("installed Pixi lacks install --only");
    }
    if scan.prune && !install_help.supports("prune") {
        miette::bail!(
            "subset --prune requires a native install --prune option; Pixi 0.86 --only retains other locked packages and cannot perform exact pruning. No installation was attempted"
        );
    }
    // Preflight every reached environment before modifying any prefix.
    let plans: Vec<_> = environments
        .iter()
        .map(|name| {
            make_plan(
                workspace,
                state,
                defaults,
                name,
                scan,
                install_help,
                &invocation.pixi,
            )
        })
        .collect::<miette::Result<_>>()?;
    for plan in &plans {
        if plan.roots.is_empty() {
            // make_plan already rejected empty pruning; an empty additive
            // selection makes no install call.
            validate_locked(invocation, scan, workspace, &plan.name)?;
        } else {
            install(invocation, scan, install_help, workspace, plan)?;
            locked::verify(&plan.graph, &plan.required, &plan.prefix, &plan.name)?;
            if scan.prune {
                check_pruned(plan)?;
            } else {
                check_retained(plan)?;
            }
        }
    }
    Ok(())
}

/// Delegate one environment's selective installation to native Pixi.
fn install(
    invocation: &Invocation,
    scan: &Scan,
    install_help: &NativeHelp,
    workspace: &Workspace,
    plan: &Plan,
) -> miette::Result<()> {
    let native_args = if invocation.verb == "install" {
        scan.without(ROUTING)
    } else {
        scan.project(install_help, ROUTING)
    };
    let mut args = Vec::new();
    lock_policy(scan, &mut args);
    args.extend([
        "--manifest-path".into(),
        workspace.manifest_path()?.as_os_str().to_os_string(),
        "--environment".into(),
        plan.name.clone().into(),
    ]);
    for root in &plan.roots {
        args.extend(["--only".into(), root.into()]);
    }
    if scan.prune {
        args.push("--prune".into());
    } else if install_help.supports("no-prune") {
        args.push("--no-prune".into());
    }
    args.extend(native_args);
    pixi::run(pixi::child(&invocation.pixi, "install", &args))
}

/// Inventory outside the requested closure must be unchanged after installation.
fn check_retained(plan: &Plan) -> miette::Result<()> {
    let installed = locked::inventory(&plan.prefix)?;
    let distributions = crate::distributions::inventory(&plan.prefix, &installed)?;
    for (key, (version, build)) in &plan.retained {
        let unchanged = match key {
            Retained::Conda(name) => installed.get(name).is_some_and(|p| {
                let record = &p.repodata_record.package_record;
                record.version.to_string() == *version && record.build.as_str() == build.as_str()
            }),
            Retained::Pypi(name) => distributions
                .get(name)
                .is_some_and(|p| p.version == *version),
        };
        if !unchanged {
            miette::bail!(
                "native selective installation unexpectedly changed retained package {key}; the command/shell was not started"
            );
        }
    }
    Ok(())
}

/// Native pruning must leave only the requested closure.
fn check_pruned(plan: &Plan) -> miette::Result<()> {
    let installed = locked::inventory(&plan.prefix)?;
    let mut extra: Vec<_> = installed
        .keys()
        .filter(|n| !plan.required.contains(*n))
        .map(|n| Retained::Conda(n.clone()).to_string())
        .collect();
    extra.extend(
        crate::distributions::inventory(&plan.prefix, &installed)?
            .into_values()
            .filter(|p| !p.conda_owned && !plan.required.contains(&p.name))
            .map(|p| Retained::Pypi(p.name).to_string()),
    );
    if !extra.is_empty() {
        miette::bail!(
            "native --prune did not prune the requested subset: {}",
            extra.join(", ")
        );
    }
    Ok(())
}

fn task_environments(
    invocation: &Invocation,
    scan: &Scan,
    workspace: &Workspace,
    name: &mut String,
) -> miette::Result<Selection> {
    let task = scan.positionals.first().unwrap().to_string_lossy();
    if scan.has("executable") {
        return Ok(Selection::from([name.clone()]));
    }
    if !workspace
        .environment(name)?
        .tasks
        .iter()
        .any(|t| t == task.as_ref())
        && !scan.has("environment")
    {
        let candidates: Vec<_> = workspace
            .environments_info
            .iter()
            .filter(|e| e.tasks.iter().any(|t| t == task.as_ref()))
            .collect();
        if candidates.len() > 1 {
            miette::bail!("task {task} is ambiguous; specify --environment before materialization");
        }
        if let Some(env) = candidates.first() {
            *name = env.name.clone();
        }
    }
    if !workspace
        .environment(name)?
        .tasks
        .iter()
        .any(|t| t == task.as_ref())
    {
        return Ok(Selection::from([name.clone()]));
    }
    if scan.has("platform") {
        miette::bail!(
            "native task list does not export a resolved plan for an explicit platform; use --executable, or materialize environments separately and run --no-install"
        );
    }
    let mut command = pixi::child(&invocation.pixi, "task", &["list".into(), "--json".into()]);
    command.args([
        OsString::from("--manifest-path"),
        workspace.manifest_path()?.as_os_str().to_os_string(),
    ]);
    let exported: Vec<Value> =
        serde_json::from_slice(&pixi::capture(command)?).into_diagnostic()?;
    let mut tasks = BTreeMap::<(String, String), Value>::new();
    for env in exported {
        let environment = env["environment"]
            .as_str()
            .ok_or_else(|| miette::miette!("native task export omitted environment"))?;
        let mut resolved = BTreeMap::<String, Value>::new();
        for feature in env["features"].as_array().into_iter().flatten() {
            for task in feature["tasks"].as_array().into_iter().flatten() {
                let task_name = task["name"].as_str().unwrap_or_default().to_string();
                if resolved
                    .get(&task_name)
                    .is_some_and(|existing| existing != task)
                {
                    miette::bail!(
                        "ambiguous feature task {task_name}; a native resolved task-plan export is required"
                    );
                }
                resolved.insert(task_name, task.clone());
            }
        }
        for task in env["tasks"].as_array().into_iter().flatten() {
            resolved.insert(
                task["name"].as_str().unwrap_or_default().to_string(),
                task.clone(),
            );
        }
        tasks.extend(
            resolved
                .into_iter()
                .map(|(task, value)| ((environment.to_string(), task), value)),
        );
    }
    let mut environments = Selection::new();
    let mut pending = vec![(name.clone(), task.into_owned())];
    let mut seen = BTreeSet::new();
    while let Some((environment, task)) = pending.pop() {
        if !seen.insert((environment.clone(), task.clone())) {
            continue;
        }
        environments.insert(environment.clone());
        let definition = tasks
            .get(&(environment.clone(), task.clone()))
            .ok_or_else(|| miette::miette!("cannot plan native task {environment}:{task}"))?;
        if definition["default_environment"]
            .as_str()
            .is_some_and(|value| value != environment)
        {
            miette::bail!(
                "task {task} uses default_environment; a native resolved task-plan export is required"
            );
        }
        if scan.has("skip-deps") {
            continue;
        }
        for dependency in definition["depends_on"].as_array().into_iter().flatten() {
            let next = dependency["task_name"]
                .as_str()
                .ok_or_else(|| miette::miette!("unsupported native task dependency export"))?;
            if next.contains("{{") {
                miette::bail!(
                    "templated task dependencies need a native resolved task-plan export"
                );
            }
            pending.push((
                dependency["environment"]
                    .as_str()
                    .unwrap_or(&environment)
                    .to_string(),
                next.to_string(),
            ));
        }
    }
    Ok(environments)
}
