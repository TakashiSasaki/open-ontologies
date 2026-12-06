#!/usr/bin/python3
"""Archive retained service logs without application-level compression.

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
import tempfile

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


def append_records(root, source, records):
    folder = root / 'archive' / now().date().isoformat()
    folder.mkdir(parents=True, exist_ok=True)
    count = 0
    with (folder / (source + '.jsonl')).open('ab') as out:
        for record in records:
            out.write(json.dumps(record, ensure_ascii=False).encode() + b'\n')
            count += 1
        out.flush()
        os.fsync(out.fileno())
    for directory in (folder, folder.parent, root):
        fd = os.open(directory, os.O_RDONLY | os.O_DIRECTORY)
        try:
            os.fsync(fd)
        finally:
            os.close(fd)
    return count


def command_records(command, convert):
    # Complete the command successfully before appending anything. Temporary
    # output is on the same Btrfs filesystem and never contains credentials args.
    with tempfile.TemporaryFile(dir=ROOT) as output:
        result = subprocess.run(command, stdout=output, stderr=subprocess.PIPE,
                                timeout=90, check=False)
        if result.returncode:
            raise RuntimeError(f'{command[0]} failed ({result.returncode})')
        output.seek(0)
        for raw in output:
            yield convert(raw)


def collect_journal(state):
    command = ['journalctl', '--no-pager', '--all', '--output=json']
    if state.get('journal_cursor'):
        command += ['--after-cursor=' + state['journal_cursor']]
    command += ['_SYSTEMD_UNIT=mcp-compat-proxy.service', '+',
                '_SYSTEMD_UNIT=open-ontologies-mcp-adapter.service', '+',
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
    except RuntimeError:
        if not state.get('journal_cursor'):
            raise
        # A lengthy collector outage may outlive the journal's retention.
        # Recover remaining entries rather than remaining stuck on a vacuumed
        # cursor. Previously archived entries can be repeated during recovery.
        print('journal: cursor unavailable; backfilling all retained matching entries', flush=True)
        command = [part for part in command if not part.startswith('--after-cursor=')]
        count = append_records(ROOT, 'journal', records())
    state['journal_cursor'] = last_cursor
    return count


def collect_backend(state):
    identity = subprocess.check_output(
        ['docker', 'inspect', '--format', '{{.Id}}', 'open-ontologies'],
        stderr=subprocess.PIPE, timeout=15, text=True).strip()
    cutoff = now() - dt.timedelta(seconds=2)
    command = ['docker', 'logs', '--timestamps', '--until=' + cutoff.isoformat()]
    previous = state.get('docker', {})
    if previous.get('id') == identity:
        since = dt.datetime.fromisoformat(previous['until']) - dt.timedelta(seconds=5)
        command += ['--since=' + since.isoformat()]
    command += [identity]
    # Docker logs sends container stderr to the CLI's stderr. Merge both streams
    # into the archive, but do not use command_records (which captures errors).
    with tempfile.TemporaryFile(dir=ROOT) as output:
        result = subprocess.run(command, stdout=output, stderr=subprocess.STDOUT,
                                timeout=90, check=False)
        if result.returncode:
            raise RuntimeError(f'docker logs failed ({result.returncode})')
        output.seek(0)
        count = append_records(ROOT, 'backend', (
            {'container_id': identity, 'line': raw.decode('utf-8', errors='replace').rstrip('\n')}
            for raw in output))
    state['docker'] = {'id': identity, 'until': cutoff.isoformat()}
    return count


def collect_access(state):
    offsets = state.setdefault('access_offsets', {})
    count = 0
    paths = sorted(LEGACY_ACCESS.glob('open-ontologies-access*.log*'))
    paths += sorted((ROOT / 'caddy-live').glob('access*.log*'))
    for path in paths:
        # Existing gzip rotations, if any, are read and stored uncompressed.
        opener = gzip.open if path.suffix == '.gz' else open
        with opener(path, 'rb') as source:
            stat = path.stat()
            identity = f'{stat.st_dev}:{stat.st_ino}:{path.suffix == ".gz"}'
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
    return count


def main():
    os.umask(0o077)
    ROOT.mkdir(parents=True, exist_ok=True)
    with (ROOT / '.lock').open('w') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        state_path = ROOT / 'state.json'
        state = json.loads(state_path.read_text()) if state_path.exists() else {}
        errors = []
        for name, collect in [('journal', collect_journal), ('backend', collect_backend),
                              ('caddy-access', collect_access)]:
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
        usage = shutil.disk_usage(ROOT)
        low_space = usage.free < max(5 * 1024**3, usage.total // 10)
        atomic_json(ROOT / 'status.json', {
            'checked_at': now().isoformat(), 'failed_sources': errors,
            'last_success': state.get('last_success', {}),
            'free_bytes': usage.free, 'low_space': low_space,
        })
        if low_space:
            print('WARNING: log filesystem has less than 10% or 5 GiB free; no archives deleted', flush=True)
        if errors or low_space:
            raise SystemExit(1)


if __name__ == '__main__':
    main()
