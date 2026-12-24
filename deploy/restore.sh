#!/usr/bin/env bash
# Rebuilds an instance from S3, as root. Two modes, and you must pick one:
#
#   ./restore.sh --drill [--force]
#       A restore test on a throwaway server. Restores the database and
#       uploads and starts Slowpost on the fresh install's own config, so the
#       copy sends no mail and never reads the real forum's inbox. The backed-up
#       config is left in $stage, root-only, to compare. Litestream and the
#       nightly restic backup are never started: the copy must not write into
#       the real forum's backups, where a second writer can make later
#       restores fail. Use read-only credentials for it if you can: a drill
#       reads restic's repository with --no-lock, because a read-only key
#       can't write restic's lock. Don't run it while the live server's
#       nightly backup is pruning.
#
#   ./restore.sh --failover [--force]
#       The real forum's server is gone and this one replaces it. Only after
#       the old server has stopped for good: restores, puts the backed-up
#       config in place, starts Slowpost, then starts Litestream and the
#       nightly backup from here.
#
# --force replaces an existing database. Before running it:
#   - deploy/install.sh has been run (binary, user, systemd unit);
#   - litestream (with deploy/litestream-env.conf) and restic are installed;
#   - /etc/litestream.yml, /etc/default/litestream, /etc/slowpost/restic.env
#     and /etc/slowpost/restic.password are in place (copies of the old ones,
#     e.g. from deploy/secrets.sh load). A failover keeps a config.toml that
#     `secrets.sh load --config` put in place, instead of the nightly copy.
# The SLOWPOST_* variables below exist for deploy/test-deploy.sh.
set -euo pipefail

data=${SLOWPOST_DATA:-/var/lib/slowpost}
etc=${SLOWPOST_ETC:-/etc}
stage=${SLOWPOST_STAGE:-/root/slowpost-restored}
health=${SLOWPOST_HEALTH_URL:-http://127.0.0.1:8080/healthz}
wait_s=${SLOWPOST_HEALTH_WAIT:-30}
pause=${SLOWPOST_HEALTH_PAUSE:-1}
units=${SLOWPOST_UNIT_DIR:-/etc/systemd/system}
here=$(cd "$(dirname "$0")" && pwd)
db=$data/forum.db
# Where the backed-up files sit inside a restic snapshot (the live paths).
snap=/var/lib/slowpost
usage="usage: restore.sh --drill|--failover [--force]"

mode= force=no
for arg in "$@"; do
  case "$arg" in
    --drill) mode=drill ;;
    --failover) mode=failover ;;
    --force) force=yes ;;
    *) echo "$usage" >&2; exit 2 ;;
  esac
done
[ -n "$mode" ] || { echo "$usage" >&2; exit 2; }
[ "$(id -u)" = 0 ] || { echo "run as root" >&2; exit 1; }
if [ "$mode" = drill ] && [ ! -e "$data/config.toml" ]; then
  echo "$data/config.toml is missing: run deploy/install.sh first, so the drill has its own config" >&2
  exit 1
fi
if [ -e "$db" ] && [ "$force" = no ]; then
  echo "$db already exists; rerun with --force to replace it" >&2
  exit 1
fi

# Nothing on this server may replicate while it restores, or during a drill.
systemctl stop slowpost litestream slowpost-backup.timer 2>/dev/null || true
if [ "$mode" = drill ]; then
  systemctl disable litestream slowpost-backup.timer 2>/dev/null || true
fi

echo "== uploads and config (restic)"
set -a; . "$etc/slowpost/restic.env"; set +a
# A drill only reads, and may hold a read-only key, which can't create
# restic's lock. A failover is the new writer and locks normally.
lock=()
[ "$mode" = drill ] && lock=(--no-lock)
restic "${lock[@]}" snapshots --tag slowpost --latest 1
# Into a root-only staging folder, never straight over the live paths: a
# drill must not pick up the real config (mail in and out, the real address).
rm -rf "$stage"; mkdir -m 700 "$stage"
restic "${lock[@]}" restore latest --tag slowpost --target "$stage"
# Moved, not copied: one copy of the images fits where two might not. On
# the same filesystem this is only a rename.
rm -rf "$data/uploads"
mv "$stage$snap/uploads" "$data/uploads"
# A config that deploy/secrets.sh load --config put in place, still as it
# left it, is kept: it may be newer than the nightly copy.
from_secrets=no
mark="$etc/slowpost/config-from-secrets"
if [ -e "$mark" ] && [ -e "$data/config.toml" ] \
   && [ "$(sha256sum < "$data/config.toml" | cut -d' ' -f1)" = "$(cat "$mark")" ]; then
  from_secrets=yes
fi
if [ "$mode" = failover ] && [ "$from_secrets" = yes ]; then
  echo "(kept the config.toml from Secrets Manager; the nightly copy is in $stage$snap)"
elif [ "$mode" = failover ]; then
  install -m 600 "$stage$snap/config.toml" "$data/config.toml"
else
  echo "(drill: kept this server's config.toml; the backed-up one is in $stage$snap)"
fi

echo "== database (litestream)"
rm -f "$db" "$db-wal" "$db-shm"
set -a; [ -e "$etc/default/litestream" ] && . "$etc/default/litestream"; set +a
litestream restore -config "$etc/litestream.yml" -o "$db" "$db"
sqlite3 "$db" 'PRAGMA integrity_check;' 2>/dev/null || echo "(sqlite3 not installed; skipping the integrity check)"

chown -R slowpost:slowpost "$data"
chmod 600 "$data/config.toml"
systemctl start slowpost
# Nothing replicates, and nobody is told to move DNS, until Slowpost
# answers: it can start and then exit, on a failed migration for example.
# One deadline for the whole wait; each check gets at most what is left
# (and 5 s), so a server that accepts and never answers can't hang it.
up=no
deadline=$((SECONDS + wait_s))
while [ "$SECONDS" -lt "$deadline" ]; do
  left=$((deadline - SECONDS)); [ "$left" -gt 5 ] && left=5
  if curl -fsS --max-time "$left" "$health" > /dev/null 2>&1; then up=yes; break; fi
  sleep "$pause"
done
if [ "$up" = no ]; then
  echo "slowpost did not become healthy: see journalctl -u slowpost. Nothing was switched on." >&2
  exit 1
fi
echo "slowpost is up"
if [ "$mode" = failover ]; then
  # A new server has no nightly-backup units yet: install them from the
  # release this script came with. restic's repository and password are the
  # ones copied over, so nothing is initialised again.
  install -m 644 "$here/slowpost-backup.service" "$here/slowpost-backup.timer" "$units/"
  systemctl daemon-reload
  if ! systemctl enable --now litestream || ! systemctl enable --now slowpost-backup.timer; then
    echo "slowpost is up, but its backups did not start: fix them before moving DNS here." >&2
    exit 1
  fi
fi
if [ "$mode" = drill ]; then
  echo "Restored for a drill. Litestream and the nightly backup stay off here."
  echo "Sign in and check the newest posts and a few images, then delete this server."
else
  # Only now: a retry after a failure must still keep that config.
  [ "$from_secrets" = yes ] && rm -f "$mark"
  echo "Restored, and replicating from this server. Move the DNS record here."
fi
