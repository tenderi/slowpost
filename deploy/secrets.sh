#!/usr/bin/env bash
# Keeps the server's secrets in AWS Secrets Manager, as one secret, so a new
# server can be set up from them and nothing else:
#
#   ./secrets.sh save SECRET_ID
#       On the running server. Copies the backup keys, config.toml and
#       /etc/slowpost/env (mail passwords and the bounce secret, if they're
#       kept there) into the secret, creating it the first time.
#       Run it again whenever one of them changes.
#
#   ./secrets.sh load SECRET_ID [--config]
#       On a new server, after deploy/install.sh. Puts the backup keys back
#       where restore.sh expects them. --config also puts config.toml and
#       /etc/slowpost/env in place, mail settings and all: only for the
#       forum's real server (a failover), never for a drill, which must not
#       send mail.
#
# As root, with the AWS CLI and credentials that can read or write the
# secret (an `aws login` session is enough; the server's backup key isn't
# given that right). Unset any AWS_* variables exported from restic.env
# first: they would override the login. The values never appear on the command line or in the
# output. The SLOWPOST_* variables exist for deploy/test-deploy.sh.
set -euo pipefail

etc=${SLOWPOST_ETC:-/etc}
data=${SLOWPOST_DATA:-/var/lib/slowpost}
owner=${SLOWPOST_CONFIG_OWNER:-slowpost:slowpost}
usage="usage: secrets.sh save SECRET_ID | secrets.sh load SECRET_ID [--config]"

# Each entry of the secret: name, path, mode. The last two hold the live
# mail settings, and are only written back with --config.
files=(
  "litestream.yml $etc/litestream.yml 644"
  "litestream $etc/default/litestream 600"
  "restic.env $etc/slowpost/restic.env 600"
  "restic.password $etc/slowpost/restic.password 600"
  "config.toml $data/config.toml 600"
  "env $etc/slowpost/env 600"
)

cmd=${1:-}; id=${2:-}
[ -n "$cmd" ] && [ -n "$id" ] || { echo "$usage" >&2; exit 2; }
config=no
case "$cmd ${3:-}" in
  "save ") ;;
  "load ") ;;
  "load --config") config=yes ;;
  *) echo "$usage" >&2; exit 2 ;;
esac
[ "$(id -u)" = 0 ] || { echo "run as root" >&2; exit 1; }

umask 077
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

if [ "$cmd" = save ]; then
  args=() names=()
  for f in "${files[@]}"; do
    read -r name path _ <<< "$f"
    if [ -s "$path" ]; then args+=("$name" "$path"); names+=("$name"); else echo "(not set up here, skipped: $path)"; fi
  done
  [ -s "$data/config.toml" ] || { echo "$data/config.toml is missing: nothing worth saving" >&2; exit 1; }
  python3 - "$tmp/secret.json" "${args[@]}" <<'PY'
import json, sys
out, pairs = sys.argv[1], sys.argv[2:]
secret = {pairs[i]: open(pairs[i + 1], encoding="utf-8").read() for i in range(0, len(pairs), 2)}
with open(out, "w", encoding="utf-8") as f:
    json.dump(secret, f)
PY
  if aws secretsmanager describe-secret --secret-id "$id" > /dev/null 2>&1; then
    aws secretsmanager put-secret-value --secret-id "$id" \
      --secret-string "file://$tmp/secret.json" --query VersionId --output text > /dev/null
  else
    aws secretsmanager create-secret --name "$id" \
      --description "Slowpost: backup keys and config.toml" \
      --secret-string "file://$tmp/secret.json" --query VersionId --output text > /dev/null
  fi
  echo "saved to $id: ${names[*]}"
  exit 0
fi

aws secretsmanager get-secret-value --secret-id "$id" --query SecretString --output text > "$tmp/secret.json"
mkdir "$tmp/out"
python3 - "$tmp/secret.json" "$tmp/out" <<'PY'
import json, os, sys
secret = json.load(open(sys.argv[1], encoding="utf-8"))
for name, value in secret.items():
    if "/" in name or name.startswith("."):
        continue
    with open(os.path.join(sys.argv[2], name), "w", encoding="utf-8") as f:
        f.write(value)
PY
loaded=()
for f in "${files[@]}"; do
  read -r name path mode <<< "$f"
  [ -e "$tmp/out/$name" ] || { echo "(not in the secret: $name)"; continue; }
  if [ "$name" = config.toml ] || [ "$name" = env ]; then
    if [ "$config" = no ]; then
      echo "($name left out: pass --config on the forum's real server)"
      continue
    fi
  fi
  if [ "$name" = config.toml ]; then
    [ -d "$data" ] || { echo "$data is missing: run deploy/install.sh first" >&2; exit 1; }
    install -m "$mode" "$tmp/out/$name" "$path"
    chown "$owner" "$path"
    # Tells restore.sh --failover to keep this config rather than the
    # nightly restic copy, which may be older. Only while it's unchanged.
    install -d -m 700 "$etc/slowpost"
    sha256sum < "$path" | cut -d' ' -f1 > "$etc/slowpost/config-from-secrets"
  else
    install -D -m "$mode" "$tmp/out/$name" "$path"
  fi
  loaded+=("$name")
done
echo "loaded from $id: ${loaded[*]:-nothing}"
