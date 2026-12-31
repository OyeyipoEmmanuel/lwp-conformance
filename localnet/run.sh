#!/usr/bin/env bash
# Start a private Zcash network and run every case, including the ones that
# send transactions, against four light wallet servers.
#
#   localnet/run.sh [--json]
#
# Needs Docker, curl and Cargo. Remove the network afterwards with:
#   docker compose -f localnet/compose.yaml down
set -euo pipefail
cd "$(dirname "$0")/.."

compose() { docker compose -f localnet/compose.yaml "$@"; }
mine() { # node port, number of blocks
  curl -sf -H 'Content-Type: application/json' \
    -d "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"generate\",\"params\":[$2]}" \
    "http://127.0.0.1:$1" >/dev/null
}

cargo build --quiet --locked
runner() { cargo run --quiet --locked -- --plaintext "$@"; }

compose down >/dev/null 2>&1
compose up -d --wait zebra zebra-nu63 >&2
# Coinbase outputs need 100 blocks before they can be spent.
mine 29232 130
mine 29233 130
compose up -d >&2

# server port, node port
status=0
for pair in 29067:29232 29068:29232 29069:29232 29070:29233; do
  server="127.0.0.1:${pair%:*}"
  # A new block makes Zebra forget the transactions it refused before.
  mine "${pair#*:}" 1
  for _ in $(seq 30); do
    report=$(runner --json --timeout 3 "$server" 2>/dev/null || true)
    [[ $report =~ \"tip\":\ 1[3-9][0-9] ]] && break
    sleep 2
  done
  sleep 3
  runner --allow-send "$@" "$server" || status=$?
done
exit "$status"
