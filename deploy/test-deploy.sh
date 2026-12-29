#!/usr/bin/env bash
# Tests deploy/receive.sh and deploy/send.sh without a server or GitHub:
# systemctl, curl, journalctl, git and ssh are stubs, and the "binaries" are static fixtures that record their UID if
# anything runs them (nothing in the receiver may). Needs gcc with static
# libc, sqlite3, flock and file. Run: bash deploy/test-deploy.sh
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT
mkdir -p "$T/stubs" "$T/bin" "$T/snaps"
fail() { echo "FAIL: $*" >&2; exit 1; }

# The service's state lives in files the stubs read and write.
echo active > "$T/state"
echo ok > "$T/health"
cat > "$T/stubs/systemctl" <<'EOF'
#!/usr/bin/env bash
T=$(dirname "$(dirname "$0")")
echo "$*" >> "$T/calls"
case "$1" in
  restart|start)
    if [ -e "$T/fail-next-$1" ]; then rm "$T/fail-next-$1"; echo failed > "$T/state"; exit 1; fi
    # A start "migrates": the new binary writes to the database.
    if [ -e "$T/migrate" ]; then sqlite3 "$T/forum.db" "INSERT INTO t VALUES ('migrated')"; rm "$T/migrate"; fi
    echo active > "$T/state" ;;
  stop) echo inactive > "$T/state" ;;
  is-active) cat "$T/state" ;;
  show) echo 4242 ;;
esac
EOF
cat > "$T/stubs/curl" <<'EOF'
#!/usr/bin/env bash
T=$(dirname "$(dirname "$0")")
# A binary that never gets healthy.
[ -e "$T/bad" ] && cmp -s "$T/bad" "$T/bin/slowpost" && exit 22
h=$(cat "$T/health")
[ "$h" = ok ] && { echo ok; exit 0; }
exit 22
EOF
printf '#!/bin/sh\nexit 0\n' > "$T/stubs/journalctl"
chmod +x "$T/stubs/"*

# Static fixtures, distinct by content. Running one appends its UID to $T/ran.
cat > "$T/fx.c" <<EOF
#include <stdio.h>
#include <unistd.h>
static char pad[1 << 20] = {VARIANT};
int main(void) {
    FILE *f = fopen("$T/ran", "a");
    if (f) { fprintf(f, "%d\n", (int)getuid()); fclose(f); }
    return pad[0] == 0;
}
EOF
for v in 1 2 3 4; do gcc -static -O0 -DVARIANT=$v -o "$T/fx$v" "$T/fx.c"; done
head -c 2000000 /dev/urandom > "$T/junk"

sqlite3 "$T/forum.db" "CREATE TABLE t (v TEXT); INSERT INTO t VALUES ('before')"

# receive <what arrives> [the binary that was sent, if it's another]
receive() { receive_aloud "$@" > /dev/null; }
receive_aloud() {
    local sum
    sum=$(sha256sum "${2:-$1}" | cut -d' ' -f1)
    PATH="$T/stubs:$PATH" SSH_ORIGINAL_COMMAND="${SUM-$sum}" \
    SLOWPOST_BIN="$T/bin/slowpost" SLOWPOST_DB="$T/forum.db" \
    SLOWPOST_DB_OWNER="$(id -u):$(id -g)" SLOWPOST_SNAP_DIR="$T/snaps" \
    SLOWPOST_DEPLOY_LOG="$T/log" SLOWPOST_DEPLOY_LOCK="$T/lock" \
    SLOWPOST_STABLE_WAIT=0 bash "$here/receive.sh" < "$1"
}
installed() { cmp -s "$T/bin/slowpost" "$1"; }
rows() { sqlite3 "$T/forum.db" "SELECT group_concat(v) FROM t"; }

# 1. A first install.
receive "$T/fx1" || fail "first install"
installed "$T/fx1" || fail "fx1 not installed"

# 2. The same binary again, healthy: nothing happens.
: > "$T/calls"
receive "$T/fx1" || fail "identical, healthy"
grep -q restart "$T/calls" && fail "identical binary restarted a healthy service"

