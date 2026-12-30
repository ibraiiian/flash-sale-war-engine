#!/usr/bin/env bash
# Runs the three k6 scenarios against a release build and checks the database after each one.
# A missed threshold fails the bench at the end, once every scenario has run.
#
#   BENCH_RUNS=3        repeat every scenario
#   BENCH_PORT=8010     port for the API under test
#   BENCH_COMPOSE=0     use a running PostgreSQL (needs psql) instead of docker compose
#   BENCH_DATABASE_SERVER=postgres://user:password@host:5432
#
# Everything happens in a database of its own, flash_sale_bench, which every bench drops and creates again.
set -euo pipefail
cd "$(dirname "$0")/.."

runs=${BENCH_RUNS:-1}
port=${BENCH_PORT:-8010}
binary=target/release/flash-sale-war-engine
logs=storage/logs

server=${BENCH_DATABASE_SERVER:-postgres://postgres:password@127.0.0.1:${DB_PORT:-5432}}
database=flash_sale_bench

export DATABASE_URL=$server/$database
export BASE_URL=http://127.0.0.1:$port
export APP_ENV=local APP_DEBUG=false LOG_CHANNEL=stderr LOG_LEVEL=info LOG_FORMAT=json
export DB_CONNECTION=postgres DB_MAX_CONNECTIONS=${DB_MAX_CONNECTIONS:-50}
export CACHE_STORE=database SESSION_DRIVER=database WORKFLOW_STORE=database
export QUEUE_CONNECTION=database DB_QUEUE=bench
export DB_QUEUE_CONNECTION=background DB_WORKFLOW_CONNECTION=background
export SERVER_HOST=127.0.0.1 SERVER_PORT=$port
APP_KEY=base64:$(openssl rand -base64 32)
export APP_KEY

# Every checkout of this repository shares one build directory, which could hand us another branch's binary...
export CARGO_BUILD_BUILD_DIR='{workspace-root}/target'

failures=()
pids=()

stop_app() {
    [ ${#pids[@]} -eq 0 ] && return
    kill "${pids[@]}" 2>/dev/null || true
    wait "${pids[@]}" 2>/dev/null || true
    pids=()
}
trap stop_app EXIT

sql() {
    local target=$1
    shift

    if [ "${BENCH_COMPOSE:-1}" = 0 ]; then
        psql "$server/$target" -v ON_ERROR_STOP=1 "$@"
    else
        docker compose exec -T postgres psql -U postgres "$target" -v ON_ERROR_STOP=1 "$@"
    fi
}

start_app() {
    stop_app
    export PAYMENT_TTL_SECONDS=$1 SWEEPER_INTERVAL_SECONDS=$2

    "$binary" serve >"$logs/bench-app.log" 2>&1 & pids+=($!)
    "$binary" queue:work --concurrency=4 --sleep=1 >"$logs/bench-worker-1.log" 2>&1 & pids+=($!)
    "$binary" queue:work --concurrency=4 --sleep=1 >"$logs/bench-worker-2.log" 2>&1 & pids+=($!)
    "$binary" schedule:work >"$logs/bench-scheduler.log" 2>&1 & pids+=($!)

    for _ in $(seq 1 50); do
        curl -fsS "$BASE_URL/api/healthz" >/dev/null 2>&1 && return
        sleep 0.2
    done
    echo "The API did not become healthy, see $logs/bench-app.log" >&2
    exit 1
}

verify() {
    sql "$database" -v "expected_stock=$1" -v "expected_orders=$2" <loadtest/verify_invariant.sql
}

scenario() {
    local name=$1 stock=$2 expected_stock=$3 expected_orders=$4

    echo "== $name (run $run of $runs)"
    "$binary" seed --reset-bench --bench-stock="$stock"
    k6 run --quiet --no-usage-report "loadtest/$name.js" || failures+=("$name run $run: k6 threshold")
    verify "$expected_stock" "$expected_orders" || failures+=("$name run $run: database check")
}

if [ -n "${BENCH_DATABASE_SERVER:-}" ] && [ "${BENCH_COMPOSE:-1}" != 0 ]; then
    echo 'BENCH_DATABASE_SERVER needs BENCH_COMPOSE=0.' >&2
    exit 1
fi
command -v k6 >/dev/null || { echo 'k6 is required: https://grafana.com/docs/k6/latest/set-up/install-k6/' >&2; exit 1; }
if (exec 3<>"/dev/tcp/127.0.0.1/$port") 2>/dev/null; then
    echo "Port $port is in use, pick another one with BENCH_PORT." >&2
    exit 1
fi
# 2,000 buyers need 2,000 sockets on each side, and macOS allows 256 files by default...
if [ "$(ulimit -n)" != unlimited ] && [ "$(ulimit -n)" -lt 10240 ]; then
    ulimit -n 10240 || { echo 'Raise the file limit first: ulimit -n 10240' >&2; exit 1; }
fi

cargo build --release
[ "${BENCH_COMPOSE:-1}" = 0 ] || docker compose up -d --wait postgres
sql postgres -q -c "DROP DATABASE IF EXISTS $database WITH (FORCE)" -c "CREATE DATABASE $database"
"$binary" migrate --force

for run in $(seq 1 "$runs"); do
    start_app 300 30
    scenario checkout_war 100 0 100
    scenario double_submit 200 0 200

    start_app 10 5
    scenario expiry 100 100 100
done

if [ ${#failures[@]} -gt 0 ]; then
    printf 'FAILED %s\n' "${failures[@]}" >&2
    exit 1
fi
echo "All scenarios passed $runs time(s)."
