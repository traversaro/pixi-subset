# Contributor and agent guidance

README.md is deliberately minimal: what the tool does, install, a short usage
example, the manifest default and the license. Everything else (detailed
behavior, limitations, architecture, maintenance) belongs here or in docs/.

## Architecture

- Project-owned code is Copyright (c) 2026 Generative Bionics S.R.L., BSD-3-Clause.
  Preserve notices in LICENSE and THIRD_PARTY_NOTICES.md.
- Use Rust, clap for extension selection commands, and miette diagnostics.
- NO Pixi Git/internal Rust dependencies. Released rattler_lock,
  rattler_conda_types and pep440_rs are permitted for read-only lock traversal,
  Conda inventory, MatchSpec parsing and version checks.
- The user explicitly chose **external pixi install --only** for installation,
  retaining checks for native limitations. Do not introduce a Rattler/uv installer,
  rewrite the workspace manifest/lock, create a shadow workspace, or invalidate
  private Pixi prefix/fingerprint metadata to work around bugs.
- src/cli.rs retains raw OsStrings and queries live help for option arity, not a
  pinned native schema. Preserve unknown/new flags and the run command boundary.
- src/pixi.rs invokes Pixi and discovers workspace metadata via info --json.
  src/locked.rs reads runtime graphs and Conda inventory. distributions.rs reads
  dist-info/egg-info metadata without executing Python or .pth files.
- src/state.rs owns the local override file and workspace defaults read from the
  manifest's `[tool.pixi-subset]` table.
- operations.rs plans per-environment selections, preflights retention, invokes
  external install --only (`install`), verifies (`locked::verify`,
  `check_retained`, `check_pruned`) before run/shell. views.rs implements actual
  selected-closure list and graph views using Rattler/native JSON.
- PyPI marker/extras edges come from native tree --json --no-install --frozen;
  do not reimplement Pixi marker interpretation. Retain the Python interpreter's
  own Conda closure. Source runtime edges come from Rattler lock records; source
  build/host package pools remain untouched for native Pixi.
- Source/PyPI packages must not be categorically rejected. Verify what metadata
  permits: binary Conda version/build/build-number/available hashes, source full
  record version/build or partial presence, PyPI version or unversioned presence.
  Build freshness and artifact verification stay with Pixi; never overclaim them.

## User-facing behavior

### Commands

| Command | Purpose |
| --- | --- |
| `include <PACKAGES>...` / `include --all` | Include named packages or select all currently declared packages. |
| `exclude <PACKAGES>...` / `exclude --all` | Remove packages from the selection (names not selected are warned about) or select nothing. |
| `reset` | Restore the workspace-defined default selection. |
| `show [--json]` | Display explicitly selected packages; notes on stderr when a local override differs from the default. |
| `install [--prune]` | Delegate selective installation and verify its result. |
| `run <COMMAND>...` | Prepare reached environments, verify, then run with native installation disabled. |
| `shell` / `shell-hook` | Prepare and verify the subset, then delegate activation. |
| `list [OPTIONS] [REGEX]` | List the selected packages and their dependencies from the lockfile, installed or not (`--explicit`: selected packages only). |
| `tree [OPTIONS] [REGEX]` | Display the selected dependency graph, including inverted/JSON views. |
| `doctor [--json]` | Explain available native controls and remaining limitations. |

- Selection commands do not install packages, solve dependencies or modify the
  manifest/lockfile. Installation covers the selected packages and their whole
  dependency closure: if `planner` and `perception` both require `math`, `show`
  lists only the two, `install` also installs `math`. Excluding `planner` leaves
  `math` installed when `perception` still needs it.
- Workspace/environment routing: `-m/--manifest-path`, `-w/--workspace`,
  `-e/--environment`. Without `-e`, environment choice mirrors native Pixi
  (`EnvironmentName::from_arg_or_env_var`): PIXI_ENVIRONMENT_NAME is used only
  when PIXI_IN_SHELL is set and PIXI_WORKSPACE_ROOT (else PIXI_PROJECT_ROOT), if
  set, is this workspace's root; otherwise `default`. Native `install` without
  `-e` always uses `default` and ignores the activated environment. Selection
  commands follow the run/shell rule.
- `--pixi PATH` (before the subcommand) or PIXI_SUBSET_PIXI chooses the native
  executable. Native options go after the wrapped subcommand. Native help comes
  from the installed executable. Arguments after a run command are preserved,
  including an argument literally named `--prune`.
- Temporary `--only` selections must be within the saved selection's closure.
  Repeated `-e` and install's `--all` use each environment's own selection.
- `--no-install`, `--as-is`, `run --dry-run` and bare `run` bypass
  materialization. `--prune` conflicts with non-installing calls. Scripts
  (`--script`) are forwarded unchanged.