# 3. The restart itself fails: roll back, start the old binary, fail.
touch "$T/fail-next-restart"
if receive "$T/fx2"; then fail "a failed restart reported success"; fi
installed "$T/fx1" || fail "previous binary not put back after a failed restart"
[ "$(cat "$T/state")" = active ] || fail "old binary not started again"
grep -q "^start slowpost" "$T/calls" || fail "no start after rollback"

# 4. The same binary as installed, but the service is down: restart it, and
#    fail if it stays unhealthy.
echo down > "$T/health"
if receive "$T/fx1"; then fail "identical but unhealthy reported success"; fi
echo ok > "$T/health"
receive "$T/fx1" || fail "identical and healthy again"

# 5. A new binary migrates the database, then fails its health check: both
#    the database and the binary go back.
touch "$T/migrate"
echo down > "$T/health"
( sleep 0.5; echo ok > "$T/health" ) &   # healthy again by the rollback's check
if receive "$T/fx3"; then fail "unhealthy deploy reported success"; fi
wait
installed "$T/fx1" || fail "previous binary not restored"
[ "$(rows)" = before ] || fail "database not restored: $(rows)"

# 6. Not an ELF: refused, nothing changes.
if receive "$T/junk"; then fail "junk accepted"; fi
installed "$T/fx1" || fail "junk replaced the binary"

# 7. A healthy new binary deploys.
receive "$T/fx4" || fail "healthy deploy"
installed "$T/fx4" || fail "fx4 not installed"
installed "$T/bin/slowpost.prev" && fail "prev is the new binary"
cmp -s "$T/bin/slowpost.prev" "$T/fx1" || fail "prev is not the old binary"

# 8. The connection is cut during the upload, or no checksum comes with it:
#    refused, nothing changes.
: > "$T/calls"
head -c -4096 "$T/fx2" > "$T/cut"
if receive "$T/cut" "$T/fx2"; then fail "half an upload accepted"; fi
if SUM='' receive "$T/fx2"; then fail "an upload without a checksum accepted"; fi
installed "$T/fx4" || fail "a refused upload replaced the binary"
grep -q restart "$T/calls" && fail "a refused upload restarted the service"
[ "$(grep -c REFUSED "$T/log")" = 3 ] || fail "refusals are missing from the log"

# 9. The sender is gone before the deploy fails: rolled back all the same.
touch "$T/migrate"
cp "$T/fx3" "$T/bad"
{ sleep 0.3; receive_aloud "$T/fx3" || true; } | true
installed "$T/fx4" || fail "no rollback after the sender had gone"
[ "$(rows)" = before ] || fail "database not restored after the sender had gone: $(rows)"
tail -1 "$T/log" | grep -q "rolled back" || fail "the rollback is missing from the log"

# 10. A link in place of the database is not followed.
mv "$T/forum.db" "$T/elsewhere.db"; ln -s "$T/elsewhere.db" "$T/forum.db"
if receive "$T/fx3"; then fail "a linked database accepted"; fi
installed "$T/fx4" || fail "deployed over a linked database"
mv "$T/elsewhere.db" "$T/forum.db"

# Through all of it, the receiver never ran an uploaded binary.
[ ! -e "$T/ran" ] || fail "the receiver executed an upload (UIDs: $(tr '\n' ' ' < "$T/ran"))"
echo "receive.sh: all checks passed"

