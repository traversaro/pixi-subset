# Copyright (c) 2026 Generative Bionics S.R.L.
# SPDX-License-Identifier: BSD-3-Clause
"""Tiny offline conda graph, shared by integration tests and native CLI probes."""
from contextlib import contextmanager
import hashlib
import io
import json
import os
from pathlib import Path
import sys
import tarfile
import tempfile
from types import SimpleNamespace

@contextmanager
def workspace():
    with tempfile.TemporaryDirectory(prefix="pixi-subset-test-") as directory:
        root = Path(directory)
        channel = root / "channel" / "noarch"
        channel.mkdir(parents=True)
        graph = {"planner": ["math"], "perception": ["math"], "math": [], "gui": ["graphics"], "graphics": []}
        records = []
        for name, deps in {**graph, "outsider": []}.items():
            archive = channel / f"{name}-1.0-0.tar.bz2"
            payload_path = f"share/subset-test/{name}.txt"
            index = dict(name=name, version="1.0", build="0", build_number=0,
                         subdir="noarch", noarch="generic", depends=deps)
            files = {"info/index.json": json.dumps(index).encode(),
                     "info/files": (payload_path + "\n").encode(),
                     payload_path: name.encode()}
            with tarfile.open(archive, "w:bz2") as package:
                for path, data in files.items():
                    entry = tarfile.TarInfo(path)
                    entry.size = len(data)
                    entry.mode = 0o644
                    package.addfile(entry, io.BytesIO(data))
            records.append(dict(conda=archive.as_uri(), name=name, version="1.0", build="0",
                                build_number=0, subdir="noarch", noarch="generic", depends=deps,
                                sha256=hashlib.sha256(archive.read_bytes()).hexdigest()))
        outsider = records.pop()
        platform = "win-64" if os.name == "nt" else ("osx-arm64" if sys.platform == "darwin" and os.uname().machine == "arm64" else "osx-64" if sys.platform == "darwin" else "linux-64")
        manifest = root / "pixi.toml"
        manifest.write_text(f'''[workspace]
    name = "subset-integration"
    channels = []
    platforms = ["{platform}"]
    [dependencies]
    planner = "*"
    perception = "*"
    gui = "*"
    [environments]
    other = []
    [tasks]
    hello = "echo subset-task"
    cross = {{ depends-on = [{{ task = "hello", environment = "other" }}] }}
    ''')
        # JSON is a YAML subset and is accepted by rattler_lock.
        lock = dict(version=7, platforms=[dict(name=platform, **{"virtual-packages": []})],
                    environments={name: dict(channels=[], packages={platform: [dict(conda=r["conda"]) for r in records]}) for name in ("default", "other")},
                    packages=records)
        lockfile = root / "pixi.lock"
        lockfile.write_text(json.dumps(lock))
        before = (manifest.read_bytes(), lockfile.read_bytes())
    
        yield SimpleNamespace(root=root, manifest=manifest, lockfile=lockfile, before=before,
                              graph=graph, lock=lock, outsider=outsider, platform=platform)


def installed(root):
    return sorted(json.loads(path.read_text())["name"]
                  for path in (root / ".pixi/envs/default/conda-meta").glob("*.json"))


def source_graph(graph):
    """A partial source record for read-only graph/delegation tests, not a build."""
    binary = next(p for p in graph.lock['packages'] if p.get('name') == 'planner')
    old = binary['conda']
    graph.lock['packages'].remove(binary)
    identifier = 'planner[12345678] @ src/planner'
    graph.lock['packages'].append({'conda_source': identifier, 'depends': ['math'],
                                   'variants': {'target_platform': 'noarch'}})
    for env in graph.lock['environments'].values():
        for ref in env['packages'][graph.platform]:
            if ref.get('conda') == old:
                ref.clear(); ref['conda_source'] = identifier
    graph.lockfile.write_text(json.dumps(graph.lock))
    graph.before = (graph.manifest.read_bytes(), graph.lockfile.read_bytes())


def pypi_graph(graph):
    """Marker-aware PyPI metadata with a locked interpreter; never executes it."""
    graph.manifest.write_text(graph.manifest.read_text() + '\n[pypi-dependencies]\ndemo = "*"\n')
    python = dict(conda=(graph.root / 'python-3.14.6-0.tar.bz2').as_uri(), name='python',
                  version='3.14.6', build='0', build_number=0, subdir='noarch', noarch='generic', depends=['math'])
    graph.lock['packages'].append(python)
    refs = [{'conda': python['conda']}]
    for name in ('demo', 'active', 'inactive'):
        location = (graph.root / f'{name}-1.0-py3-none-any.whl').as_uri()
        entry = dict(pypi=location, name=name, version='1.0')
        if name == 'demo':
            entry['requires_dist'] = ["active; python_version >= '3.0'", "inactive; python_version < '3.0'"]
        graph.lock['packages'].append(entry)
        refs.append({'pypi': location})
    for env in graph.lock['environments'].values():
        env['packages'][graph.platform].extend(refs)
    graph.lockfile.write_text(json.dumps(graph.lock))
    graph.before = (graph.manifest.read_bytes(), graph.lockfile.read_bytes())


def host_platform():
    return "win-64" if os.name == "nt" else ("osx-arm64" if sys.platform == "darwin" and os.uname().machine == "arm64" else "osx-64" if sys.platform == "darwin" else "linux-64")


@contextmanager
def solvable_workspace():
    """A local channel with repodata and no lockfile, so native Pixi can solve."""
    with tempfile.TemporaryDirectory(prefix="pixi-subset-solve-") as directory:
        root = Path(directory)
        channel = root / "channel"
        platform = host_platform()
        graph = {"planner": ["math"], "perception": ["math"], "math": [], "gui": ["graphics"], "graphics": []}
        packages = {}
        (channel / "noarch").mkdir(parents=True)
        for name, deps in graph.items():
            archive = channel / "noarch" / f"{name}-1.0-0.tar.bz2"
            payload_path = f"share/subset-test/{name}.txt"
            index = dict(name=name, version="1.0", build="0", build_number=0,
                         subdir="noarch", noarch="generic", depends=deps)
            files = {"info/index.json": json.dumps(index).encode(),
                     "info/files": (payload_path + "\n").encode(),
                     payload_path: name.encode()}
            with tarfile.open(archive, "w:bz2") as package:
                for path, data in files.items():
                    entry = tarfile.TarInfo(path)
                    entry.size = len(data)
                    entry.mode = 0o644
                    package.addfile(entry, io.BytesIO(data))
            data = archive.read_bytes()
            packages[archive.name] = dict(index, sha256=hashlib.sha256(data).hexdigest(),
                                          md5=hashlib.md5(data).hexdigest(), size=len(data))
        for subdir, entries in (("noarch", packages), (platform, {})):
            (channel / subdir).mkdir(exist_ok=True)
            (channel / subdir / "repodata.json").write_text(json.dumps(
                {"info": {"subdir": subdir}, "packages": entries, "packages.conda": {}, "repodata_version": 1}))
        manifest = root / "pixi.toml"
        manifest.write_text(f'''[workspace]
name = "subset-solve"
channels = ["{channel.as_uri()}"]
platforms = ["{platform}"]

[dependencies]
planner = "*"
perception = "*"
''')
        yield SimpleNamespace(root=root, manifest=manifest, lockfile=root / "pixi.lock")
