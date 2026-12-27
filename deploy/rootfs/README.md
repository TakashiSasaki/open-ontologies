# Publish Open Ontologies on the root filesystem

The `site` branch has its own Git history in
[TakashiSasaki/open-ontologies](https://github.com/TakashiSasaki/open-ontologies/tree/site).
The source checkout is only needed during development and explicit publication.
Caddy serves local files. No timer watches a checkout, remote or staging area.

## Publish a site change

Run these commands as the user running Caddy, in a clean `site` checkout.
Review and commit the intended changes first. Use a Python environment with
the dependencies in `requirements-export.txt` for the checks. The publisher
itself uses Python's standard library and Git.

```sh
set -eu
test "$(git branch --show-current)" = site
test -z "$(git status --porcelain --untracked-files=all)"
revision=$(git rev-parse HEAD)
make check
root="$HOME/.local/share/service-rootfs/state/open-ontologies-site"
install -d -m 0700 "$root" "$root/releases"
previous=$(readlink "$root/current" || true)
git push --no-follow-tags github "$revision:refs/heads/site"
./deploy/rootfs/rollout deploy "$revision"
./deploy/rootfs/rollout verify "$revision"
```

The publisher checks the requested commit against the live `github/site` ref
and local branch. It copies only regular public assets from the committed
`web/` tree. It checks all bytes and swaps `current` atomically under the
publication lock. An incomplete preparation leaves the active site unchanged.
Caddy's `open_ontologies_landing` snippet uses `$root/current`. A normal site
release requires no Caddy reload. To fix a published defect, deploy a corrected
commit.

Check the actual HTTPS output and the [browser checks](../../README.md) before
retiring the superseded release. On the serving host, run this check.

```sh
set -eu
url=https://open-ontologies.moukaeritai.work
probe=$(mktemp -d)
for path in / /sw.js /styles.css /app.js; do
    curl --fail --silent --show-error --noproxy '*' \
        --resolve open-ontologies.moukaeritai.work:443:127.0.0.1 \
        -o "$probe/body" -D "$probe/headers" "$url$path"
    file=${path#/}
    cmp "$probe/body" "$root/current/${file:-index.html}"
    grep -iq '^cache-control: .*no-store' "$probe/headers"
done
rm "$probe/body" "$probe/headers"
rmdir "$probe"
```

After successful verification, run the following in the same shell. The
retirement command validates both trees against Git and requires a specific
ancestor of the active site. It refuses the current release and unknown files.

```sh
if [ -n "$previous" ] && [ "$previous" != "releases/$revision" ]; then
    ./deploy/rootfs/rollout retire "${previous#releases/}"
fi
```

## Install the independent status observer

Install once, then repeat only when the observer or unit changes. Use the
same checked commit. The five-minute user timer writes just the observation
directory. The service cannot access `/data`. The public `/service.json`
comes from that directory, separate from the site release.

When migrating from the old layout, inspect the user unit with
`systemctl --user cat open-ontologies-site-status.service`. Remove the old
`30-site-mirror.conf` and `40-native.conf` drop-ins that add the mirror or
override the observer executable. Preserve any unrelated settings.

```sh
set -eu
./deploy/rootfs/rollout verify "$revision"
bin="$HOME/.local/libexec/open-ontologies-site"
status="$HOME/.local/share/service-rootfs/state/open-ontologies-status"
units="$HOME/.config/systemd/user"
install -d -m 0700 "$bin" "$status"
mkdir -p "$units"
git show "$revision:scripts/update_site_info.py" > "$bin/update_site_info.py.new"
mv -T "$bin/update_site_info.py.new" "$bin/update_site_info.py"
for ext in service timer; do
    unit="open-ontologies-site-status.$ext"
    git show "$revision:deploy/$unit" > "$units/$unit.new"
    mv -T "$units/$unit.new" "$units/$unit"
done
systemctl --user daemon-reload
systemctl --user enable --now open-ontologies-site-status.timer
systemctl --user start open-ontologies-site-status.service
systemctl --user show open-ontologies-site-status.service -p Result -p ExecStartPre -p ReadWritePaths
python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); print(d["checked_at"],d["check"]); sys.exit(d["check"]!="ok")' "$status/service.json"
```

The unit must have no pre-start command and
no write access to the site. Check that the timer still advances
`checked_at` without moving `current`.

## Root-side Open Ontologies log archive

For the first migration, stop the archive timer and wait for the oneshot to
exit. As root, run `migrate-archive.py /data/service-logs/open-ontologies
/var/lib/open-ontologies-log-archive` against an empty destination. This preserves
existing archives and offsets. Install `archive-logs.py` in root-owned
`/usr/local/libexec/open-ontologies/` and set the existing system unit's
`ExecStart`, `RequiresMountsFor`, and `ReadWritePaths` to use the root-side
archive path and existing root-side Caddy log directory. Start the oneshot and verify its generated
`status.json`, then re-enable the existing timer. Routine updates retain the
root-side state and do not run the migration again.

The collector reads the native engine, public API, proxy, tunnel and Caddy
journals together, plus the Caddy access logs. Its only active checkpoints
are the journal cursor and access offsets. Historical archives remain intact.

### Archive limits

Each run verifies gzip compression of at most one closed JSONL file before
unlinking its original. Dates are UTC. Only known collector files in dated
directories expire. The collector removes the oldest closed files at age
180 days or to bring the archive under 2 GiB, before and after collection.
The active day stays intact. Each active stream is limited to 256 MiB/day.
The archive budget excludes the separate live Caddy files and state files.

Collection pauses at 10 GiB available or 5% free inodes and retries on the
next timer. Check failed_sources and retention in status.json. A long pause
can leave gaps if the system journal or Caddy rotates past the cursor. Read
compressed history with zcat. Keep the archive and its parent directories
root-owned and private. Preserve state.json during updates.
