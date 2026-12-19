#!/usr/bin/env bash
# Installs Slowpost on a Debian or Ubuntu server, as root:
#   ./install.sh /path/to/slowpost forum.example.org
# Safe to run again: it upgrades the binary and keeps the existing config.
set -euo pipefail

bin=${1:?usage: install.sh <slowpost binary> <domain>}
domain=${2:?usage: install.sh <slowpost binary> <domain>}
here=$(cd "$(dirname "$0")" && pwd)
data=/var/lib/slowpost

[ "$(id -u)" = 0 ] || { echo "run as root" >&2; exit 1; }
"$bin" --version >/dev/null

id slowpost >/dev/null 2>&1 || useradd --system --home-dir "$data" --shell /usr/sbin/nologin slowpost
install -d -o slowpost -g slowpost -m 750 "$data" "$data/uploads"
install -m 755 "$bin" /usr/local/bin/slowpost.new
mv /usr/local/bin/slowpost.new /usr/local/bin/slowpost

if [ ! -e "$data/config.toml" ]; then
  sed -e "s|https://forum.example.org|https://$domain|" "$here/../config.example.toml" > "$data/config.toml"
  chown slowpost:slowpost "$data/config.toml"
  chmod 600 "$data/config.toml"
  echo "wrote $data/config.toml: add the [mail] section before inviting anyone"
fi

install -d -m 755 /etc/slowpost
install -m 644 "$here/slowpost.service" /etc/systemd/system/slowpost.service
systemctl daemon-reload
systemctl enable slowpost >/dev/null
systemctl restart slowpost
sleep 1
systemctl --no-pager --lines=5 status slowpost || true
echo
echo "Next: Caddy (deploy/Caddyfile), backups (docs/DEPLOYMENT.md), then"
echo "  sudo -u slowpost slowpost --config $data/config.toml invite --admin"