# send.sh: only main's current tip is sent. Pushes A then B; B's CI finishes
# first and deploys, then A's finishes and must not replace it.
A=$(printf a%.0s {1..40}); B=$(printf b%.0s {1..40})
cat > "$T/stubs/git" <<'STUB'
#!/usr/bin/env bash
T=$(dirname "$(dirname "$0")")
[ -e "$T/tip" ] || exit 2
printf '%s\trefs/heads/main\n' "$(cat "$T/tip")"
STUB
cat > "$T/stubs/ssh" <<'STUB'
#!/usr/bin/env bash
T=$(dirname "$(dirname "$0")")
cat > "$T/sent"
echo "${@: -1}" > "$T/sent-sum"
STUB
chmod +x "$T/stubs/git" "$T/stubs/ssh"
send() { PATH="$T/stubs:$PATH" DEPLOY_HOST=root@forum.example.org bash "$here/send.sh" "$1" "$2" > /dev/null; }
echo "$B" > "$T/tip"
send "$T/fx2" "$B" || fail "send of main's tip"
cmp -s "$T/sent" "$T/fx2" || fail "B was not sent"
[ "$(cat "$T/sent-sum")" = "$(sha256sum "$T/fx2" | cut -d' ' -f1)" ] || fail "its checksum was not sent"
rm "$T/sent"
send "$T/fx1" "$A" || fail "a stale build should be skipped, not fail"
[ ! -e "$T/sent" ] || fail "stale build A was sent after B"
rm "$T/tip"
if send "$T/fx2" "$B" 2>/dev/null; then fail "an unreadable tip should fail closed"; fi
[ ! -e "$T/sent" ] || fail "sent without knowing main's tip"
echo "send.sh: all checks passed"

# restore.sh: a drill restores and starts Slowpost, and never starts or
# enables Litestream or the nightly backup; a failover starts both.
R="$T/restore"; mkdir -p "$R/stubs" "$R/etc/slowpost" "$R/etc/default" "$R/data"
touch "$R/etc/slowpost/restic.env" "$R/etc/default/litestream" "$R/etc/litestream.yml"
sqlite3 "$R/seed.db" "CREATE TABLE posts (b TEXT); INSERT INTO posts VALUES ('restored')"
cat > "$R/stubs/systemctl" <<STUB
#!/usr/bin/env bash
echo "\$*" >> "$R/calls"
[ -n "\$FAIL_TIMER" ] && [ "\$*" = "enable --now slowpost-backup.timer" ] && exit 1
# Which config Slowpost starts on.
[ "\$*" = "start slowpost" ] && head -n1 "$R/data/config.toml" > "$R/started-with"
exit 0
STUB
# The snapshot: the live config, with mail in and out, and one upload.
cat > "$R/stubs/restic" <<STUB
#!/usr/bin/env bash
echo "restic \$*" >> "$R/calls"
# Like a read-only key: taking the repository lock fails.
if [ "\$1" = --no-lock ]; then shift
elif [ -n "\$READ_ONLY" ]; then echo "unable to create lock" >&2; exit 1; fi
[ "\$1" = restore ] || exit 0
t="\${@: -1}"; mkdir -p "\$t/var/lib/slowpost/uploads"
printf 'base_url = "https://live"\n[mail]\nimap_host = "imap.example.org"\n' > "\$t/var/lib/slowpost/config.toml"
echo jpeg > "\$t/var/lib/slowpost/uploads/1.jpg"
STUB
cat > "$R/stubs/litestream" <<STUB
#!/usr/bin/env bash
[ "\$1" = restore ] || exit 1
out=\$(echo "\$@" | sed -E 's/.* -o ([^ ]+) .*/\1/')
cp "$R/seed.db" "\$out"
STUB
printf '#!/bin/sh\necho 0\n' > "$R/stubs/id"
printf '#!/bin/sh\nexit 0\n' > "$R/stubs/chown"
# Healthy, unless CURL_FAILS says how many checks fail first. Every check
# must carry a --max-time of 1-5 s; CURL_STALL makes each one time out
# (curl's exit 28) as a server that never answers would.
cat > "$R/stubs/curl" <<STUB
#!/usr/bin/env bash
t=\$(echo "\$*" | sed -nE 's/.*--max-time ([0-9]+).*/\\1/p')
[ -n "\$t" ] && [ "\$t" -ge 1 ] && [ "\$t" -le 5 ] || { echo "no bounded --max-time" >> "$R/curl-errors"; exit 2; }
[ -n "\$CURL_STALL" ] && exit 28
n=\$(cat "$R/curl-count" 2>/dev/null || echo 0); echo \$((n + 1)) > "$R/curl-count"
[ "\$n" -ge "\${CURL_FAILS:-0}" ] && echo ok
STUB
mkdir -p "$R/units"
chmod +x "$R/stubs/"*
restore() {
    rm -rf "$R/calls" "$R/data/forum.db" "$R/data/uploads" "$R/started-with" "$R/curl-count" "$R/units/"*
    printf 'base_url = "%s"\n' "${START_CONFIG:-https://drill}" > "$R/data/config.toml"
    # MARK: as if secrets.sh load --config had put this config in place;
    # EDITED: and someone changed it since.
    [ -n "${MARK:-}" ] && sha256sum < "$R/data/config.toml" | cut -d' ' -f1 > "$R/etc/slowpost/config-from-secrets"
    [ -n "${EDITED:-}" ] && echo '# edited' >> "$R/data/config.toml"
    PATH="$R/stubs:$PATH" SLOWPOST_DATA="$R/data" SLOWPOST_ETC="$R/etc" SLOWPOST_STAGE="$R/stage" \
        SLOWPOST_HEALTH_WAIT=2 SLOWPOST_HEALTH_PAUSE=0.2 SLOWPOST_UNIT_DIR="$R/units" \
        bash "$here/restore.sh" "$@" > "$R/out" 2>&1
}
if restore 2>/dev/null; then fail "restore.sh ran without a mode"; fi
READ_ONLY=1 restore --drill || fail "drill with a read-only key"
[ "$(grep -c '^restic --no-lock ' "$R/calls")" = 2 ] || fail "a drill took restic's lock"
[ "$(sqlite3 "$R/data/forum.db" 'SELECT b FROM posts')" = restored ] || fail "drill did not restore the database"
grep -q "^start slowpost$" "$R/calls" || fail "drill did not start slowpost"
[ "$(cat "$R/started-with")" = 'base_url = "https://drill"' ] || fail "a drill started on the backed-up config (live mail)"
[ -e "$R/data/uploads/1.jpg" ] || fail "drill did not restore the uploads"
[ ! -e "$R/stage/var/lib/slowpost/uploads" ] || fail "drill left a second copy of the uploads"
grep -q imap "$R/stage/var/lib/slowpost/config.toml" || fail "drill did not keep the backed-up config to compare"
[ "$(stat -c %a "$R/stage")" = 700 ] || fail "the staging folder is not root-only"
grep -E "^(start|enable|restart)( --now)? .*(litestream|slowpost-backup)" "$R/calls" \
    && fail "a drill started or enabled replication"
