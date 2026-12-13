#!/bin/sh
set -eu

root=$(mktemp -d "${TMPDIR:-/tmp}/run-api.XXXXXX")
trap 'rm -rf "$root"' EXIT
mkdir -p "$root/scripts/unix" "$root/target/debug" "$root/target/release"
scripts=$(dirname "$0")
cp "$scripts/run.api.sh" "$scripts/photo-env.sh" "$root/scripts/unix/"
cd "$root"

cat > cargo <<'EOF'
#!/bin/sh
set -eu
[ "$SQLX_OFFLINE" = true ]
echo "$*"
EOF
cat > target/debug/api-victorhqc-com <<'EOF'
#!/bin/sh
set -eu
[ "$DATABASE_URL" = "$ROCKET_DATABASE_URL" ]
echo "$0 $ROCKET_DATABASE_URL $AWS_PROFILE $AWS_BUCKET_NAME $AWS_REGION"
EOF
chmod +x cargo target/debug/api-victorhqc-com
cp target/debug/api-victorhqc-com target/release/
export PATH="$PWD:$PATH" CARGO_TARGET_DIR="$PWD/target"

switch_api_environments_for_manual_testing() {
    profile=$1
    catalog=$2
    aws=$3
    bucket=$4
    shift 4
    flag=
    if [ "$profile" = release ]; then flag=' --release'; fi
    actual=$(scripts/unix/run.api.sh "$@")
    expected="build --locked -p api-victorhqc-com$flag
$PWD/target/$profile/api-victorhqc-com sqlite:$PWD/api/$catalog $aws $bucket eu-central-1"
    [ "$actual" = "$expected" ] || { echo "Unexpected API target for $*" >&2; exit 1; }
}

switch_api_environments_for_manual_testing debug development.db victorhqc-dev victorhqc.com-development
switch_api_environments_for_manual_testing debug development.db victorhqc-dev victorhqc.com-development dev
switch_api_environments_for_manual_testing release development.db victorhqc-dev victorhqc.com-development --release
switch_api_environments_for_manual_testing debug api_victorhqc_com.db victorhqc-prod victorhqc.com prod
switch_api_environments_for_manual_testing release api_victorhqc_com.db victorhqc-prod victorhqc.com --release prod
switch_api_environments_for_manual_testing release api_victorhqc_com.db victorhqc-prod victorhqc.com prod --release
