#!/bin/bash
set -euo pipefail
dest=$1
source_root=/data/service-sites/open-ontologies
if ! mountpoint -q /data; then
    exit 0
fi
source=$(realpath -e "$source_root/current")
id=${source##*/}
[[ "$source" = "$source_root/releases/$id" && "$id" =~ ^[a-f0-9]{40}$ ]]
exec 9>"$dest/.publish.lock"
flock -x 9
if [[ ! -d "$dest/releases/$id" ]]; then
    incoming=$(mktemp -d "$dest/releases/.incoming.XXXXXXXX")
    rsync -a "$source/" "$incoming/"
    mv -T "$incoming" "$dest/releases/$id"
fi
if [[ $(readlink "$dest/current" || :) != "releases/$id" ]]; then
    rm -f "$dest/.next"
    ln -s "releases/$id" "$dest/.next"
    mv -Tf "$dest/.next" "$dest/current"
fi
