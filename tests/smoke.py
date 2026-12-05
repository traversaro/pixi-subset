#!/usr/bin/env python3
# Copyright (c) 2026 Generative Bionics S.R.L.
# SPDX-License-Identifier: BSD-3-Clause
"""Real-Pixi selective install, Rattler inventory/graph and native limitation guards."""
import json
from pathlib import Path
import shutil
import subprocess
import sys
import os
from conda_fixture import installed, workspace, solvable_workspace, source_graph, pypi_graph


def executable(value):
    found = shutil.which(value)
    if found is None:
        raise SystemExit(f'executable not found: {value}')
    return str(Path(found).resolve())

binary, pixi = map(executable, sys.argv[1:3])
# The hand-written fixture lockfiles reference archives outside any channel, so
# native Pixi cannot re-solve them: run those scenarios frozen. The default
# (lockfile-updating) path is covered by solvable_workspace below.
FROZEN = {**os.environ, 'PIXI_FROZEN': 'true'}
UNFROZEN = {k: v for k, v in os.environ.items() if k not in ('PIXI_FROZEN', 'PIXI_LOCKED')}

with workspace() as graph:
    def call(*args, expected=0):
        result = subprocess.run([binary, '--pixi', pixi, '-m', str(graph.manifest), *args], text=True, capture_output=True, env=FROZEN)
        assert result.returncode == expected, (args, result.stdout, result.stderr)
        assert (graph.manifest.read_bytes(), graph.lockfile.read_bytes()) == graph.before, 'workspace files changed'
        return result
    call('exclude', '--all')
    call('include', 'planner')
    assert installed(graph.root) == []
    # list shows the selection and its dependencies before anything is installed.
    assert {p['name'] for p in json.loads(call('list', '--json').stdout)} == {'math', 'planner'}
    assert [p['name'] for p in json.loads(call('list', '--json', '--explicit').stdout)] == ['planner']
    call('install', '--definitely-not-a-pixi-option', expected=2)
    call('run', '--definitely-not-a-pixi-option', 'echo', 'unused', expected=2)
    assert installed(graph.root) == [], 'invalid native arguments installed packages'
    call('install', '--')
    assert installed(graph.root) == ['math', 'planner']
    assert {p['name'] for p in json.loads(call('list', '--json').stdout)} == {'math', 'planner'}
    assert call('list', '--fields', 'name,version', '^planner$').stdout.strip() == 'planner\t1.0'
    assert [n['name'] for n in json.loads(call('tree', '--json').stdout)] == ['planner']
    reverse = json.loads(call('tree', '--json', '--invert', '^math$').stdout)
    assert {n['name'] for n in reverse[0]['required_by']} == {'planner'}
    assert 'subset-task' in call('run', 'hello').stdout
    call('shell-hook', '--shell', 'bash')
    call('include', 'perception')
    # Native 0.86 can report success without installing an expanded selection.
    # A wrapper must either prove success or stop before running the user command.
    result = subprocess.run([binary, '--pixi', pixi, '-m', str(graph.manifest), 'run', 'echo', 'SHOULD_ONLY_RUN_AFTER_VERIFICATION'], text=True, capture_output=True, env=FROZEN)
    if 'perception' not in installed(graph.root):
        assert result.returncode != 0 and 'returned success' in result.stderr, result.stderr
        assert 'SHOULD_ONLY_RUN_AFTER_VERIFICATION' not in result.stdout
        print('Native --only revalidation failure was detected before command execution')
    else:
        assert result.returncode == 0 and 'SHOULD_ONLY_RUN_AFTER_VERIFICATION' in result.stdout
with workspace() as graph:
    # Use a fresh prefix: Pixi 0.86 may cache the full lock fingerprint even
    # after a partial installation, which is exactly the bug guarded above.
    call('exclude', '--all'); call('include', 'planner')
    native = subprocess.run([pixi, 'install', '--frozen', '-m', str(graph.manifest)], text=True, capture_output=True)
    assert native.returncode == 0, native.stderr
    call('exclude', 'perception')
    call('install')
    assert set(installed(graph.root)) == set(graph.graph), 'default installation pruned locked inventory'
    unmanaged = graph.root / '.pixi/envs/default/unmanaged.txt'
    unmanaged.write_text('keep')
    prune_help = subprocess.check_output([pixi, 'install', '--help'], text=True)
    if '--prune' not in prune_help:
        error = call('install', '--prune', expected=1)
        assert '--prune' in error.stderr and unmanaged.read_text() == 'keep'
    # Each reached task environment must be prepared from its own selection.
    call('exclude', '-e', 'other', '--all')
    call('include', '-e', 'other', 'planner')
    assert 'subset-task' in call('run', 'cross').stdout
    assert {p['name'] for p in json.loads(call('list', '-e', 'other', '--json').stdout)} == {'planner', 'math'}
    call('install', '-e', 'default', '-e', 'other', '--only', 'planner')
    call('exclude', '--all')
    before = installed(graph.root)
    call('install')
    assert installed(graph.root) == before, 'empty additive selection changed inventory'
    assert json.loads(call('tree', '--json').stdout) == []
    subprocess.run([binary, '--pixi', pixi, 'doctor', '--json'], capture_output=True, check=True)

