// Copyright (c) 2026 Generative Bionics S.R.L.
// SPDX-License-Identifier: BSD-3-Clause

//! Parse only extension controls. Native arguments are retained as OsStrings;
//! the installed executable's help describes option arity, not a pinned schema.
use miette::{IntoDiagnostic, bail};
use regex::Regex;
use std::{collections::BTreeMap, ffi::OsString, path::PathBuf};

pub const WRAPPED: [&str; 6] = ["install", "run", "shell", "shell-hook", "list", "tree"];
pub const MANAGEMENT: [&str; 4] = ["include", "exclude", "reset", "show"];

#[derive(Clone, Debug)]
pub struct Invocation {
    pub pixi: PathBuf,
    pub verb: String,
    pub args: Vec<OsString>,
}

impl Invocation {
    pub fn parse(arguments: impl IntoIterator<Item = OsString>) -> miette::Result<Option<Self>> {
        let mut arguments = arguments.into_iter();
        let mut prefix = Vec::new();
        let mut pixi = std::env::var_os("PIXI_SUBSET_PIXI")
            .map(PathBuf::from)
            .unwrap_or_else(|| "pixi".into());
        while let Some(arg) = arguments.next() {
            let text = arg.to_string_lossy();
            if text == "--pixi" {
                pixi = arguments
                    .next()
                    .ok_or_else(|| miette::miette!("--pixi needs a path"))?
                    .into();
            } else if let Some(path) = text.strip_prefix("--pixi=") {
                pixi = path.into();
            } else if matches!(text.as_ref(), "--help" | "-h") {
                print_help();
                return Ok(None);
            } else if text == "--version" || text == "-V" {
                println!("pixi-subset {}", env!("CARGO_PKG_VERSION"));
                return Ok(None);
            } else if WRAPPED.contains(&canonical_verb(&text))
                || MANAGEMENT.contains(&text.as_ref())
                || text == "doctor"
            {
                let verb = canonical_verb(&text).to_owned();
                prefix.extend(arguments);
                return Ok(Some(Self {
                    pixi,
                    verb,
                    args: prefix,
                }));
            } else if text.starts_with('-') {
                let needs_value = [
                    "--manifest-path",
                    "-m",
                    "--workspace",
                    "-w",
                    "--environment",
                    "-e",
                    "--config-file",
                    "--color",
                ]
                .contains(&text.as_ref());
                prefix.push(arg);
                if needs_value {
                    prefix.push(arguments.next().ok_or_else(|| {
                        miette::miette!("missing option value before subcommand")
                    })?);
                }
            } else {
                bail!("unknown subset command {text}; use `pixi subset --help`");
            }
        }
        print_help();
        Ok(None)
    }
}

pub fn print_help() {
    println!(
        "pixi-subset {}\nPersistent checkout-local package selections\n\nUsage: pixi subset [--pixi PATH] [WORKSPACE OPTIONS] <COMMAND> [ARGS]...\n\nSelection commands:\n  include <PACKAGES>... | --all\n  exclude <PACKAGES>... | --all\n  reset\n  show [--json]\n\ndoctor [--json] reports native capabilities and verification limits.

Wrapped commands: install, run, shell, shell-hook, list, tree\nNative arguments and native --help are forwarded to installed Pixi.\n--prune on materializing commands opts into removal.\n\nInstall delegates to native pixi install --only, with Rattler inventory checks.\nPixi 0.86 selective-install cache and retention limits are detected, not bypassed.\nSee docs/pixi-cli-gaps.md for remaining upstream gaps.",
        env!("CARGO_PKG_VERSION")
    );
}

#[derive(Clone, Debug)]
struct OptionSpec {
    name: String,
    value: bool,
}

#[derive(Default, Debug)]
pub struct NativeHelp {
    options: BTreeMap<String, OptionSpec>,
    text: String,
}

#[derive(Debug)]
pub struct Scan {
    pub args: Vec<OsString>,
    pub options: BTreeMap<String, Vec<OsString>>,
    pub positionals: Vec<OsString>,
    pub prune: bool,
    pub native_options: Vec<(String, Vec<OsString>)>,
    pub spans: Vec<(String, usize, usize)>,
}