- Lock usage matches the native verb: by default an outdated lockfile is
  re-solved after a manifest change, even if that changes packages outside the
  selection; `--locked`/PIXI_LOCKED fail on an outdated lockfile; `--frozen`,
  PIXI_FROZEN and `--as-is` use it as is. Before reading pixi.lock the wrapper
  runs `operations::sync_lock`, a native `pixi list --json` that makes the same
  `update_lock_file` call as install/run/shell/list/tree (`pixi lock` would also
  upgrade the lockfile format, which those verbs do not). The wrapper's own
  later native calls then use `--frozen` (`lock_policy`) to avoid re-checks.
  Non-installing run/shell/shell-hook calls are forwarded with native lock
  usage untouched.
- Boolean environment flags (PIXI_NO_INSTALL, PIXI_FROZEN, PIXI_LOCKED) are clap
  SetTrue flags without a custom parser in Pixi, so clap 4.6 accepts exactly
  `true` or `false` and native Pixi rejects other values. The wrapper treats only
  `true` as set. `--locked` with `--frozen` (flag or variable) is not an error
  natively: locked wins, so the wrapper forwards both.
- `list` and `tree` never install, matching native Pixi. Checked in the Pixi
  v0.86.0 source: crates/pixi_cli/src/tree.rs and
  crates/pixi_api/src/workspace/list/mod.rs only call
  `Workspace::update_lock_file`, never a prefix-update routine. That returns
  early when the lock is up to date or the usage is frozen; `--no-install` only
  matters while re-solving PyPI dependencies, which may instantiate the conda
  prefix. Like native list/tree, the wrapper's lockfile update forwards the
  user's `--no-install`. Re-check the source rather than the docs if native
  behavior changes.
- `list` shows the selected closure, not the prefix: entries come from native
  `list --json --no-install` (locked metadata) filtered to the closure, so it
  works before installation and never shows inventory outside the selection.
  `is_explicit` means "selected". Output is tab-separated or JSON.

Example invocations that must keep working:

```sh
pixi subset install -e default -e dev
pixi subset install --only planner --skip optional-package
pixi subset run --no-install --clean-env python my_script.py
pixi subset shell-hook --shell bash --no-completions
pixi subset list --fields name,version --sort-by kind '^python'
pixi subset tree --invert --json math
```

### Installing and running the tool

- Rust 1.100 or newer via the supplied Pixi environment (no `rust-version` is
  declared in Cargo.toml yet; determine the real MSRV before adding one).
- `pixi run install-as NAME [--dest DIR]` / `pixi run install-debug-as NAME`.
  Default destination is `$PIXI_HOME/bin`, else `~/.pixi/bin`. A binary named
  `pixi-subset` on PATH enables `pixi subset`.

### Workspace defaults

- Defaults live in the workspace manifest as `[tool.pixi-subset]`, mapping each
  environment name to a package list (`default = ["a", "b"]`). The same table
  name is used at top level in pyproject.toml manifests.
- Pixi accepts TOML 1.1 manifests that the `toml` crate may not parse. A parse
  failure is only an error when the text mentions `pixi-subset`; otherwise there
  are no defaults. smoke.py checks that real Pixi accepts the `[tool]` table.
- A legacy `pixi-subset.toml` beside the manifest is an error that asks the user
  to move it; it is never read silently.
- Without a configured default, all packages declared for the environment are
  selected. Overrides are saved per environment in `.pixi/subset.toml`.

### Current limitations (Pixi 0.86 baseline)

- Changing `--only` can return success without installing the new selection.
  Verification stops before the command/shell starts; the error tells the user
  to run `pixi clean -e ENV` then `pixi subset install -e ENV` (fresh prefixes
  work). Do not repair this with private metadata.
- Packages absent from the current lock can be removed by native installation.
  The wrapper refuses such calls before installation unless native retention
  controls exist, and the error suggests the same fresh-prefix recovery.
- `--prune` requires a native pruning option. Pixi 0.86 lacks it, so pruning is
  rejected; the wrapper never deletes files itself.
- Ordinary `pixi install/run/shell` keep full-environment semantics. Avoid
  simultaneous ordinary Pixi and subset operations on the same prefix.
- Run `pixi subset doctor [--json]` to inspect native capabilities. See
  docs/pixi-cli-gaps.md and docs/cli-compatibility.md for exact observations and
  verification limits. Candidate follow-up: probe whether `pixi reinstall` is a
  reliable recovery for the changed-`--only` bug.

### Native behavior checked against Pixi v0.86.0 source

Re-check these against Pixi's source, not its docs, when changing behavior or
the Pixi baseline.

- `install` (pixi_cli/src/install.rs, pixi_core lock_file/install_subset.rs):
  `--only` targets are BFS roots; `--skip` passes through, `--skip-with-deps`
  stops traversal (same as `locked::Graph::closure`). Native PyPI edges use all
  `requires_dist` names without marker evaluation, so native may install a
  superset of the wrapper's marker-aware closure (verification still holds).
  When PyPI packages are selected, native adds conda `python` but not python's
  dependencies, so the wrapper passes `python` as an extra `--only` root.