grep -q "^disable litestream" "$R/calls" || fail "drill did not disable litestream"
restore --failover --force || fail "failover"
grep -q '^restic --no-lock' "$R/calls" && fail "failover skipped restic's lock"
grep -q "^enable --now litestream$" "$R/calls" || fail "failover did not start litestream"
[ "$(cat "$R/started-with")" = 'base_url = "https://live"' ] || fail "failover did not start on the backed-up config"
[ -e "$R/data/uploads/1.jpg" ] || fail "failover did not restore the uploads"
[ ! -e "$R/stage/var/lib/slowpost/uploads" ] || fail "failover left a second copy of the uploads"
grep -q "^enable --now slowpost-backup.timer$" "$R/calls" || fail "failover did not start the nightly backup"
[ "$(grep -n 'start slowpost$' "$R/calls" | head -1 | cut -d: -f1)" -lt \
  "$(grep -n 'litestream$' "$R/calls" | tail -1 | cut -d: -f1)" ] || fail "failover replicated before slowpost was restored"
# A config from Secrets Manager (marked, unchanged) beats the nightly copy;
# a marked config that changed since does not; a drill ignores the mark.
mark="$R/etc/slowpost/config-from-secrets"
START_CONFIG=https://secrets MARK=1 restore --failover --force || fail "failover with a config from Secrets Manager"
[ "$(cat "$R/started-with")" = 'base_url = "https://secrets"' ] || fail "failover replaced the Secrets Manager config with the older nightly one"
grep -q imap "$R/stage/var/lib/slowpost/config.toml" || fail "failover did not keep the nightly config to compare"
[ ! -e "$mark" ] || fail "failover left the config mark behind"
# A failover that fails keeps the mark, so a retry still keeps that config.
if START_CONFIG=https://secrets MARK=1 CURL_FAILS=99 restore --failover --force; then fail "failover succeeded with slowpost unhealthy"; fi
[ -e "$mark" ] || fail "a failed failover removed the config mark"
cp "$R/data/config.toml" "$R/kept.toml"
rm -rf "$R/calls" "$R/data/forum.db" "$R/data/uploads" "$R/started-with" "$R/curl-count" "$R/units/"*
PATH="$R/stubs:$PATH" SLOWPOST_DATA="$R/data" SLOWPOST_ETC="$R/etc" SLOWPOST_STAGE="$R/stage" \
    SLOWPOST_HEALTH_WAIT=2 SLOWPOST_HEALTH_PAUSE=0.2 SLOWPOST_UNIT_DIR="$R/units" \
    bash "$here/restore.sh" --failover --force > "$R/out" 2>&1 || fail "retried failover"
