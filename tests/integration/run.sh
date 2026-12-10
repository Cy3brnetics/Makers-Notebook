#!/bin/sh
# Integration tier: real third-party software instead of stand-ins.
#
#   tests/integration/run.sh            start services, run everything
#   tests/integration/run.sh --down     ...then stop and remove the containers
#   MN_IT_SKIP_WEB=1 tests/integration/run.sh   Rust tests only
#
# Services (compose project "mn-it", host ports 13690-18333): Mosquitto,
# SeaweedFS S3, rclone WebDAV, vsftpd-style FTP, Radicale, Spoolman, Hamlib
# rigctld (dummy rig), svnserve and Keycloak; sigrok-cli and the svn client
# run from the same tools image through tests/integration/bin/.
# Volumes are anonymous and removed by --down; nothing outside the compose
# project is pruned.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
dc() { docker compose -f "$here/compose.yaml" -p mn-it "$@"; }

echo "== starting services"
dc up -d --build --wait --wait-timeout 300 2>/dev/null || dc up -d --build

# Wait for the slow starters: S3 (then create the bucket) and Keycloak.
wait_for() { # url what
  i=0
  until curl -fsS -o /dev/null "$1" 2>/dev/null || [ "$(curl -s -o /dev/null -w '%{http_code}' "$1")" = 403 ]; do
    i=$((i + 1)); [ $i -gt 120 ] && { echo "$2 did not come up" >&2; exit 1; }
    sleep 1
  done
}
wait_for http://127.0.0.1:18333/ "SeaweedFS S3"
echo "s3.bucket.create -name mn-it" | dc exec -T s3 weed shell >/dev/null 2>&1 || true
wait_for http://localhost:18180/realms/makers/.well-known/openid-configuration "Keycloak"
wait_for http://127.0.0.1:17912/api/v1/health "Spoolman"

export MN_IT=1 CARGO_INCREMENTAL=0
cd "$root"
fail=0
for t in mn-transfer:it_services mn-inventory-io:it_spoolman mn-planner:it_radicale mn-ham:it_rigctld mn-logic:it_sigrok mn-vcs:it_svn_locks; do
  echo "== cargo test -p ${t%%:*} --test ${t#*:}"
  cargo test -q -p "${t%%:*}" --test "${t#*:}" -- --ignored || fail=1
done

if [ "${MN_IT_SKIP_WEB:-}" != 1 ]; then
  echo "== browser: real Keycloak sign-in"
  [ -x target/debug/mn-server ] || cargo build -q -p mn-server
  [ -f dist-web/index.html ] || npm run build:web
  MN_WEB_ONLY=keycloak node tests/web/run.mjs || fail=1
fi

if [ "${1:-}" = --down ]; then
  echo "== stopping services"
  dc down -v
fi
[ $fail = 0 ] && echo "== integration tier: all passed" || echo "== integration tier: FAILURES above"
exit $fail
