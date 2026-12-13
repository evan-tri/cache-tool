#!/usr/bin/env bash
# Smoke test for the Docker image and the monitoring stack.
#
# 1. Builds the cache-server image and reports its size.
# 2. Runs it the way the README does (ports published on loopback only) and
#    drives it with the real cache-tool client: a build is uploaded, the local
#    cache is wiped, and the next run must be a remote hit.
# 3. Checks the container runs as uid 10001 and its /metrics reflects that
#    traffic.
# 4. Starts monitoring/docker-compose.yml and checks that Grafana provisions the
#    dashboard and the Prometheus datasource, and that Prometheus accepts every
#    query in the dashboard.
#
# Step 4 does not check that Prometheus scrapes the server: the compose file
# targets host.docker.internal, which would need the metrics port open beyond
# loopback.
#
# Needs Docker with the compose plugin, curl, jq, and a release build of
# cache-tool (cargo build --release). Uses host ports 50051, 9100, 9090, 3000.

set -u

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
CT="$ROOT/target/release/cache-tool"
IMAGE="cache-server:smoke"
NAME="cache-server-smoke"
KEY="smoke-test-key"
COMPOSE=(docker compose -f "$ROOT/monitoring/docker-compose.yml" -p cache-smoke)
WORK="$(mktemp -d)"

cleanup() {
  docker rm -f "$NAME" >/dev/null 2>&1
  "${COMPOSE[@]}" down >/dev/null 2>&1
  rm -rf "$WORK"
}
trap cleanup EXIT

pass=0; fail=0
check() {
  if [ "$2" = "$3" ]; then
    printf '  PASS  %s\n' "$1"; pass=$((pass + 1))
  else
    printf '  FAIL  %s\n         got [%s] want [%s]\n' "$1" "$2" "$3"; fail=$((fail + 1))
  fi
}

# Wait up to 60 s for a URL to answer with a 2xx.
wait_for() {
  for _ in $(seq 1 120); do
    curl -sf -o /dev/null "$@" && return 0
    sleep 0.5
  done
  return 1
}

# Value of one exposition line from /metrics, or "absent".
metric() {
  curl -s http://127.0.0.1:9100/metrics \
    | awk -v name="$1" '$1 == name { print $2; found = 1 } END { if (!found) print "absent" }'
}

echo "docker smoke test"
echo

if ! docker build -t "$IMAGE" "$ROOT" >"$WORK/build.log" 2>&1; then
  echo "docker build failed:"
  tail -40 "$WORK/build.log"
  exit 1
fi
size=$(docker image inspect -f '{{.Size}}' "$IMAGE")
echo "  image size: $((size / 1000000)) MB ($size bytes)"

docker run -d --name "$NAME" \
  -p 127.0.0.1:50051:50051 -p 127.0.0.1:9100:9100 \
  -e CACHE_SERVER_API_KEY="$KEY" \
  "$IMAGE" --addr 0.0.0.0:50051 --metrics-addr 0.0.0.0:9100 >/dev/null

wait_for http://127.0.0.1:9100/metrics
check "container serves /metrics" "$?" "0"
check "container runs as uid 10001" "$(docker exec "$NAME" id -u)" "10001"

export CACHE_TOOL_API_KEY="$KEY"
mkdir -p "$WORK/proj" && cd "$WORK/proj" || exit 1
echo "fn main() {}" > main.rs && echo "payload from docker" > input.txt
run() {
  "$CT" --outputs out.txt --cache-dir "$WORK/cache" --remote http://127.0.0.1:50051 \
    -- cp input.txt out.txt 2>&1
}

run >/dev/null
rm -rf "$WORK/cache" out.txt
out=$(run)
check "remote hit from the container" "$(echo "$out" | grep -c 'remote hit')" "1"
check "output restored from the container" "$(cat out.txt 2>/dev/null)" "payload from docker"

check "metrics count the upload" "$(metric 'cache_requests_total{method="put",result="ok"}')" "1"
check "metrics count the remote hit" "$(metric 'cache_requests_total{method="get",result="hit"}')" "1"
check "metrics count one stored blob" "$(metric cache_stored_blobs)" "1"

docker rm -f "$NAME" >/dev/null

echo
echo "monitoring stack"
echo

"${COMPOSE[@]}" up -d --quiet-pull >/dev/null 2>&1 || { echo "docker compose up failed"; exit 1; }

wait_for http://127.0.0.1:3000/api/health
check "grafana is up" "$?" "0"
wait_for http://127.0.0.1:9090/-/ready
check "prometheus is up" "$?" "0"

# Provisioning runs during Grafana startup; allow a moment after /api/health.
wait_for -u admin:admin http://127.0.0.1:3000/api/dashboards/uid/cache-server
title=$(curl -s -u admin:admin http://127.0.0.1:3000/api/dashboards/uid/cache-server | jq -r '.dashboard.title')
check "grafana provisions the dashboard" "$title" "cache-server"

ds=$(curl -s -u admin:admin http://127.0.0.1:3000/api/datasources/uid/prometheus/health | jq -r '.status')
check "grafana reaches prometheus" "$ds" "OK"

# Every panel query must parse and evaluate. A bad metric name only yields an
# empty result, so this catches syntax errors, not typos in names.
while IFS= read -r expr; do
  status=$(curl -s http://127.0.0.1:9090/api/v1/query --data-urlencode "query=$expr" | jq -r '.status')
  check "query ok: ${expr:0:60}" "$status" "success"
done < <(jq -r '.panels[].targets[].expr' "$ROOT/monitoring/grafana/dashboards/cache-server.json")

echo
echo "passed=$pass failed=$fail"
[ "$fail" -eq 0 ]
