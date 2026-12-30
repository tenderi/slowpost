#!/usr/bin/env bash
# Installs a Slowpost binary sent over SSH, or rolls back. For deploying on
# every merge (docs/DEPLOYMENT.md, "Deploy on merge").
#
# Install as root:
#   install -D -m 755 deploy/receive.sh /usr/local/lib/slowpost/receive
# and pin the deploy key to it in /root/.ssh/authorized_keys:
#   restrict,command="/usr/local/lib/slowpost/receive" ssh-ed25519 AAAA... slowpost-deploy
# A leaked key can then hand the server a Slowpost binary and do nothing else.
# The binary arrives on stdin, and its SHA-256 as the command that ssh was
# given, so that half an upload is never installed.
#
# The sender can go away at any moment (a cancelled workflow, a lost
# connection). What has begun is finished all the same, rollback included.
#
# This script never runs what it receives: it runs as root, and nothing about
# the upload proves where it came from. Only the service runs the binary, as
# its own unprivileged user.
#
# Steps: check the upload (checksum, static x86-64 ELF, size); snapshot the
# database (migrations run on start, so the old binary may refuse a migrated
# database); keep the current binary as slowpost.prev; move the new one in;
# restart. The service must stay active on one PID for 30 s and answer
# /healthz. Otherwise: stop, put the database snapshot and the old binary
# back, start again, and exit 1 so the workflow fails. Writes made during
# those 30 s are lost on a rollback.
#
# Log: /var/log/slowpost-deploy.log. Snapshots: /var/backups/slowpost, newest 5.
# The SLOWPOST_* variables below exist for deploy/test-receive.sh; the
# deploy key can't set them.
set -euo pipefail

BIN=${SLOWPOST_BIN:-/usr/local/bin/slowpost}
DB=${SLOWPOST_DB:-/var/lib/slowpost/forum.db}
DB_OWNER=${SLOWPOST_DB_OWNER:-slowpost:slowpost}
SNAP_DIR=${SLOWPOST_SNAP_DIR:-/var/backups/slowpost}
LOG=${SLOWPOST_DEPLOY_LOG:-/var/log/slowpost-deploy.log}
LOCK=${SLOWPOST_DEPLOY_LOCK:-/run/lock/slowpost-deploy.lock}
HEALTH=${SLOWPOST_HEALTH_URL:-http://127.0.0.1:8080/healthz}
WAIT=${SLOWPOST_STABLE_WAIT:-5}
UNIT=slowpost

# The log file first. Writing to a sender who has gone fails, and must not
# end the script.
trap '' PIPE
log() {
    local line
    line="$(date -u '+%Y-%m-%dT%H:%M:%SZ') $*"
    echo "$line" >> "$LOG"
    echo "$line" 2>/dev/null || true
}

exec 9>"$LOCK"
flock -w 600 9 || { log "another deploy is still running"; exit 1; }

healthy() { [ "$(curl -fsS --max-time 5 "$HEALTH" 2>/dev/null)" = ok ]; }

stable() {  # active on one PID for 6 checks, and healthy
    local pid
    sleep "$WAIT"
    pid=$(systemctl show -p MainPID --value "$UNIT")
    for _ in 1 2 3 4 5; do
        sleep "$WAIT"
        [ "$(systemctl is-active "$UNIT")" = active ] || return 1
        [ "$(systemctl show -p MainPID --value "$UNIT")" = "$pid" ] || return 1
    done
    [ "$pid" != 0 ] && healthy
}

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
new_sum=$(sha256sum "$NEW" | cut -d' ' -f1)
want_sum=${SSH_ORIGINAL_COMMAND:-}
if ! [[ "$want_sum" =~ ^[0-9a-f]{64}$ ]]; then
    log "REFUSED: no SHA-256 came with the upload (deploy/send.sh sends it)"; exit 1
fi
if [ "$new_sum" != "$want_sum" ]; then
    log "REFUSED: $size bytes arrived, not the binary that was sent (${new_sum:0:12}, not ${want_sum:0:12})"; exit 1
fi
chmod 0755 "$NEW"
cur_sum=$(sha256sum "$BIN" 2>/dev/null | cut -d' ' -f1 || echo none)
if [ "$new_sum" = "$cur_sum" ]; then
    if [ "$(systemctl is-active "$UNIT")" = active ] && healthy; then
        log "identical to the running binary (${new_sum:0:12}) and healthy; nothing to do"; exit 0
    fi
    log "identical to the installed binary (${new_sum:0:12}) but not healthy; restarting it"
    if systemctl restart "$UNIT" && stable; then
        log "restarted ${new_sum:0:12}: active and healthy"; exit 0
    fi
    log "FAILED: ${new_sum:0:12} still not healthy; needs a person"; exit 1
fi

# A consistent copy of the live database, WAL included.
install -d -m 700 "$SNAP_DIR"
snap=
# The service owns the folder, and root would follow its link anywhere.
if [ -L "$DB" ]; then log "$DB is a symbolic link; not deploying"; exit 1; fi
if [ -e "$DB" ]; then
    snap=$SNAP_DIR/forum-$(date -u +%Y%m%dT%H%M%SZ)-${cur_sum:0:12}.db
    sqlite3 "$DB" ".backup '$snap'" || { log "database snapshot FAILED; not deploying"; exit 1; }
    sqlite3 "$snap" "PRAGMA integrity_check" | grep -qx ok || { log "snapshot not intact; not deploying"; exit 1; }
    # shellcheck disable=SC2012
    ls -1t "$SNAP_DIR"/forum-*.db | tail -n +6 | xargs -r rm -f
fi

had_prev=no
if [ -e "$BIN" ]; then cp -p "$BIN" "$BIN.prev"; had_prev=yes; fi
mv "$NEW" "$BIN"
log "installed $new_sum, previous ${cur_sum:0:12} kept as $(basename "$BIN").prev; restarting"
if systemctl restart "$UNIT" && stable; then
    log "deployed ${new_sum:0:12}: active and healthy"
    exit 0
fi

log "FAILED: not stable on ${new_sum:0:12}; rolling back to ${cur_sum:0:12}"
journalctl -u "$UNIT" -n 20 --no-pager >>"$LOG" 2>&1 || true
if [ "$had_prev" = no ]; then
    log "no previous binary to roll back to; needs a person"; exit 1
fi
systemctl stop "$UNIT" || true
if [ -n "$snap" ]; then
    rm -f "$DB-wal" "$DB-shm"
    install -m 640 "$snap" "$DB"
    chown -h "$DB_OWNER" "$DB"
    log "database restored from $snap"
fi
cp -p "$BIN.prev" "$BIN"
# Litestream follows the restored file as a new generation.
systemctl try-restart litestream 2>/dev/null || true
if systemctl start "$UNIT" && stable; then
    log "rolled back to ${cur_sum:0:12}: stable again"
else
    log "rollback to ${cur_sum:0:12} ALSO unhealthy; needs a person"
fi
exit 1
