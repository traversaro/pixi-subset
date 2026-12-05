# Remaining native Pixi CLI gaps

Installation stays with the installed `pixi install --only`. Published Rattler
crates read the lockfile, traverse Conda dependencies and inspect prefix records;
Python distribution metadata is read without executing Python. Source and PyPI
packages are not categorically rejected: native Pixi owns their builds and
installation, while its public tree JSON supplies marker-aware PyPI edges.

This path now supports fresh subsets, selection listing, dependency trees,
empty additive selections and static cross-environment tasks on Pixi 0.86. It no
longer requires the previously proposed --subset-file / list --installed options.
The remaining gaps below are checked rather than emulated with private APIs.

## Required upstream fixes or controls

| Gap | Current wrapper behavior | Upstream improvement |
| --- | --- | --- |
| Changed --only can return success without installing new roots | Verify required installed metadata; stop run/shell if incomplete | Selection-aware installation fingerprints/revalidation; a public reliable force-revalidation control could be a workaround |
| Installed packages absent from the lock can be removed | Refuse installation before changing the prefix | An additive retention control such as **proposed** --no-prune, covering Conda and Python distributions outside the lock |
| --only retains other locked packages rather than pruning | --prune fails if native install does not advertise it | A native exact-pruning control such as **proposed** --prune, preserving unmanaged files |
| No native empty-root representation | Empty additive install is a no-op; empty pruning is rejected | An explicit empty roots argument/file representation for native pruning |
| Native info exports roots for its selected platform | Require a saved selection when targeting another platform | Target-specific declared-root export from info --json |
| Task list is not an authoritative resolved execution plan | Plan static task dependencies; reject ambiguous/default-environment/templated/explicit-platform cases | A read-only resolved task-plan JSON API, including each reached environment/platform |

The proposed --no-prune / --prune names are **not available in Pixi 0.86**.
The wrapper checks installed capabilities instead of assuming a future version
implements a particular behavior. Their presence alone is not behavioral proof.

## Executable reproduction

```sh
pixi run probe-pixi
# or choose an executable:
python tests/pixi_cli_probe.py /path/to/pixi
```

The probe uses tiny local archives and temporary workspaces, frozen installation,
and no existing user prefix. [pixi-0.86-probe.json](pixi-0.86-probe.json) records
observations from Pixi 0.86.0 on Linux. It reports observations, not assertions that
upstream bugs must persist on newer versions.

### Changed selection revalidation

For planner -> math and perception -> math in a fresh prefix:

```sh
pixi install --frozen --only planner
pixi install --frozen --only perception
```

Both return success. Actual inventory after the second invocation is still
math, planner; perception is missing. The subset wrapper compares required
installed records and reports this error before starting a command/shell. A
subsequent ordinary full install can encounter the same cached full-lock
fingerprint; it must not be presented as a reliable repair of this bug.

### Retention outside the resolution

Install an environment containing outsider, remove outsider from its manifest
and lock, then run install --frozen --only planner. Native Pixi removes outsider.
Other locked packages outside the --only closure remain installed. Thus --only
neither guarantees unconditional retention nor implements exact pruning. --skip
cannot protect arbitrary inventory-only packages absent from the resolution.

The wrapper checks both Conda records and independently installed Python metadata
before installation. Unexpected loss/change of retained inventory is also checked
after installation. No rollback or private metadata/cache invalidation is used.
Do not concurrently synchronize the same prefix with other Pixi processes: the
read-only preflight and native installer do not form one shared transaction.

### Empty roots and inventory

install --only without a value is a CLI error (exit 2). Omitting --only installs
the full environment. The wrapper never substitutes the latter for empty roots.
An empty additive selection is safe without an installer call; empty pruning
still needs upstream support.

With only planner/math installed, list --json --no-install --frozen reports the
full lock's graphics/gui/math/perception/planner. subset list intentionally
shows the selected closure from the lock rather than the installed prefix, so it
filters this native output by the selection and needs no installed-only mode.

## Source and Python verification

Source builds and PyPI installation are always delegated to Pixi. The wrapper
checks the metadata available to it; it does not implement a second build system,
wheel installer or marker evaluator. Native tree JSON evaluates PyPI markers and
extras. Rattler runtime traversal leaves the full lock and source build/host data
unchanged.

Binary archive version/build/hash metadata can be checked against the lock.
Versioned Python distributions are checked by PEP 440 version equality. Partial
source records and unversioned local Python sources only permit a presence check;
source freshness and native build-cache behavior cannot be independently proved
from those records. These limitations are reported by doctor and documented in
[CLI compatibility](cli-compatibility.md).
