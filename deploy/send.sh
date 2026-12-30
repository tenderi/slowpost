#!/usr/bin/env bash
# Sends a built binary to the server's deploy/receive.sh. Used by
# .github/workflows/deploy.yml:
#   DEPLOY_HOST=user@host send.sh <binary> <commit it was built from>
# Deploys run one at a time, but CI runs can finish out of order (or be
# rerun), so an older build could follow a newer one. Right before sending,
# skip a build that isn't main's current tip, and fail if the tip can't be
# read. The binary's SHA-256 goes along, so that the server can tell a
# connection that was cut from an upload that is complete.
set -euo pipefail
bin=${1:?usage: send.sh <binary> <commit>}
sha=${2:?usage: send.sh <binary> <commit>}
host=${DEPLOY_HOST:?DEPLOY_HOST is not set}

tip=$(git ls-remote --exit-code origin refs/heads/main | cut -f1)
[[ "$tip" =~ ^[0-9a-f]{40}$ ]] || { echo "could not read main's tip (got '$tip')" >&2; exit 1; }
if [ "$tip" != "$sha" ]; then
    echo "main is at $tip, not $sha: skipping; the newer push deploys itself"
    exit 0
fi
sum=$(sha256sum "$bin" | cut -d' ' -f1)
ssh -i "${DEPLOY_KEY:-$HOME/.ssh/deploy}" -o BatchMode=yes -o StrictHostKeyChecking=yes "$host" "$sum" < "$bin"
