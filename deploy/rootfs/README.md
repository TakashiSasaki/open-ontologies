# Root filesystem deployment for open-ontologies-status

The shared deployment driver is in the [Crawl4AI deployment repository](https://github.com/TakashiSasaki/crawl4ai-mcp/tree/main/deploy/rootfs).
On arm the wrapper uses its normal /data checkout while preparing releases.
Set `ARM_ROOTFS_DRIVER` to use a different path to the checked-out driver.
Running services use files from the selected release on the root filesystem.

The public snapshot is mirrored from the publisher’s immutable release path. See the operations section below for the live status generator, mirror, and archive collector. Do not change the live Caddy release pointer to an editable worktree.

```sh
./deploy/rootfs/rollout stage
```

The stage command archives the selected Git commit, builds any runtime
dependencies in a fresh, private root-filesystem release, and prints its path.
Use `stage --revision REF` to stage a specific commit. For activation, assign
the reported absolute directory to `release`.

Point Caddy at the publisher mirror described below. The archived repository web
files are only a source snapshot.

## Root-side service status and publication mirror

Keep the existing status timer. In the user service use the staged
`app/scripts/update_site_info.py` with the existing loopback observation
endpoint and a root-side `--output` path. Add the following to the service,
using the actual release path for `RELEASE`.

```ini
[Service]
ExecStart=
ExecStart=/usr/bin/python3 RELEASE/app/scripts/update_site_info.py --output %h/.local/share/service-rootfs/state/open-ontologies-status/service.json
ReadWritePaths=
ReadWritePaths=%h/.local/share/service-rootfs/state/open-ontologies-status %h/.local/share/service-rootfs/state/open-ontologies-site
ExecStartPre=-RELEASE/app/deploy/rootfs/mirror-site.sh %h/.local/share/service-rootfs/state/open-ontologies-site
```

Create both state directories before starting the unit. Point Caddy at
`state/open-ontologies-site/current` and the root-side status directory.
The mirror tracks the publisher’s existing immutable release identity.
During a mount outage the last mirrored release remains readable.

## Root-side Open Ontologies log archive

For the first migration, stop the archive timer and wait for the oneshot to
exit. As root, run `migrate-archive.py /data/service-logs/open-ontologies
/var/lib/open-ontologies-log-archive` against an empty destination. This preserves
existing archives and offsets. Install `archive-logs.py` in root-owned
`/usr/local/libexec/open-ontologies/` and set the existing system unit's
`ExecStart`, `RequiresMountsFor`, and `ReadWritePaths` to use the root-side
archive path and existing root-side Caddy log directory. Keep the original unit
and archive for rollback. Start the oneshot and verify its generated
`status.json`, then re-enable the existing timer. Routine updates retain the
root-side state and do not run the migration again.

The collector reads the native engine, public API, proxy, tunnel and Caddy
journals together, plus the Caddy access logs. Its only active checkpoints
are the journal cursor and access offsets. Historical archives remain intact.