[ "$(cat "$R/started-with")" = 'base_url = "https://secrets"' ] || fail "a retried failover replaced the Secrets Manager config"
[ ! -e "$mark" ] || fail "a successful retry left the config mark behind"
START_CONFIG=https://secrets MARK=1 EDITED=1 restore --failover --force || fail "failover with an edited config"
[ "$(cat "$R/started-with")" = 'base_url = "https://live"' ] || fail "failover kept a config changed since it was loaded"
START_CONFIG=https://secrets MARK=1 restore --drill --force || fail "drill with a marked config"
[ "$(cat "$R/started-with")" = 'base_url = "https://secrets"' ] || fail "drill did not keep its own config"
rm -f "$mark"
# Slowpost never gets healthy: both modes fail, say nothing of success,
# and failover switches on no backups. A slow start still cuts over.
for m in --drill --failover; do
    if CURL_FAILS=99 restore $m --force; then fail "restore $m succeeded with slowpost unhealthy"; fi
    grep -qi 'restored\|is up' "$R/out" && fail "restore $m announced success with slowpost unhealthy"
    grep -E "(enable|start).*(litestream|slowpost-backup)" "$R/calls" | grep -v disable \
        && fail "restore $m switched on backups with slowpost unhealthy"
done
CURL_FAILS=2 restore --failover --force || fail "failover after a slow start"
grep -q "^enable --now litestream$" "$R/calls" || fail "failover after a slow start did not start litestream"
[ -e "$R/units/slowpost-backup.timer" ] && [ -e "$R/units/slowpost-backup.service" ] \
    || fail "failover did not install the nightly backup units"
[ "$(grep -n '^daemon-reload$' "$R/calls" | cut -d: -f1)" -lt "$(grep -n 'slowpost-backup.timer$' "$R/calls" | tail -1 | cut -d: -f1)" ] \
    || fail "failover enabled the timer before daemon-reload"
# A server that accepts and never answers: the wait still ends, and fails.
start=$SECONDS
if CURL_STALL=1 timeout 20 bash -c "$(declare -f restore); R='$R' here='$here' restore --failover --force"; then
    fail "failover succeeded against a stalled health check"
fi
[ $((SECONDS - start)) -le 8 ] || fail "a stalled health check outlasted the wait"
grep -E "^enable.*(litestream|slowpost-backup)" "$R/calls" && fail "a stalled health check let failover start backups"
# The nightly backup can't start: failover fails and gives no DNS advice.
if FAIL_TIMER=1 restore --failover --force; then fail "failover succeeded without the nightly backup"; fi
grep -q "DNS record here" "$R/out" && fail "failover advised moving DNS without the nightly backup"
[ -s "$R/curl-errors" ] && fail "a health check had no bounded --max-time"
echo "restore.sh: all checks passed"

