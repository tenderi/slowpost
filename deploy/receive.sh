#!/usr/bin/env bash
# Installs a Slowpost binary sent over SSH, or rolls back. For deploying on
# every merge (docs/DEPLOYMENT.md, "Deploy on merge").
#
# Install as root:
#   install -D -m 755 deploy/receive.sh /usr/local/lib/slowpost/receive
# and pin the deploy key to it in /root/.ssh/authorized_keys:
#   restrict,command="/usr/local/lib/slowpost/receive" ssh-ed25519 AAAA... slowpost-deploy
# A leaked key can then hand the server a Slowpost binary and do nothing else.
# The binary arrives on stdin.
#
# Steps: check the binary (static x86-64 ELF, plausible size, runs
# --version); snapshot the database (migrations run on start, so the old
# binary may refuse a migrated database); keep the current binary as
# slowpost.prev; move the new one in; restart. The service must stay active
# on one PID for 30 s and answer /healthz. Otherwise: stop, put the database
# snapshot and the old binary back, start again, and exit 1 so the workflow
# fails. Writes made during those 30 s are lost on a rollback.
#
# Log: /var/log/slowpost-deploy.log. Snapshots: /var/backups/slowpost, newest 5.
set -euo pipefail

BIN=/usr/local/bin/slowpost
DATA=/var/lib/slowpost
DB=$DATA/forum.db
SNAP_DIR=/var/backups/slowpost
UNIT=slowpost
HEALTH=${SLOWPOST_HEALTH_URL:-http://127.0.0.1:8080/healthz}
LOG=/var/log/slowpost-deploy.log

log() { echo "$(date -u '+%Y-%m-%dT%H:%M:%SZ') $*" | tee -a "$LOG"; }

exec 9>/run/lock/slowpost-deploy.lock
flock -w 600 9 || { log "another deploy is still running"; exit 1; }

NEW=$BIN.new
trap 'rm -f "$NEW"' EXIT
# At most 200 MB from stdin.
head -c 209715200 > "$NEW"
size=$(stat -c %s "$NEW")
if [ "$size" -lt 1000000 ] || [ "$size" -ge 209715200 ]; then
    log "REFUSED: implausible size $size bytes"; exit 1
fi
if ! file -b "$NEW" | grep -q "ELF 64-bit LSB.*x86-64.*static"; then
    log "REFUSED: not a static x86-64 ELF ($(file -b "$NEW" | cut -c1-80))"; exit 1
fi
chmod 0755 "$NEW"
version=$("$NEW" --version 2>&1 | head -1) || { log "REFUSED: --version failed"; exit 1; }
new_sum=$(sha256sum "$NEW" | cut -c1-12)
cur_sum=$(sha256sum "$BIN" 2>/dev/null | cut -c1-12 || echo none)
if [ "$new_sum" = "$cur_sum" ]; then
    log "identical to the running binary ($new_sum); nothing to do"; exit 0
fi

# A consistent copy of the live database, WAL included.
install -d -m 700 "$SNAP_DIR"
snap=$SNAP_DIR/forum-$(date -u +%Y%m%dT%H%M%SZ)-$cur_sum.db
if [ -e "$DB" ]; then
    sqlite3 "$DB" ".backup '$snap'" || { log "database snapshot FAILED; not deploying"; exit 1; }
    sqlite3 "$snap" "PRAGMA integrity_check" | grep -qx ok || { log "snapshot not intact; not deploying"; exit 1; }
    # shellcheck disable=SC2012
    ls -1t "$SNAP_DIR"/forum-*.db | tail -n +6 | xargs -r rm -f
fi

stable() {  # active on one PID for 30 s, and healthy
    local pid
    sleep 5
    pid=$(systemctl show -p MainPID --value "$UNIT")
    for _ in 1 2 3 4 5; do
        sleep 5
        [ "$(systemctl is-active "$UNIT")" = active ] || return 1
        [ "$(systemctl show -p MainPID --value "$UNIT")" = "$pid" ] || return 1
    done
    [ "$pid" != 0 ] && [ "$(curl -fsS --max-time 5 "$HEALTH" 2>/dev/null)" = ok ]
}

[ -e "$BIN" ] && cp -p "$BIN" "$BIN.prev"
mv "$NEW" "$BIN"
log "installed $new_sum ($version), previous $cur_sum kept as slowpost.prev; restarting"
systemctl restart "$UNIT"
if stable; then
    log "deployed $new_sum: active and healthy"
    exit 0
fi

log "FAILED: not stable on $new_sum; rolling back to $cur_sum"
journalctl -u "$UNIT" -n 20 --no-pager >>"$LOG" 2>&1 || true
if [ ! -e "$BIN.prev" ]; then
    log "no previous binary to roll back to; needs a person"; exit 1
fi
systemctl stop "$UNIT"
if [ -e "$DB" ] && [ -e "${snap:-}" ]; then
    rm -f "$DB-wal" "$DB-shm"
    install -o slowpost -g slowpost -m 640 "$snap" "$DB"
    log "database restored from $snap"
fi
cp -p "$BIN.prev" "$BIN"
systemctl start "$UNIT"
# Litestream follows the restored file as a new generation.
systemctl try-restart litestream 2>/dev/null || true
if stable; then
    log "rolled back to $cur_sum: stable again"
else
    log "rollback to $cur_sum ALSO unhealthy; needs a person"
fi
exit 1
