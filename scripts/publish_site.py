"""Publish the committed public web tree directly to the local root filesystem.

Copyright (c) 2026 佐々木隆志 (Takashi Sasaki) <takashi316@gmail.com> (https://x.com/TakashiSasaki)
"""
import argparse
import fcntl
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import tempfile

REPO = Path(__file__).resolve().parents[1]
ROOT = Path.home() / '.local/share/service-rootfs/state/open-ontologies-site'
REF = 'refs/heads/site'
REV = re.compile('[0-9a-f]{40}')
REQUIRED = {'index.html', 'app.js', 'styles.css', 'sw.js', 'manifest.webmanifest'}
ASSETS = {'.html', '.css', '.js', '.txt', '.webmanifest', '.png', '.ico', '.svg'}


def git(*args):
    return subprocess.check_output(['git', '--no-replace-objects', '-C', REPO, *args], timeout=45)


def source(rev):
    """Read exact Git blobs. Never follow links or apply checkout/archive filters."""
    if not REV.fullmatch(rev) or git('cat-file', '-t', rev).strip() != b'commit':
        raise ValueError('Expected a full site commit ID')
    files = {}
    for item in git('ls-tree', '-rz', rev + ':web').rstrip(b'\0').split(b'\0'):
        meta, path = item.split(b'\t', 1)
        mode, kind, oid = meta.split()
        name = path.decode()
        if (mode != b'100644' or kind != b'blob'
                or (name not in ('compatibility.json', 'server-icons.json') and Path(name).suffix not in ASSETS)
                or any(not part or part.startswith('.') for part in name.split('/'))):
            raise ValueError('Invalid public asset: ' + name)
        files[name] = git('cat-file', 'blob', oid.decode())
    if not REQUIRED <= files.keys():
        raise ValueError('Incomplete public tree')
    return files


def check_tree(path, files):
    """Refuse extra files, changed content, mounts and indirect references."""
    expected = {path / key for key in files}
    dirs = {parent for f in expected for parent in f.parents if parent.is_relative_to(path)}
    if path.is_symlink() or not path.is_dir() or path.is_mount():
        raise ValueError('Unsafe release directory')
    seen = set()
    def fail(error):
        raise error

    for base, subdirs, names in os.walk(path, onerror=fail):
        for part in subdirs + names:
            p = Path(base) / part
            s = p.lstat()
            if p in dirs and stat.S_ISDIR(s.st_mode) and not p.is_mount():
                continue
            if (p not in expected or not stat.S_ISREG(s.st_mode) or s.st_nlink != 1
                    or p.is_mount() or p.read_bytes() != files[p.relative_to(path).as_posix()]):
                raise ValueError(f'Unexpected release entry: {p}')
            seen.add(p)
    if seen != expected:
        raise ValueError('Missing public assets')


def current(root):
    link = root / 'current'
    if not link.is_symlink():
        if link.exists():
            raise ValueError('current is not a symlink')
        return None
    target = os.readlink(link)
    if not re.fullmatch('releases/[0-9a-f]{40}', target) or not link.is_dir() or (root / target).is_symlink():
        raise ValueError('Unexpected current target')
    return Path(target).name


def activate(root, rev, files):
    dest = root / 'releases' / rev
    with tempfile.TemporaryDirectory(dir=root, prefix='.publish-') as tmp:
        if not dest.exists() and not dest.is_symlink():
            stage = Path(tmp) / 'web'
            stage.mkdir()
            for name, data in files.items():
                file = stage / name
                file.parent.mkdir(parents=True, exist_ok=True)
                file.write_bytes(data)
            check_tree(stage, files)
            stage.rename(dest)
        check_tree(dest, files)
        if current(root) != rev:
            link = Path(tmp) / 'next'
            link.symlink_to('releases/' + rev)
            os.replace(link, root / 'current')


def run(action, rev, root):
    if not REV.fullmatch(rev):
        raise ValueError('Pass a full 40-character commit ID')
    releases = root / 'releases'
    if (releases.resolve() != releases or not releases.is_dir()
            or root.stat().st_dev != Path('/').stat().st_dev
            or releases.stat().st_dev != root.stat().st_dev):
        raise ValueError('Expected a real releases directory on /')
    with os.fdopen(os.open(root / '.publish.lock', os.O_CREAT | os.O_RDONLY | os.O_NOFOLLOW, 0o600)) as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        active = current(root)
        if action == 'deploy':
            if (git('symbolic-ref', 'HEAD').strip() != REF.encode()
                    or git('rev-parse', 'HEAD').decode().strip() != rev
                    or git('status', '--porcelain', '--untracked-files=all')):
                raise ValueError('Expected the clean site checkout at the requested commit')
            if git('ls-remote', '--exit-code', 'github', REF).split() != [rev.encode(), REF.encode()]:
                raise ValueError('The requested commit is not the published github/site tip')
            files = source(rev)
            activate(root, rev, files)
        elif action == 'retire':
            if not active or active == rev:
                raise ValueError('Refusing to remove the active or only release')
            git('merge-base', '--is-ancestor', rev, active)
            check_tree(releases / active, source(active))
            check_tree(releases / rev, source(rev))
            if current(root) != active:
                raise ValueError('The active release changed')
            shutil.rmtree(releases / rev)
            print('Retired verified predecessor', rev)
            return
        else:
            files = source(rev)
        if current(root) != rev:
            raise ValueError('Unexpected active revision')
        check_tree(releases / rev, files)
        print('Verified', rev, 'web', git('rev-parse', rev + ':web').decode().strip(), 'files', len(files))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('action', choices=['deploy', 'verify', 'retire'])
    parser.add_argument('commit', help='Full site commit ID, or the specific predecessor to retire')
    args = parser.parse_args()
    try:
        run(args.action, args.commit, ROOT)
    except (OSError, ValueError, subprocess.SubprocessError) as exc:
        parser.exit(1, f'Publication refused: {exc}\n')