with workspace() as graph:
    # Installing a package absent from the current lock cannot be protected by --only.
    graph.manifest.write_text(graph.manifest.read_text().replace('[dependencies]', '[dependencies]\noutsider = "*"'))
    graph.lock['packages'].append(graph.outsider)
    graph.lock['environments']['default']['packages'][graph.platform].append({'conda': graph.outsider['conda']})
    graph.lockfile.write_text(json.dumps(graph.lock))
    native = subprocess.run([pixi, 'install', '--frozen', '-m', str(graph.manifest)], text=True, capture_output=True)
    assert native.returncode == 0, native.stderr
    graph.manifest.write_bytes(graph.before[0]); graph.lockfile.write_bytes(graph.before[1])
    call('exclude', '--all'); call('include', 'planner')
    before = installed(graph.root)
    if '--no-prune' not in subprocess.check_output([pixi, 'install', '--help'], text=True):
        blocked = call('install', expected=1)
        assert 'absent from the lock' in blocked.stderr
        assert installed(graph.root) == before
    # Inventory outside the selected closure is not listed.
    assert {p['name'] for p in json.loads(call('list', '--json').stdout)} == {'math', 'planner'}

with workspace() as graph:
    # Prefix inspection must not import Python modules or execute .pth files.
    site = graph.root / '.pixi/envs/default/lib/python3.14/site-packages'
    dist = site / 'extra_pkg-1.0.dist-info'
    dist.mkdir(parents=True)
    (dist / 'METADATA').write_text('Name: Extra_Pkg\nVersion: 1.0\n')
    (site / 'poison.pth').write_text('raise RuntimeError("never execute")')
    listed = {p['name'] for p in json.loads(call('list', '--json').stdout)}
    assert 'extra-pkg' not in listed and 'planner' in listed
    call('exclude', '--all'); call('include', 'planner')
    blocked = call('install', expected=1)
    assert 'Python distributions absent from' in blocked.stderr
    assert (dist / 'METADATA').is_file()

with workspace() as graph:
    # Real Pixi must accept workspace defaults in the manifest's [tool] table.
    graph.manifest.write_text(graph.manifest.read_text() + '\n[tool.pixi-subset]\ndefault = ["planner"]\n')
    graph.before = (graph.manifest.read_bytes(), graph.lockfile.read_bytes())
    assert json.loads(call('show', '--json').stdout) == ['planner']
    call('install')
    assert installed(graph.root) == ['math', 'planner']

with workspace() as graph:
    source_graph(graph)
    call('exclude', '--all'); call('include', 'planner')
    tree = json.loads(call('tree', '--json').stdout)
    assert tree[0]['name'] == 'planner'
    assert tree[0]['dependencies'][0]['name'] == 'math'

with workspace() as graph:
    pypi_graph(graph)
    call('exclude', '--all'); call('include', 'demo')
    tree = json.loads(call('tree', '--json').stdout)
    assert tree[0]['name'] == 'demo'
    assert {node['name'] for node in tree[0]['dependencies']} == {'active'}

with solvable_workspace() as ws:
    # Without --frozen, wrapped verbs update the lockfile like native Pixi.
    def solve(*args):
        return subprocess.run([binary, '--pixi', pixi, '-m', str(ws.manifest), *args],
                              text=True, capture_output=True, env=UNFROZEN)
    for args in (('exclude', '--all'), ('include', 'planner'), ('install',)):
        result = solve(*args)
        assert result.returncode == 0, (args, result.stdout, result.stderr)
    assert ws.lockfile.is_file(), 'install did not create the lockfile'
    assert installed(ws.root) == ['math', 'planner']
    # A manifest change is re-solved, even beyond the selection.
    ws.manifest.write_text(ws.manifest.read_text() + 'gui = "*"\n')
    locked = solve('install', '--locked')
    assert locked.returncode != 0, 'install --locked accepted an outdated lockfile'
    assert 'gui' not in ws.lockfile.read_text()
    assert solve('include', 'gui').returncode == 0
    listed = solve('list', '--json', '--no-install')
    assert listed.returncode == 0, listed.stderr
    assert {p['name'] for p in json.loads(listed.stdout)} == {'planner', 'math', 'gui', 'graphics'}
    assert 'gui' in ws.lockfile.read_text(), 'list did not update the lockfile'
    assert installed(ws.root) == ['math', 'planner'], 'list --no-install changed the environment'

print('Real Pixi --only installation, inventory/graph views and retention/cache guards passed')
