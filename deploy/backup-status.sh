#!/usr/bin/env bash
# Looks at the backups in S3 and writes the time of the newest of each for the
# forum's health page (Admin → Health). Run hourly, as root, by
# slowpost-backup-status.timer. The forum can't look itself: it has no keys to
# the backups, and shouldn't. The file holds three times and nothing else; a
# time that couldn't be found is left empty, and shown as unknown.
set -uo pipefail

etc=${SLOWPOST_ETC:-/etc}
out=${SLOWPOST_BACKUP_STATUS:-/var/lib/slowpost-status/backups}

# Asks S3, not Litestream's own notes. The first level holds the changes as
# they were copied; if it's empty, any level will do.
database() (
  set -a; . "$etc/default/litestream" || exit; set +a
  url=$(sed -n 's/^ *url: *\([^ ]*\).*/\1/p' "$etc/litestream.yml" | head -n 1)
  [ -n "$url" ] || exit
  for level in 0 all; do
    t=$(timeout 120 litestream ltx -level "$level" -json "$url" | jq -r 'map(.timestamp) | max // empty')
    [ -n "$t" ] && { echo "$t"; exit; }
  done
)

files() (
  set -a; . "$etc/slowpost/restic.env" || exit; set +a
  timeout 120 restic snapshots --no-lock --tag slowpost --json | jq -r 'map(.time) | max // empty'
)

mkdir -p "$(dirname "$out")"
new=$(mktemp "$out.XXXXXX") || exit 1
trap 'rm -f "$new"' EXIT
{
  echo "database=$(database)"
  echo "files=$(files)"
  echo "checked=$(date -u +%Y-%m-%dT%H:%M:%SZ)"
} > "$new"
chmod 644 "$new"
mv "$new" "$out"
