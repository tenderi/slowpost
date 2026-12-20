#!/usr/bin/env bash
# Rebuilds an instance from S3 on a fresh server, as root. Before running it:
#   - deploy/install.sh has been run (binary, user, systemd unit);
#   - litestream (with deploy/litestream-env.conf) and restic are installed;
#   - /etc/litestream.yml, /etc/default/litestream, /etc/slowpost/restic.env
#     and /etc/slowpost/restic.password are in place (copies of the old ones).
# Usage: ./restore.sh [--force]   (--force replaces an existing database)
set -euo pipefail

data=/var/lib/slowpost
db=$data/forum.db
[ "$(id -u)" = 0 ] || { echo "run as root" >&2; exit 1; }
if [ -e "$db" ] && [ "${1:-}" != "--force" ]; then
  echo "$db already exists; rerun with --force to replace it" >&2
  exit 1
fi

systemctl stop slowpost litestream 2>/dev/null || true

echo "== uploads and config (restic)"
set -a; . /etc/slowpost/restic.env; set +a
restic snapshots --tag slowpost --latest 1
restic restore latest --tag slowpost --target /

echo "== database (litestream)"
rm -f "$db" "$db-wal" "$db-shm"
set -a; [ -e /etc/default/litestream ] && . /etc/default/litestream; set +a
litestream restore -config /etc/litestream.yml -o "$db" "$db"
sqlite3 "$db" 'PRAGMA integrity_check;' 2>/dev/null || echo "(sqlite3 not installed; skipping the integrity check)"

chown -R slowpost:slowpost "$data"
chmod 600 "$data/config.toml"
systemctl start slowpost
systemctl enable --now litestream
sleep 1
curl -fsS http://127.0.0.1:8080/healthz && echo " — slowpost is up"
echo "Restored. Sign in and check the newest posts and a few images."