impl Scan {
    pub fn has(&self, name: &str) -> bool {
        self.options.contains_key(name)
    }
    pub fn values(&self, name: &str) -> Vec<String> {
        self.options
            .get(name)
            .into_iter()
            .flatten()
            .map(|v| v.to_string_lossy().into_owned())
            .collect()
    }
    pub fn value(&self, name: &str) -> Option<String> {
        self.values(name).last().cloned()
    }
    pub fn project(&self, help: &NativeHelp, excluded: &[&str]) -> Vec<OsString> {
        self.native_options
            .iter()
            .filter(|(name, _)| help.supports(name) && !excluded.contains(&name.as_str()))
            .flat_map(|(_, tokens)| tokens.iter().cloned())
            .collect()
    }
    pub fn without(&self, excluded: &[&str]) -> Vec<OsString> {
        let mut keep = vec![true; self.args.len()];
        for (name, start, end) in &self.spans {
            if excluded.contains(&name.as_str()) {
                keep[*start..*end].fill(false);
            }
        }
        self.args
            .iter()
            .zip(keep)
            .filter(|(_, keep)| *keep)
            .map(|(arg, _)| arg.clone())
            .collect()
    }
    pub fn discovery(&self) -> Vec<OsString> {
        let mut args = Vec::new();
        for name in ["manifest-path", "workspace", "config-file", "no-config"] {
            if let Some(values) = self.options.get(name) {
                args.push(format!("--{name}").into());
                if name != "no-config" {
                    args.push(values.last().unwrap().clone());
                }
            }
        }
        args
    }
}

impl NativeHelp {
    pub fn parse(help: &str) -> miette::Result<Self> {
        let ansi = Regex::new(r"\x1b\[[0-9;]*[a-zA-Z]").into_diagnostic()?;
        let plain = ansi.replace_all(help, "");
        let pattern = Regex::new(r"(?m)^ {2,8}(?:(-[A-Za-z0-9]),?\s+)?(--[a-z][a-z0-9-]*)([^\n]*)")
            .into_diagnostic()?;
        let mut result = Self {
            text: plain.to_string(),
            ..Self::default()
        };
        for capture in pattern.captures_iter(&plain) {
            let name = capture[2].trim_start_matches("--").to_string();
            // Optional booleans use [=<BOOL>] and do not consume the next word.
            let tail = capture[3].trim_start();
            let value = tail.starts_with('<');
            let spec = OptionSpec { name, value };
            result.options.insert(capture[2].into(), spec.clone());
            if let Some(short) = capture.get(1) {
                result.options.insert(short.as_str().into(), spec);
            }
        }
        Ok(result)
    }
    pub fn allowed_values(&self, name: &str) -> Vec<String> {
        let Some(start) = self.text.find(&format!("--{name} <")) else {
            return Vec::new();
        };
        let block = &self.text[start..];
        let Some(start) = block.find("[possible values:") else {
            return Vec::new();
        };
        block[start + 17..]
            .split(']')
            .next()
            .unwrap_or_default()
            .split(',')
            .map(|s| s.trim().to_string())
            .collect()
    }
    pub fn supports(&self, name: &str) -> bool {
        self.options.contains_key(&format!("--{name}"))
    }

    pub fn scan(
        &self,
        arguments: &[OsString],
        run: bool,
        manage_prune: bool,
    ) -> miette::Result<Scan> {
        let mut result = Scan {
            args: Vec::new(),
            options: BTreeMap::new(),
            positionals: Vec::new(),
            prune: false,
            native_options: Vec::new(),
            spans: Vec::new(),
        };
        let mut index = 0;
        let mut trailing = false;
        while index < arguments.len() {
            let start = index;
            let output_start = result.args.len();
            let arg = &arguments[index];
            let text = arg.to_string_lossy();
            if trailing || text == "--" {
                result.args.push(arg.clone());
                if text != "--" || trailing {
                    result.positionals.push(arg.clone());
                }
                trailing = true;
                index += 1;
                continue;
            }
            if text == "--prune" && manage_prune {
                result.prune = true;
                index += 1;
                continue;
            }
            let (key, inline) = text
                .split_once('=')
                .map_or((text.as_ref(), None), |(key, value)| (key, Some(value)));
            let mut attached = None;
            let spec = self.options.get(key).or_else(|| {
                if key.starts_with('-')
                    && !key.starts_with("--")
                    && key.len() > 2
                    && key.as_bytes()[1].is_ascii()
                {
                    let short = &key[..2];
                    let spec = self.options.get(short)?;
                    if spec.value {
                        attached = Some(&key[2..]);
                    }
                    Some(spec)
                } else {
                    None
                }
            });
            result.args.push(arg.clone());
            if let Some(spec) = spec {
                // Values come from the original OS string: routing paths may be
                // non-Unicode, and native arguments are preserved byte-for-byte.
                let value = if inline.is_some() {
                    let separator = arg
                        .as_encoded_bytes()
                        .iter()
                        .position(|b| *b == b'=')
                        .expect("an inline value follows '='");
                    strip_prefix(arg, separator + 1)
                } else if attached.is_some() {
                    strip_prefix(arg, 2)
                } else if spec.value {
                    index += 1;
                    if let Some(value) = arguments.get(index) {
                        result.args.push(value.clone());
                        value.clone()
                    } else {
                        OsString::new()
                    }
                } else {
                    OsString::new()
                };
                result
                    .spans
                    .push((spec.name.clone(), output_start, result.args.len()));
                result.native_options.push((
                    spec.name.clone(),
                    arguments[start..=index.min(arguments.len() - 1)].to_vec(),
                ));
                result
                    .options
                    .entry(spec.name.clone())
                    .or_default()
                    .push(value);
            } else if text.starts_with("--") {
                result
                    .options
                    .entry(key.trim_start_matches("--").into())
                    .or_default()
                    .push(inline.unwrap_or("").into());
            } else if !text.starts_with('-') || text == "-" {
                result.positionals.push(arg.clone());
                trailing = run;
            }
            index += 1;
        }
        Ok(result)
    }
}

