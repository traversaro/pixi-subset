# Copyright (c) 2026 Generative Bionics S.R.L.
# SPDX-License-Identifier: BSD-3-Clause
"""Subprocess tests of non-installing raw forwarding and selection management.
Real installation/guard behavior is tested against Pixi by smoke.py.
"""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
BINARY = ROOT / 'target/debug' / ('pixi-subset.exe' if os.name == 'nt' else 'pixi-subset')

@unittest.skipUnless(BINARY.is_file(), 'build-debug is required before wrapper integration tests')
class WrapperTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.launchers = tempfile.TemporaryDirectory()
        cls.pixi = Path(cls.launchers.name) / ('pixi.exe' if os.name == 'nt' else 'pixi')
        subprocess.run(['rustc', str(ROOT / 'tests/fixtures/fake-pixi.rs'), '-o', str(cls.pixi)], check=True)

    @classmethod
    def tearDownClass(cls):
        cls.launchers.cleanup()

    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        self.root = Path(self.directory.name)
        (self.root / 'pixi.toml').write_text('workspace marker')
        self.env = os.environ.copy()
        for name in ('PIXI_ENVIRONMENT_NAME', 'PIXI_IN_SHELL', 'PIXI_WORKSPACE_ROOT', 'PIXI_PROJECT_ROOT',
                     'PIXI_NO_INSTALL', 'PIXI_FROZEN', 'PIXI_LOCKED'):
            self.env.pop(name, None)
        self.env.update(FAKE_PIXI_PYTHON=sys.executable,
                        FAKE_PIXI_SCRIPT=str(ROOT / 'tests/fixtures/fake_pixi.py'),
                        FAKE_PIXI_LOG=str(self.root / 'log'),
                        FAKE_PIXI_WORKSPACE=str(self.root),
                        FAKE_PIXI_SNAPSHOT=str(self.root / 'snapshot'))

    def tearDown(self):
        self.directory.cleanup()

    def call(self, *args, expected=0):
        result = subprocess.run([str(BINARY), '--pixi', str(self.pixi), *args], env=self.env,
                                capture_output=True, text=True, cwd=self.root)
        self.assertEqual(result.returncode, expected, (result.stdout, result.stderr))
        return result

    def calls(self):
        return [json.loads(line) for line in (self.root / 'log').read_text().splitlines()]

    def test_noninstalling_and_script_calls_do_not_load_selection(self):
        self.env['FAKE_PIXI_CAPABILITIES'] = '0'
        for args in [('run', '--no-install', 'echo', '--prune'),
                     ('run', '--dry-run', 'hello'), ('shell', '--as-is'),
                     ('shell-hook', '--no-install'), ('run',),
                     ('run', '--script', 'my script.py', '--future-option')]:
            with self.subTest(args=args):
                self.call(*args)
                call = self.calls()[-1]
                self.assertNotEqual(call[0], 'info')
                self.assertNotIn('--subset-file', call)
                if '--script' in args:
                    self.assertEqual(call, list(args))
        self.assertFalse((self.root / '.pixi').exists())

    def test_failure_status(self):
        self.env['FAKE_PIXI_EXIT'] = '7'
        self.call('run', '--no-install', 'echo', expected=7)
        self.assertFalse((self.root / '.pixi').exists())

    def test_doctor_checks_the_actual_only_interface(self):
        report = json.loads(self.call('doctor', '--json').stdout)
        self.assertTrue(report['install_only'])
        self.assertEqual(self.calls()[-1], ['install', '--help'])

    def test_source_and_pypi_are_delegated_not_rejected_by_type(self):
        from conda_fixture import workspace, source_graph, pypi_graph
        native = str(ROOT / '.pixi/envs/default' / ('Library/bin/pixi.exe' if os.name == 'nt' else 'bin/pixi'))
        native = shutil.which('pixi') or native
        for prepare, package in [(source_graph, 'planner'), (pypi_graph, 'demo')]:
            with workspace() as graph, self.subTest(package=package):
                prepare(graph)
                metadata = subprocess.check_output([native, 'info', '--json', '-m', str(graph.manifest)], text=True)
                (graph.root / 'metadata.json').write_text(metadata)
                tree = subprocess.check_output([native, 'tree', '--json', '--no-install', '--frozen', '-m', str(graph.manifest)], text=True)
                (graph.root / 'tree.json').write_text(tree)
                self.env['FAKE_PIXI_METADATA'] = str(graph.root / 'metadata.json')
                self.env['FAKE_PIXI_TREE_JSON'] = str(graph.root / 'tree.json')
                self.env['FAKE_PIXI_INSTALL_EXIT'] = '7'
                self.call('exclude', '--all'); self.call('include', package)
                self.call('install', expected=7)
                installation = self.calls()[-1]
                self.assertEqual(installation[0], 'install')
                self.assertIn('--only', installation)
                self.assertIn(package, installation)
                self.assertNotIn('--subset-file', installation)
                # This verifies delegation only, not a real source/PyPI build.

    def test_source_and_pypi_postconditions(self):
        from conda_fixture import workspace, source_graph, pypi_graph
        native = shutil.which('pixi') or str(ROOT / '.pixi/envs/default/bin/pixi')
        for prepare, package in [(source_graph, 'planner'), (pypi_graph, 'demo')]:
            with workspace() as graph, self.subTest(package=package):
                subprocess.run([native, 'install', '--frozen', '--only', 'planner', '-m', str(graph.manifest)], capture_output=True, check=True)
                prepare(graph)
                prefix = graph.root / '.pixi/envs/default'
                if package == 'demo':
                    record = json.loads(next((prefix / 'conda-meta').glob('math-*.json')).read_text())
                    record.update(name='python', version='3.14.6', files=[], paths_data={'paths': [], 'paths_version': 1})
                    (prefix / 'conda-meta/python-3.14.6-0.json').write_text(json.dumps(record))
                    site = prefix / 'lib/python3.14/site-packages'
                    for distribution in ['demo', 'active']:
                        metadata = site / f'{distribution}-1.0.dist-info/METADATA'
                        metadata.parent.mkdir(parents=True, exist_ok=True)
                        metadata.write_text(f'Name: {distribution}\nVersion: 1.0\n')
                metadata = subprocess.check_output([native, 'info', '--json', '-m', str(graph.manifest)], text=True)
                (graph.root / 'metadata.json').write_text(metadata)
                tree = subprocess.check_output([native, 'tree', '--json', '--no-install', '--frozen', '-m', str(graph.manifest)], text=True)
                (graph.root / 'tree.json').write_text(tree)
                self.env['FAKE_PIXI_METADATA'] = str(graph.root / 'metadata.json')
                self.env['FAKE_PIXI_TREE_JSON'] = str(graph.root / 'tree.json')
                self.env['FAKE_PIXI_INSTALL_EXIT'] = '0'
                self.call('exclude', '--all'); self.call('include', package)
                self.call('install')
                # The mock only returns success. These checks exercise inventory
                # postconditions, not a live source build or wheel installation.
                if package == 'demo':
                    (site / 'active-1.0.dist-info/METADATA').write_text('Name: active\nVersion: 2.0\n')
                else:
                    next((prefix / 'conda-meta').glob('planner-*.json')).unlink()
                failure = self.call('install', expected=1)
                self.assertIn('returned success', failure.stderr)

    def test_lockfile_is_updated_natively_unless_frozen(self):
        from conda_fixture import workspace
        native = shutil.which('pixi') or str(ROOT / '.pixi/envs/default/bin/pixi')
        with workspace() as graph:
            metadata = subprocess.check_output([native, 'info', '--json', '-m', str(graph.manifest)], text=True)
            (graph.root / 'metadata.json').write_text(metadata)
            self.env['FAKE_PIXI_METADATA'] = str(graph.root / 'metadata.json')
            self.env['FAKE_PIXI_INSTALL_EXIT'] = '7'
            self.call('exclude', '--all'); self.call('include', 'planner')

            def native_calls(*args):
                before = len(self.calls())
                self.call(*args, expected=7)
                return [c for c in self.calls()[before:] if '--help' not in c and c[0] in ('list', 'install')]

            # Default: a lock-updating native list precedes a frozen install.
            sync, install = native_calls('install')
            self.assertEqual(sync[0], 'list')
            self.assertNotIn('--frozen', sync)
            self.assertIn('--frozen', install)
            # --frozen: no lockfile update at all.
            self.assertEqual([c[0] for c in native_calls('install', '--frozen')], ['install'])
            # --locked: the lockfile is checked natively and --locked forwarded.
            sync, install = native_calls('install', '--locked')
            self.assertIn('--locked', sync)
            self.assertIn('--locked', install)

    def test_native_help_is_not_a_pinned_inventory(self):
        self.call('install', '--help')
        self.assertEqual(self.calls()[-1], ['install', '--help'])
        self.assertFalse((self.root / '.pixi').exists())

    def test_no_install_and_lock_environment_variables(self):
        self.env['FAKE_PIXI_CAPABILITIES'] = '0'
        self.env['PIXI_NO_INSTALL'] = 'true'
        self.env['PIXI_LOCKED'] = 'true'
        self.call('run', 'echo')
        self.assertIn('--no-install', self.calls()[-1])
        self.assertNotIn('--frozen', self.calls()[-1])
        self.assertFalse((self.root / '.pixi').exists())

    def test_management_defaults_snapshot_and_stale_roots(self):
        self.call('exclude', '--all')
        self.call('include', 'planner')
        self.assertEqual(json.loads(self.call('show', '--json').stdout), ['planner'])
        self.assertIn('differs from the workspace default', self.call('show').stderr)
        self.call('include', 'typo', expected=1)
        self.call('include', '--all')
        self.assertEqual(json.loads(self.call('show', '--json').stdout), ['perception', 'planner', 'py-pkg'])
        self.assertIn('not selected, ignored: typo', self.call('exclude', 'typo').stderr)
        (self.root / 'pixi.toml').write_text('[workspace]\n[tool.pixi-subset]\ndefault = ["planner"]\n')
        self.call('reset')
        self.assertEqual(json.loads(self.call('show', '--json').stdout), ['planner'])
        self.assertNotIn('differs', self.call('show').stderr)
        (self.root / 'pixi-subset.toml').write_text('version = 1\n')
        # miette wraps long diagnostics, so compare without layout characters.
        error = ''.join(self.call('show', expected=1).stderr.split()).replace('│', '')
        self.assertIn('[tool.pixi-subset]', error)

    def test_activated_environment_follows_native_rules(self):
        def show_default():
            return json.loads(self.call('show', '-e', 'default', '--json').stdout)
        # Ignored outside an activated shell, and for another workspace.
        self.env['PIXI_ENVIRONMENT_NAME'] = 'dev'
        self.call('exclude', '--all')
        self.assertEqual(show_default(), [])
        self.call('reset')
        self.env['PIXI_IN_SHELL'] = '1'
        self.env['PIXI_WORKSPACE_ROOT'] = str(self.root / 'elsewhere')
        self.call('exclude', '--all')
        self.assertEqual(show_default(), [])
        self.call('reset')
        # Inside a shell of this workspace it selects the activated environment.
        self.env['PIXI_WORKSPACE_ROOT'] = str(self.root)
        self.call('exclude', '--all')
        self.assertEqual(show_default(), ['perception', 'planner', 'py-pkg'])
        self.assertEqual(json.loads(self.call('show', '-e', 'dev', '--json').stdout), [])

if __name__ == '__main__':
    unittest.main()
