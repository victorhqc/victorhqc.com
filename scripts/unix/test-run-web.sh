#!/bin/sh
set -eu

root=$(mktemp -d "${TMPDIR:-/tmp}/run-web.XXXXXX")
trap 'rm -rf "$root"' EXIT
mkdir -p "$root/scripts/unix" "$root/target/release"
scripts=$(dirname "$0")
cp "$scripts/run.web.sh" "$root/scripts/unix/"
api=$(awk -F'"' '/^base:/ {print $2}' "$scripts/../../stress-tests/benchmark.example.yml")
web=$(awk -F'"' '/^base:/ {print $2}' "$scripts/../../stress-tests/benchmark.web.example.yml")
cd "$root"
export PATH="$PWD:$PATH" WEB_INTERNAL_API_HOST=http://localhost:1234
unset WEB_REUSE_REGEXES

cat > cargo <<'EOF'
#!/bin/sh
set -eu
echo "$WEB_API_HOST http://localhost:$WEB_PORT"
echo "$WEB_INTERNAL_API_HOST $WEB_ROOT $DATABASE_URL"
echo "reuse regexes: ${WEB_REUSE_REGEXES-unset}"
echo "$*"
EOF
chmod +x cargo
cp cargo target/release/web-victorhqc-com

check_web_profile() {
    api_host=$1
    web_host=$2
    reuse=$3
    shift 3
    actual=$(scripts/unix/run.web.sh "$@")
    expected="$api_host $web_host
$api_host web/ sqlite:web/analytics.db
reuse regexes: $reuse
run --locked -p web-victorhqc-com${1:+ $1}"
    [ "$actual" = "$expected" ] || { echo "Unexpected web launch: $actual" >&2; exit 1; }
}

check_web_profile "$api" "$web" true --release
WEB_REUSE_REGEXES=false check_web_profile http://localhost:7878 http://localhost:7879 false

reject_arguments() {
    status=0
    scripts/unix/run.web.sh "$@" 2>/dev/null || status=$?
    [ "$status" -eq 2 ]
}

reject_arguments prod
reject_arguments --release --release