# backup-status.sh: the newest time of each backup; empty when it can't tell.
B="$T/status"; mkdir -p "$B/stubs" "$B/etc/slowpost" "$B/etc/default"
echo 'KEY=db' > "$B/etc/default/litestream"
echo 'KEY=files' > "$B/etc/slowpost/restic.env"
printf 'dbs:\n  - path: /x\n    replica:\n      url: s3://bucket/x?region=r\n' > "$B/etc/litestream.yml"
cat > "$B/stubs/litestream" <<'STUB'
#!/usr/bin/env bash
[ "$KEY" = db ] && [ "${@: -1}" = 's3://bucket/x?region=r' ] || exit 1
# As the real one does when it's given an address.
case "$*" in *-config*) echo "cannot specify a replica URL and the -config flag" >&2; exit 1 ;; esac
[ -n "$DB_DOWN" ] && { echo "no such bucket" >&2; exit 1; }
case "$*" in
  *"-level 0 "*) [ -n "$NO_LEVEL_0" ] && echo '[]' || echo '[{"timestamp":"2026-12-23T10:00:00Z"},{"timestamp":"2026-12-23T11:00:00Z"}]' ;;
  *) echo '[{"timestamp":"2026-12-22T00:00:00Z"}]' ;;
esac
STUB
cat > "$B/stubs/restic" <<'STUB'
#!/usr/bin/env bash
[ "$KEY" = files ] && [ "$1 $2" = "snapshots --no-lock" ] || exit 1
echo '[{"time":"2026-12-22T03:40:00Z"},{"time":"2026-12-23T03:40:00Z"}]'
STUB
chmod +x "$B/stubs/"*
status() { PATH="$B/stubs:$PATH" SLOWPOST_ETC="$B/etc" SLOWPOST_BACKUP_STATUS="$B/out/backups" bash "$here/backup-status.sh" 2>/dev/null; }
has() { grep -qx "$1" "$B/out/backups" || fail "backup-status: no line $1"; }
status || fail "backup-status"
has "database=2026-12-23T11:00:00Z"; has "files=2026-12-23T03:40:00Z"
grep -qE '^checked=20[0-9T:-]+Z$' "$B/out/backups" || fail "backup-status did not say when it looked"
[ "$(stat -c %a "$B/out/backups")" = 644 ] || fail "the forum can't read the backup status"
[ "$(ls "$B/out")" = backups ] || fail "backup-status left files behind"
NO_LEVEL_0=1 status; has "database=2026-12-22T00:00:00Z"
DB_DOWN=1 status; has "database="; has "files=2026-12-23T03:40:00Z"
echo "backup-status.sh: all checks passed"

# secrets.sh: save puts the backup keys and config into one secret without
# the values ever reaching the command line; load puts the keys back, and
# config.toml only with --config.
K="$T/secrets"; mkdir -p "$K/stubs" "$K/a/etc/slowpost" "$K/a/etc/default" "$K/a/data" "$K/b/data"
echo 'url: s3://bucket/litestream' > "$K/a/etc/litestream.yml"
echo 'AWS_SECRET_ACCESS_KEY=db-key' > "$K/a/etc/default/litestream"
echo 'RESTIC_REPOSITORY=s3:bucket/restic' > "$K/a/etc/slowpost/restic.env"
echo 'correct horse "battery" staple' > "$K/a/etc/slowpost/restic.password"
printf 'base_url = "https://live"\n[mail]\nsmtp_host = "smtp.example.org"\n' > "$K/a/data/config.toml"
echo 'SLOWPOST_SMTP_PASSWORD=mail-secret' > "$K/a/etc/slowpost/env"
cat > "$K/stubs/aws" <<STUB
#!/usr/bin/env bash
echo "aws \$*" >> "$K/calls"
store="$K/store.json"
arg() { local want=\$1; shift; while [ \$# -gt 0 ]; do [ "\$1" = "\$want" ] && { echo "\$2"; return; }; shift; done; }
case "\$2" in
  describe-secret) [ -e "\$store" ] ;;
  create-secret) [ -e "\$store" ] && exit 1; f=\$(arg --secret-string "\$@"); cp "\${f#file://}" "\$store"; echo v1 ;;
  put-secret-value) [ -e "\$store" ] || exit 1; f=\$(arg --secret-string "\$@"); cp "\${f#file://}" "\$store"; echo v2 ;;
  get-secret-value) [ -e "\$store" ] && cat "\$store" ;;
  *) exit 1 ;;
