#!/usr/bin/python3
"""Transfer archived logs and preserve cursors for files with copied inodes."""
import argparse
import json
from pathlib import Path
import subprocess

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("source", type=Path)
parser.add_argument("target", type=Path)
args = parser.parse_args()
args.target.mkdir(mode=0o700, parents=True, exist_ok=True)
if any(args.target.iterdir()):
    raise SystemExit("The archive target must be empty")
subprocess.run(["rsync", "-a", f"{args.source}/", f"{args.target}/"], check=True)
path = args.target / "state.json"
state = json.loads(path.read_text())
offsets = state.setdefault("access_offsets", {})


def key(path):
    stat = path.stat()
    return f'{stat.st_dev}:{stat.st_ino}:{path.suffix == ".gz"}'


for old in (args.source / "caddy-live").glob("access*.log*"):
    new = args.target / "caddy-live" / old.name
    if new.stat().st_size != old.stat().st_size:
        raise RuntimeError(f"Copied log differs in size: {old.name}")
    if key(old) in offsets:
        offsets[key(new)] = offsets[key(old)]
pending = path.with_suffix(".pending")
pending.write_text(json.dumps(state) + "\n")
pending.chmod(path.stat().st_mode & 0o777)
pending.replace(path)
