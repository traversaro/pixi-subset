# CLI compatibility

The installed Pixi executable owns installation, source builds, Python package
installation, activation and command execution. Only released rattler_lock,
rattler_conda_types and pep440_rs crates are linked for read-only planning and
inventory checks. No Pixi Git dependencies, private prefix metadata manipulation,
lockfile rewriting, shadow workspace or independent installer is used.

## Delegation

Native --help is forwarded verbatim. Required option arity comes from installed
help, not a compiled Pixi schema. Original OsString arguments are retained,
including new native options, repeated options, short spellings and the run
command boundary. Canonical verbs and i/r/s/ls/t aliases are accepted. --pixi
belongs before the verb. Put native options after the verb.

Install delegates the original arguments after replacing workspace/environment
routing and --only roots. Temporary --only must be inside the saved closure;
--skip and --skip-with-deps remain native options and are reflected in expected
inventory. Repeated environments and --all are materialized individually.

Run validates arguments/task resolution with a native dry run and installation
disabled before materialization. Common configuration/install options are
projected onto install using its live help. Run/shell/shell-hook execute with
native installation disabled after all reached prefixes pass verification.
The state lock is released before child processes. Native stdout/stderr and
failure status propagate; Unix signals use conventional 128+signal exit codes.

No-install/as-is/dry-run and script modes retain their documented bypass behavior.
Scripts own their environment and lock policy. Frozen is the default for workspace
calls. Explicit locked/frozen flags and native lock-policy environment variables
are respected. --locked checks the full workspace before use, not a narrowed lock.

## Read-only Rattler operations

Workspace roots, prefixes and selected platforms come from pixi info --json.
Rattler reads the complete lock, takes environment/platform runtime references,
and traverses Conda MatchSpec dependencies without solving. Source build/host
records remain untouched for native Pixi to consume. PyPI edges come from native
marker/extras-aware tree JSON; a selected PyPI package also requires the locked
Python interpreter and its Conda dependency closure.

List and tree install and verify the selection first, as native list/tree
update the environment, unless --no-install/--as-is/PIXI_NO_INSTALL is given.
List shows the selected packages and their dependency closure. Entries come from native `list --json --no-install`, i.e.
locked metadata, filtered to the closure computed from the lock; `--explicit`
keeps only selected packages. Inventory outside the selection is not listed.
Text is tab-separated, not Pixi's aligned/colorized table. Native field names
are read from help; new display semantics may require renderer changes even
though execution arguments are not restricted to a pinned schema.

Tree queries native JSON and restricts it to the saved closure, including inverted
ancestors. JSON retains native node metadata. Explicit target defaults need an
explicit selection if info's roots describe a different selected platform.
Switching a populated prefix to a different platform is refused because native
Pixi can replace that prefix and discard unmanaged files.

## Verification boundaries

- Binary Conda packages: installed version, build, build number, and available
  locked SHA256/MD5 metadata must agree.
- Source Conda packages: installed presence is required; full locked records also
  compare version/build. Partial source records have no version to compare.
- PyPI distributions: installed presence and any locked version are checked using
  PEP 440 equality. Unversioned local-source records can only be checked for
  presence. Artifact hashes and rebuild/source freshness remain native Pixi's job.
- Previously installed packages outside the requested closure must remain at their
  previous versions/builds unless pruning was explicitly requested.

A successful native install exit code is insufficient. Failed verification stops
run/shell before starting the user command. It does not roll back native changes,
repair fingerprints or claim to fix a native installer bug. Installation is
refused up front when external inventory could be lost and no native retention
control exists. Empty additive selections make no install call.

Task planning uses native task-list JSON. Simple cross-environment dependencies
are supported. Ambiguous feature definitions, unresolved default environments,
templated dependencies and explicit-platform task plans need an authoritative
native resolved-plan export; they fail before materialization. Use an executable
or prepare the environments explicitly where appropriate.

See [the CLI gap report](pixi-cli-gaps.md) and `pixi subset doctor`. Capability
names in help alone do not prove behavioral correctness. Tests using source/PyPI
fixtures and a mock installer verify planning, delegation and postconditions;
they are not claims of live backend builds or wheel installations.