fn strip_prefix(value: &OsString, length: usize) -> OsString {
    // Option prefixes are ASCII; preserve native path bytes/code units.
    #[cfg(unix)]
    {
        use std::os::unix::ffi::{OsStrExt, OsStringExt};
        OsString::from_vec(value.as_os_str().as_bytes()[length..].to_vec())
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::{OsStrExt, OsStringExt};
        OsString::from_wide(
            &value
                .as_os_str()
                .encode_wide()
                .skip(length)
                .collect::<Vec<_>>(),
        )
    }
}

fn canonical_verb(name: &str) -> &str {
    match name {
        "i" => "install",
        "r" => "run",
        "s" => "shell",
        "ls" => "list",
        "t" => "tree",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn forward_unknown_options_and_command_boundary() {
        let help = NativeHelp::parse(
            "  -e, --environment <ENV>\n      --future-option <VALUE>\n      --offline[=<BOOL>]\n",
        )
        .unwrap();
        let args: Vec<_> = [
            "--future-option",
            "two words",
            "-edev",
            "--offline=false",
            "--prune",
            "echo",
            "--prune",
            "--new-flag",
        ]
        .into_iter()
        .map(OsString::from)
        .collect();
        let scan = help.scan(&args, true, true).unwrap();
        assert!(scan.prune);
        assert_eq!(
            scan.options.get("environment").and_then(|v| v.last()),
            Some(&OsString::from("dev"))
        );
        assert_eq!(scan.positionals, ["echo", "--prune", "--new-flag"]);
        assert_eq!(
            scan.args,
            [
                "--future-option",
                "two words",
                "-edev",
                "--offline=false",
                "echo",
                "--prune",
                "--new-flag"
            ]
            .map(OsString::from)
        );
    }
    #[cfg(unix)]
    #[test]
    fn preserves_non_unicode_option_values() {
        use std::os::unix::ffi::OsStringExt;
        let help = NativeHelp::parse("      --config-file <PATH>\n").unwrap();
        let argument = OsString::from_vec(b"--config-file=/tmp/\xff.toml".to_vec());
        let scan = help
            .scan(std::slice::from_ref(&argument), false, false)
            .unwrap();
        assert_eq!(scan.args, [argument]);
        assert_eq!(
            scan.discovery(),
            [
                OsString::from("--config-file"),
                OsString::from_vec(b"/tmp/\xff.toml".to_vec())
            ]
        );
    }

    #[test]
    fn non_materializing_options_are_never_consumed() {
        let scan = NativeHelp::default()
            .scan(&["--prune".into()], false, false)
            .unwrap();
        assert_eq!(scan.args, ["--prune"]);
        assert!(!scan.prune);
    }

    #[test]
    fn explicit_boundary_is_preserved() {
        let scan = NativeHelp::default()
            .scan(&["--".into(), "--prune".into()], true, true)
            .unwrap();
        assert!(!scan.prune);
        assert_eq!(scan.args, ["--", "--prune"]);
    }
}
