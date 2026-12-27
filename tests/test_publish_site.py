"""Exercise publication against a disposable local Git remote.

Copyright (c) 2026 佐々木隆志 (Takashi Sasaki) <takashi316@gmail.com> (https://x.com/TakashiSasaki)
"""
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'scripts'))
import publish_site as site


class Publication(unittest.TestCase):
    def setUp(self):
        area = tempfile.TemporaryDirectory()
        self.addCleanup(area.cleanup)
        base = Path(area.name)
        self.repo, self.root = base / 'repo', base / 'published'
        (self.root / 'releases').mkdir(parents=True)
        self.web = self.repo / 'web'
        self.web.mkdir(parents=True)
        self.current = self.root / 'current'
        self.enterContext(patch.object(site, 'REPO', self.repo))
        self.git('init', '-q', '-b', 'site')
        self.git('init', '-q', '--bare', '-b', 'site', str(base / 'remote'))
        self.git('remote', 'add', 'github', str(base / 'remote'))
        for name in site.REQUIRED:
            (self.web / name).write_text(name)
        (self.repo / 'private.txt').write_text('outside web')
        self.one = self.commit('first')
        site.run('deploy', self.one, self.root)

    def git(self, *args):
        return subprocess.check_output([
            'git', '-c', 'user.name=Fixture', '-c', 'user.email=test@example.invalid',
            '-c', 'commit.gpgSign=false', '-C', self.repo, *args], timeout=10).decode().strip()

    def commit(self, body, push=True):
        (self.web / 'index.html').write_text(body)
        self.git('add', '.')
        self.git('commit', '-qm', body)
        if push:
            self.git('push', '-q', 'github', 'HEAD:refs/heads/site')
        return self.git('rev-parse', 'HEAD')

    def test_switch_repeat_verify_and_retire(self):
        two = self.commit('second')
        for action in ['deploy', 'deploy', 'verify']:
            site.run(action, two, self.root)
        self.assertEqual(os.readlink(self.current), f'releases/{two}')
        self.assertEqual((self.current / 'index.html').read_text(), 'second')
        self.assertEqual({p.name for p in self.current.iterdir()}, site.REQUIRED)
        with self.assertRaises(ValueError):
            site.run('retire', two, self.root)
        old = self.root / 'releases' / self.one
        (old / 'untracked').touch()
        with self.assertRaises(ValueError):
            site.run('retire', self.one, self.root)
        (old / 'untracked').unlink()
        site.run('retire', self.one, self.root)
        self.assertFalse(old.exists())
        self.assertTrue((self.current / 'index.html').is_file())

    def test_require_clean_pushed_revision(self):
        (self.web / 'index.html').write_text('dirty')
        with self.assertRaisesRegex(ValueError, 'clean'):
            site.run('deploy', self.one, self.root)
        two = self.commit('not pushed', push=False)
        with self.assertRaisesRegex(ValueError, 'published'):
            site.run('deploy', two, self.root)
        with self.assertRaises(ValueError):
            site.run('deploy', self.one, self.root)
        self.assertEqual((self.current / 'index.html').read_text(), 'first')

    def test_no_links_or_runtime_config(self):
        link = self.web / 'leak.txt'
        link.symlink_to('../private.txt')
        with self.assertRaisesRegex(ValueError, 'Invalid public asset'):
            site.run('deploy', self.commit('link'), self.root)
        link.unlink()
        (self.web / 'service.json').write_text('{}')
        with self.assertRaisesRegex(ValueError, 'Invalid public asset'):
            site.run('deploy', self.commit('runtime'), self.root)
        self.assertEqual(site.current(self.root), self.one)

    def test_refuse_corruption_and_redirected_destination(self):
        (self.current / 'index.html').write_text('corrupt')
        with self.assertRaisesRegex(ValueError, 'Unexpected release entry'):
            site.run('deploy', self.one, self.root)
        two = self.commit('new')
        (self.root / 'releases' / two).symlink_to(self.web)
        with self.assertRaisesRegex(ValueError, 'Unsafe release directory'):
            site.run('deploy', two, self.root)
        self.assertEqual(site.current(self.root), self.one)

    def test_failed_activation_preserves_old_site(self):
        two = self.commit('second')
        with patch.object(site.os, 'replace', side_effect=OSError('interrupted')):
            with self.assertRaises(OSError):
                site.run('deploy', two, self.root)
        self.assertEqual(site.current(self.root), self.one)
        self.assertFalse(list(self.root.glob('.publish-*')))
        site.run('deploy', two, self.root)
        self.assertEqual(site.current(self.root), two)
