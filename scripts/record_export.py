#!/usr/bin/env python3
# Copyright (c) 2026 佐々木隆志 (Takashi Sasaki) <takashi316@gmail.com> (https://x.com/TakashiSasaki)
"""Record an already completed public website export. Never pushes to a remote."""
import argparse
import fcntl
import hashlib
from pathlib import Path
import shutil
import subprocess
import tempfile

def record(repo, source):
    repo = Path(repo).resolve(strict=True)
    source = Path(source).resolve(strict=True)
    def git(*args):
        return subprocess.check_output(['git', '-C', str(repo), *args], stderr=subprocess.PIPE)
    if not source.is_dir() or source == repo or repo in source.parents or source in repo.parents:
        raise ValueError('Source must be a separate directory outside this worktree')
    lock = Path(git('rev-parse', '--git-path', 'export-record.lock').decode().strip())
    if not lock.is_absolute():
        lock = repo / lock
    with lock.open('a') as guard:
        fcntl.flock(guard, fcntl.LOCK_EX)
        if git('status', '--porcelain', '--untracked-files=all').strip():
            raise ValueError('Worktree has uncommitted changes; inspect and preserve them first')
        # Build a complete replacement before touching tracked files. The producer
        # must hand off a finished directory and leave it unchanged during copying.
        with tempfile.TemporaryDirectory(prefix='export-record-', dir=repo.parent) as tmp:
            stage = Path(tmp) / 'next'
            stage.mkdir()
            for entry in source.rglob('*'):
                relative = entry.relative_to(source)
                if entry.is_symlink() or any(p.lower() == '.git' for p in relative.parts):
                    raise ValueError(f'Symlinks and nested Git metadata are not accepted: {relative}')
                target = stage / relative
                if entry.is_dir():
                    target.mkdir(parents=True, exist_ok=True)
                elif entry.is_file():
                    target.parent.mkdir(parents=True, exist_ok=True)
                    shutil.copyfile(entry, target)
                    target.chmod(0o644)
                else:
                    raise ValueError(f'Unsupported file type: {relative}')
            if not (stage / 'index.html').is_file():
                raise ValueError('A completed website export must contain index.html')
            # Include names and file bytes in the identifier; no per-run timestamp
            # is written into the payload, so identical exports remain a no-op.
            digest = hashlib.sha256()
            for entry in sorted(stage.rglob('*')):
                if entry.is_file():
                    name = entry.relative_to(stage).as_posix().encode()
                    digest.update(len(name).to_bytes(8, 'big'))
                    digest.update(name)
                    digest.update(hashlib.sha256(entry.read_bytes()).digest())
            current = repo / 'content'
            previous = Path(tmp) / 'previous'
            if current.exists():
                current.rename(previous)
            try:
                stage.rename(current)
            except BaseException:
                if previous.exists():
                    previous.rename(current)
                raise
            git('add', '-A', '--', 'content')
            if not git('diff', '--cached', '--name-only', '--', 'content').strip():
                return git('rev-parse', 'HEAD').decode().strip()
            git('commit', '-m', f'Record web export {digest.hexdigest()[:16]}', '--', 'content')
            return git('rev-parse', 'HEAD').decode().strip()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--repo', required=True, type=Path)
    parser.add_argument('source', type=Path, help='Completed, reviewed public web export directory')
    args = parser.parse_args()
    print(record(args.repo, args.source))


if __name__ == '__main__':
    main()
