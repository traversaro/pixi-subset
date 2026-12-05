// Copyright (c) 2026 Generative Bionics S.R.L.
// SPDX-License-Identifier: BSD-3-Clause
//! The installed executable is the sole authority for workspace discovery,
//! installation, activation and command execution. Released Rattler crates read
//! lockfiles and inventory without embedding Pixi implementation crates.
use crate::{cli, state::Selection};
use miette::{Context, IntoDiagnostic};
use serde::Deserialize;
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Stdio},
};

pub fn child(pixi: &Path, verb: &str, args: &[OsString]) -> Command {
    let mut command = Command::new(pixi);
    command.arg(verb).args(args);
    command
}

pub fn exit_status(status: ExitStatus) -> ! {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            // Preserve conventional shell signal status without embedding a
            // platform-specific signal library in the wrapper.
            std::process::exit(128 + signal);
        }
    }
    std::process::exit(status.code().unwrap_or(1));
}

pub fn status(mut command: Command) -> miette::Result<ExitStatus> {
    command
        .status()
        .into_diagnostic()
        .wrap_err("starting installed Pixi")
}

pub fn run(command: Command) -> miette::Result<()> {
    let status = status(command)?;
    if !status.success() {
        exit_status(status);
    }
    Ok(())
}

pub fn capture(mut command: Command) -> miette::Result<Vec<u8>> {
    let output = command
        .stderr(Stdio::inherit())
        .output()
        .into_diagnostic()
        .wrap_err("starting installed Pixi")?;
    if !output.status.success() {
        exit_status(output.status);
    }
    Ok(output.stdout)
}

pub fn help(pixi: &Path, verb: &str) -> miette::Result<cli::NativeHelp> {
    let mut command = child(pixi, verb, &["--help".into()]);
    command.env("NO_COLOR", "1");
    cli::NativeHelp::parse(&String::from_utf8(capture(command)?).into_diagnostic()?)
}

#[derive(Debug, Deserialize)]
pub struct Workspace {
    pub project_info: Option<Project>,
    pub environments_info: Vec<EnvironmentInfo>,
}
#[derive(Debug, Deserialize)]
pub struct Project {
    pub manifest_path: PathBuf,
}
#[derive(Debug, Deserialize)]
pub struct EnvironmentInfo {
    pub name: String,
    pub dependencies: Vec<String>,
    pub pypi_dependencies: Vec<String>,
    #[serde(default)]
    pub prefix: Option<PathBuf>,
    #[serde(default)]
    pub selected_platform: Option<Platform>,
    #[serde(default)]
    pub platforms: Vec<Platform>,
    #[serde(default)]
    pub tasks: Vec<String>,
}
#[derive(Debug, Deserialize)]
pub struct Platform {
    pub name: String,
    pub subdir: String,
}
impl EnvironmentInfo {
    pub fn prefix(&self) -> miette::Result<&Path> {
        self.prefix
            .as_deref()
            .ok_or_else(|| miette::miette!("pixi info omitted the prefix for {}", self.name))
    }
    pub fn platform(&self, requested: Option<&str>) -> miette::Result<&Platform> {
        if let Some(name) = requested {
            if let Some(p) = self.platforms.iter().find(|p| p.name == name) {
                return Ok(p);
            }
            let matches: Vec<_> = self.platforms.iter().filter(|p| p.subdir == name).collect();
            if matches.len() == 1 {
                return Ok(matches[0]);
            }
            miette::bail!(
                "platform {name} is missing or ambiguous in {}; use its declared name",
                self.name
            );
        }
        self.selected_platform.as_ref().ok_or_else(|| {
            miette::miette!(
                "Pixi did not select a compatible platform for {}; specify --platform explicitly",
                self.name
            )
        })
    }

    pub fn declared(&self) -> Selection {
        self.dependencies
            .iter()
            .map(|name| name.to_ascii_lowercase())
            .chain(
                self.pypi_dependencies
                    .iter()
                    .map(|name| crate::normalize_python_name(name)),
            )
            .collect()
    }
}
impl Workspace {
    pub fn discover(pixi: &Path, args: &[OsString]) -> miette::Result<Self> {
        let mut args = args.to_vec();
        args.push("--json".into());
        serde_json::from_slice(&capture(child(pixi, "info", &args))?)
            .into_diagnostic().wrap_err("reading `pixi info --json`; workspace metadata must include environment dependencies")
    }
    pub fn manifest_path(&self) -> miette::Result<&Path> {
        self.project_info
            .as_ref()
            .map(|p| p.manifest_path.as_path())
            .ok_or_else(|| miette::miette!("Pixi did not discover a workspace"))
    }
    pub fn root(&self) -> miette::Result<&Path> {
        self.manifest_path()?
            .parent()
            .ok_or_else(|| miette::miette!("Pixi did not discover a workspace"))
    }
    pub fn environment(&self, name: &str) -> miette::Result<&EnvironmentInfo> {
        self.environments_info
            .iter()
            .find(|e| e.name == name)
            .ok_or_else(|| miette::miette!("unknown environment {name}"))
    }
}