esac
STUB
printf '#!/bin/sh\necho 0\n' > "$K/stubs/id"
cat > "$K/stubs/chown" <<STUB
#!/bin/sh
echo "chown \$*" >> "$K/calls"
STUB
chmod +x "$K/stubs/"*
secrets() { local side=$1; shift; PATH="$K/stubs:$PATH" SLOWPOST_ETC="$K/$side/etc" SLOWPOST_DATA="$K/$side/data" \
    bash "$here/secrets.sh" "$@" > "$K/out" 2>&1; }
if secrets a save 2>/dev/null; then fail "secrets.sh ran without a secret id"; fi
if secrets a fetch slowpost/forum; then fail "secrets.sh accepted an unknown command"; fi
if secrets a save slowpost/forum --config; then fail "save accepted --config"; fi
secrets a save slowpost/forum || fail "first save: $(cat "$K/out")"
grep -q 'create-secret' "$K/calls" || fail "first save did not create the secret"
grep -qE 'db-key|horse|mail-secret' "$K/calls" "$K/out" && fail "a secret value reached the command line or the output"
grep -q "saved to slowpost/forum: litestream.yml litestream restic.env restic.password config.toml env" "$K/out" \
    || fail "save did not name what it saved: $(cat "$K/out")"
echo 'correct horse battery staple 2' > "$K/a/etc/slowpost/restic.password"
secrets a save slowpost/forum || fail "second save"
grep -q 'put-secret-value' "$K/calls" || fail "a second save did not update the secret"
# A new server: keys back in place with their modes, config left alone.
printf 'base_url = "https://drill"\n' > "$K/b/data/config.toml"
: > "$K/calls"
secrets b load slowpost/forum || fail "load: $(cat "$K/out")"
cmp -s "$K/a/etc/slowpost/restic.password" "$K/b/etc/slowpost/restic.password" || fail "load did not restore the newest restic password"
for f in litestream.yml default/litestream slowpost/restic.env; do
    cmp -s "$K/a/etc/$f" "$K/b/etc/$f" || fail "load did not restore $f"
done
[ "$(stat -c %a "$K/b/etc/default/litestream")" = 600 ] || fail "the litestream keys are not root-only"
[ "$(stat -c %a "$K/b/etc/slowpost/restic.password")" = 600 ] || fail "the restic password is not root-only"
[ "$(stat -c %a "$K/b/etc/litestream.yml")" = 644 ] || fail "litestream.yml has the wrong mode"
grep -q drill "$K/b/data/config.toml" || fail "load without --config replaced config.toml (live mail on a drill)"
[ ! -e "$K/b/etc/slowpost/env" ] || fail "load without --config wrote the mail passwords (live mail on a drill)"
grep -qE 'db-key|horse|mail-secret' "$K/out" && fail "load printed a secret value"
# The real server: --config brings the mail settings, owned by the forum.
secrets b load slowpost/forum --config || fail "load --config"
cmp -s "$K/a/data/config.toml" "$K/b/data/config.toml" || fail "load --config did not restore config.toml"
cmp -s "$K/a/etc/slowpost/env" "$K/b/etc/slowpost/env" || fail "load --config did not restore the mail passwords in /etc/slowpost/env"
[ "$(stat -c %a "$K/b/etc/slowpost/env")" = 600 ] || fail "/etc/slowpost/env is not root-only"
[ "$(stat -c %a "$K/b/data/config.toml")" = 600 ] || fail "config.toml is not private"
grep -q "^chown slowpost:slowpost $K/b/data/config.toml$" "$K/calls" || fail "config.toml not handed to the forum's user"
[ "$(cat "$K/b/etc/slowpost/config-from-secrets")" = "$(sha256sum < "$K/b/data/config.toml" | cut -d' ' -f1)" ] \
    || fail "load --config did not mark the config for restore.sh"
# Without a config there's nothing worth saving; without a secret, nothing loads.
mv "$K/a/data/config.toml" "$K/config.saved"
if secrets a save slowpost/forum; then fail "save succeeded without config.toml"; fi
rm "$K/store.json"
if secrets b load slowpost/forum; then fail "load succeeded without a secret"; fi
echo "secrets.sh: all checks passed"