- `run` (pixi_api workspace/run): bare `run` lists tasks without installing;
  `--dry-run` never installs. Native installs lazily per executable task, skips
  aliases and tasks whose cache allows skipping. The wrapper installs reached
  environments up front (so verification precedes any task) but, like native,
  not environments only reached through aliases. A task in `default` that is
  defined differently in another runnable environment is ambiguous natively
  (interactive choice); the wrapper fails asking for `--environment`.
- `shell`/`shell-hook`: install via `get_update_lock_file_and_prefix` unless
  `--no-install`/`--as-is` (`--as-is` = `--no-install --frozen`).
- `list`/`tree`: never install (see the list bullet above).

## State and installation invariants

- Selection changes only affect .pixi/subset.toml. Defaults come from
  `[tool.pixi-subset]` in the discovered manifest. State is per checkout and
  named environment.
- Missing override means defaults or declared roots from native info. Explicit []
  means empty. include --all is a snapshot. Removed roots remain visible and can
  be excluded/reset; never silently drop them.
- Never solve in the wrapper. Native Pixi updates or checks the lockfile
  (`sync_lock`) exactly as the wrapped verb would, then the wrapper reads the
  full lock. Temporary --only roots must stay within the saved selection
  closure. Skip filters stay native.
- All operations use the ordinary prefix, including detached-prefix config.
  Empty additive selections make no install call. Do not treat omitted --only as
  empty: native omission installs everything.
- Default retention includes Conda and Python inventory absent from the lock.
  Refuse native installation up front when that inventory could be removed and
  native --no-prune is absent. Also check unchanged retained versions afterward.
- --prune requires a native pruning option, absent in 0.86. Empty pruning needs
  an explicit native empty-root control. Never remove prefix files ourselves.
- A native success exit code does not establish materialization. Verify required
  records and stop before run/shell on missing/wrong versions. Detect native
  changed --only cache failures; do not repair private metadata or claim rollback.
  Every refusal or verification failure should name a native recovery command.
- Native argument forwarding must not silently drop unknown install arguments.
  Run uses a native no-install dry run before installation to validate arguments
  and task resolution. Release the state lock before children/interactivity.
- Plan static task dependencies across named environments via native task JSON;
  ambiguous/default-environment/templated/explicit-platform plans require a native
  resolved-plan export and must fail before installation. --skip-deps does not
  bypass root task environment checks. --executable bypasses task lookup.
- Avoid concurrent ordinary Pixi/subset operations: preflight inventory and the
  native installer do not share one transaction. Refuse populated-prefix platform
  switches that could let native Pixi replace unmanaged files.
- Scripts have independent environments/lock policy and bypass workspace subset
  management. No-install/as-is/dry-run bypass materialization, not verification
  claims that a subset was previously installed. Preserve stdout/stderr/exit codes.

## Verification

```sh
pixi run fmt
pixi run lint
pixi run test
pixi run build-debug
pixi run test-scripts
pixi run smoke
pixi run audit-options
pixi run probe-pixi
```

Build-debug precedes Python integration tests. smoke.py uses real native Pixi
and tiny offline archives for fresh selective installation, selection listing,
retention, task environments, empty selections, manifest defaults and guards
against the 0.86 cache bug. It also checks native source/PyPI graph JSON and
marker filtering. Its hand-written fixture lockfiles cannot be re-solved, so
those scenarios run with PIXI_FROZEN=true; solvable_workspace (a local channel
with repodata.json and no lockfile) covers the default lockfile update, a
manifest change and --locked.

Mock tests cover raw forwarding, native failures and source/PyPI delegation.
Metadata/postcondition fixtures are not claims of live backend builds or wheel
installation. Keep those validation scopes explicit. probe-pixi reports native
observations instead of requiring bugs to persist on later releases; CI also
runs it non-blocking against the latest Pixi release.

No pinned CLI option inventory is maintained: audit compares installed native
help with delegated help. New display semantics may require local renderer work.
Keep docs/pixi-cli-gaps.md, doctor, README and this file consistent with actual
behavior.

Known performance cost: one `subset run` can start up to about eight Pixi
processes (help, info, dry run, task list, tree, install, run). Install reuses
the already fetched install help; further caching (for example parsed help keyed
by executable and version) is a possible improvement.

## Toolchain and publishing

- Manifest constraints use lower bounds; Cargo.lock/pixi.lock record exact versions.
  Rust/Python/pkgconf come from the cached Pixi environment; no separate rustup or
  setup-python in CI. Read-only Rattler crates do not need a native installer TLS
  stack or an explicit C compiler.
- install-as/install-debug-as build first and use scripts/install.py. Respect
  Cargo target variables, PIXI_HOME and --dest. Resolve executables using
  shutil.which and resolve home defaults lazily for Windows test environments.
- Existing authorization to update traversaro/pixi-subset:first persists. Do not
  force-push or overwrite unrelated remote changes. No upstream issue/comment
  publication without explicit authorization.
