#!/usr/bin/python3
"""Collect and bound native service logs on the root filesystem.

Copyright (c) 2026 佐々木隆志 (Takashi Sasaki) <takashi316@gmail.com> (https://x.com/TakashiSasaki)
"""
import datetime as dt
import fcntl
import gzip
import json
import os
from pathlib import Path
import shutil
import subprocess
import re

ROOT = Path('/var/lib/open-ontologies-log-archive')
LEGACY_ACCESS = Path('/home/ubuntu/caddy/logs')
UTC = dt.timezone.utc


def now():
    return dt.datetime.now(UTC)


def atomic_json(path, value):
    temp = path.with_suffix('.tmp')
    with temp.open('w') as out:
        json.dump(value, out, ensure_ascii=False)
        out.write('\n')
        out.flush()
        os.fsync(out.fileno())
    os.replace(temp, path)
    fd = os.open(path.parent, os.O_RDONLY | os.O_DIRECTORY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


MIB = 1024**2
GIB = 1024**3
MAX_ARCHIVE = 2 * GIB
KEEP_DAYS = 180
MIN_FREE = 10 * GIB
BATCH = 32 * MIB
DAILY_FILE_LIMIT = 256 * MIB
LOG = re.compile(r'(journal|caddy-access|backend|journal-public-web-backfill-\d{8}T\d{6}Z)\.jsonl(\.gz)?')


def archive_logs(root, today):
    archive = root / 'archive'
    if archive.is_symlink():
        raise ValueError('unexpected archive symlink')
    if not archive.exists():
        return
    for folder in sorted(archive.iterdir()):
        if folder.is_symlink() or not folder.is_dir() or folder.is_mount():
            continue
        try:
            day = dt.date.fromisoformat(folder.name)
        except ValueError:
            continue
        if day.isoformat() != folder.name or day > today:
            continue
        for path in sorted(folder.iterdir()):
            if LOG.fullmatch(path.name) and not path.is_symlink() and path.is_file():
                yield day, path, path.stat().st_size


def compress(path):
    target = path.with_suffix('.jsonl.gz')
    tmp = target.with_suffix('.gz.partial')
    if not target.exists():
        tmp.unlink(missing_ok=True)
        with path.open('rb') as source, tmp.open('xb') as out:
            with gzip.GzipFile(fileobj=out, mode='wb', compresslevel=3) as zipped:
                shutil.copyfileobj(source, zipped, MIB)
            out.flush()
            os.fsync(out.fileno())
        tmp.replace(target)
    # A crash may have left both files. Never discard an unmatched original.
    if target.is_symlink():
        raise ValueError('unexpected compressed symlink')
    with path.open('rb') as source, gzip.open(target, 'rb') as zipped:
        while True:
            chunk = source.read(MIB)
            if chunk != zipped.read(MIB):
                raise ValueError('archive compression mismatch')
            if not chunk:
                break
    fd = os.open(path.parent, os.O_RDONLY | os.O_DIRECTORY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)
    path.unlink()


def maintain(root, today, *, allow_compression=True):
    entries = list(archive_logs(root, today))
    total = sum(size for _, _, size in entries)
    compressed = removed = 0
    # Limit background CPU and temporary storage to one closed file per run.
    for day, path, size in entries:
        if allow_compression and day < today and path.suffix == '.jsonl' and size <= DAILY_FILE_LIMIT:
            if shutil.disk_usage(root).free > MIN_FREE + size + 16 * MIB:
                compress(path)
                compressed = 1
            break
    if compressed:
        entries = list(archive_logs(root, today))
        total = sum(size for _, _, size in entries)
    for day, path, size in entries:
        if day == today:
            break
        if (today - day).days < KEEP_DAYS and total <= MAX_ARCHIVE:
            break
        path.unlink()
        total -= size
        removed += 1
        if not any(path.parent.iterdir()):
            path.parent.rmdir()
    return {'bytes': total, 'compressed': compressed, 'removed': removed}


def pressure(root):
    usage = shutil.disk_usage(root)
    fs = os.statvfs(root)
    return usage.free <= MIN_FREE or (fs.f_files and fs.f_favail <= fs.f_files // 20)


class JournalError(Exception):
    pass


def append_records(root, source, records):
    folder = root / 'archive' / now().date().isoformat()
    folder.mkdir(parents=True, exist_ok=True)
    if folder.is_symlink() or folder.is_mount():
        raise ValueError('unexpected archive directory')
    count = written = 0
    with (folder / (source + '.jsonl')).open('ab') as out:
        start = out.tell()
        try:
            for record in records:
                raw = json.dumps(record, ensure_ascii=False).encode() + b'\n'
                if out.tell() + len(raw) > DAILY_FILE_LIMIT:
                    raise OSError('daily archive limit reached')
                if written // MIB != (written + len(raw)) // MIB and pressure(root):
                    raise OSError('archive paused during low space')
                out.write(raw)
                written += len(raw)
                count += 1
                if written >= BATCH:
                    break
            out.flush()
            os.fsync(out.fileno())
        except Exception:
            out.truncate(start)
            raise
    for directory in (folder, folder.parent, root):
        fd = os.open(directory, os.O_RDONLY | os.O_DIRECTORY)
        try:
            os.fsync(fd)
        finally:
            os.close(fd)
    return count


def command_records(command, convert):
    # Stream bounded batches. Closing early leaves the cursor at the last
    # accepted record so that the next timer invocation resumes there.
    with subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL) as proc:
        try:
            for raw in proc.stdout:
                yield convert(raw)
            if proc.wait(timeout=10):
                raise JournalError('journalctl failed')
        finally:
            if proc.poll() is None:
                proc.kill()


def collect_journal(state):
    command = ['journalctl', '--no-pager', '--all', '--output=json']
    if state.get('journal_cursor'):
        command += ['--after-cursor=' + state['journal_cursor']]
    command += ['_SYSTEMD_UNIT=mcp-compat-proxy.service', '+',
                '_SYSTEMD_UNIT=open-ontologies.service', '+',
                '_SYSTEMD_UNIT=open-ontologies-web.service', '+',
                '_SYSTEMD_UNIT=openai-mcp-tunnel.service', '+',
                '_SYSTEMD_USER_UNIT=caddy.service']
    last_cursor = state.get('journal_cursor')

    def records():
        nonlocal last_cursor
        for record in command_records(command, json.loads):
            last_cursor = record['__CURSOR']
            yield record

    try:
        count = append_records(ROOT, 'journal', records())
    except JournalError:
        if not state.get('journal_cursor'):
            raise
        # A lengthy collector outage may outlive the journal's retention.
        # Recover remaining entries rather than remaining stuck on a vacuumed
        # cursor. Previously archived entries can be repeated during recovery.
        print('journal: cursor unavailable; backfilling all retained matching entries', flush=True)
        last_cursor = None
        command = [part for part in command if not part.startswith('--after-cursor=')]
        count = append_records(ROOT, 'journal', records())
    state['journal_cursor'] = last_cursor
    return count


def collect_access(state):
    offsets = state.setdefault('access_offsets', {})
    count = 0
    paths = sorted(LEGACY_ACCESS.glob('open-ontologies-access*.log*'))
    paths += sorted((ROOT / 'caddy-live').glob('access*.log*'))
    seen = set()
    for path in paths:
        if path.is_symlink() or not path.is_file():
            continue
        # Existing gzip rotations, if any, are read and stored uncompressed.
        opener = gzip.open if path.suffix == '.gz' else open
        with opener(path, 'rb') as source:
            stat = os.fstat(source.fileno())
            identity = f'{stat.st_dev}:{stat.st_ino}:{path.suffix == ".gz"}'
            seen.add(identity)
            offset = offsets.get(identity, 0)
            source.seek(0, os.SEEK_END)
            if source.tell() < offset:
                offset = 0
            source.seek(offset)
            end = offset

            def records():
                nonlocal end
                for raw in source:
                    if not raw.endswith(b'\n'):
                        break  # The writer may still be completing this record.
                    record = json.loads(raw)
                    end = source.tell()
                    yield record

            count += append_records(ROOT, 'caddy-access', records())
            offsets[identity] = end
    state['access_offsets'] = {k: offsets[k] for k in seen}
    return count


def main():
    os.umask(0o077)
    ROOT.mkdir(parents=True, exist_ok=True)
    with (ROOT / '.lock').open('w') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        state_path = ROOT / 'state.json'
        state = json.loads(state_path.read_text()) if state_path.exists() else {}
        sources = {'journal': collect_journal, 'caddy-access': collect_access}
        # Retain only the checkpoints belonging to active sources.
        state = {k: state[k] for k in ('journal_cursor', 'access_offsets', 'last_success') if k in state}
        state['last_success'] = {k: v for k, v in state.get('last_success', {}).items() if k in sources}
        errors = []
        maintenance = {}
        try:
            maintenance = maintain(ROOT, now().date())
        except Exception as error:
            errors.append('retention')
            print(f'retention failed: {error}', flush=True)
        for name, collect in sources.items():
            if not maintenance or pressure(ROOT):
                errors.append(name)
                continue
            # Only commit a source checkpoint after its archive has been fsynced.
            candidate = json.loads(json.dumps(state))
            try:
                count = collect(candidate)
                candidate.setdefault('last_success', {})[name] = now().isoformat()
                atomic_json(state_path, candidate)
                state = candidate
                print(f'{name}: archived {count} records', flush=True)
            except Exception as error:
                errors.append(name)
                print(f'{name}: archive FAILED: {type(error).__name__}: {error}', flush=True)
        if maintenance:
            try:
                final = maintain(ROOT, now().date(), allow_compression=False)
                maintenance['bytes'] = final['bytes']
                maintenance['removed'] += final['removed']
                if maintenance['removed']:
                    print(f"retention removed {maintenance['removed']} closed files", flush=True)
            except Exception as error:
                errors.append('retention')
                print(f'retention failed: {error}', flush=True)
        usage = shutil.disk_usage(ROOT)
        low_space = bool(pressure(ROOT))
        atomic_json(ROOT / 'status.json', {
            'checked_at': now().isoformat(), 'failed_sources': errors,
            'last_success': state.get('last_success', {}),
            'free_bytes': usage.free, 'low_space': low_space,
            'retention': maintenance,
        })
        if low_space:
            print('WARNING: archive paused: low free space or inodes', flush=True)
        if errors or low_space:
            raise SystemExit(1)


if __name__ == '__main__':
    main()
