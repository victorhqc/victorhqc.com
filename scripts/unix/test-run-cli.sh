#!/bin/sh
set -eu

root=$(mktemp -d "${TMPDIR:-/tmp}/run-cli.XXXXXX")
trap 'rm -rf "$root"' EXIT
mkdir -p "$root/scripts/unix" "$root/target/debug" "$root/target/release"
scripts=$(dirname "$0")
cp "$scripts/run.cli.sh" "$scripts/photo-env.sh" "$root/scripts/unix/"
cd "$root"
export PATH="$PWD:$PATH" CARGO_TARGET_DIR="$PWD/target"

cat > cargo <<'EOF'
#!/bin/sh
set -eu
if IFS= read -r line; then
    echo "Build consumed CLI input: $line" >&2
    exit 1
fi
echo "$*"
EOF
cat > target/debug/cli-victorhqc-com <<'EOF'
#!/bin/sh
set -eu
echo "$0 $DATABASE_URL $AWS_PROFILE $AWS_BUCKET_NAME"
printf '<%s>\n' "$@"
cat
EOF
chmod +x cargo target/debug/cli-victorhqc-com
cp target/debug/cli-victorhqc-com target/release/

forward_cli_arguments_and_stdin() {
    actual=$(printf 'Night walk\nstreet,film\n' | scripts/unix/run.cli.sh create --source 'My photo.jpg')
    expected="build --locked -p cli-victorhqc-com
$PWD/target/debug/cli-victorhqc-com sqlite:$PWD/api/development.db victorhqc-dev victorhqc.com-development
<create>
<--source>
<My photo.jpg>
Night walk
street,film"
    [ "$actual" = "$expected" ] || { echo "Unexpected CLI invocation: $actual" >&2; exit 1; }
}

separate_launcher_options_from_cli_values() {
    actual=$(scripts/unix/run.cli.sh prod --release -- edit --id abc --title dev --description "" </dev/null)
    expected="build --locked -p cli-victorhqc-com --release
$PWD/target/release/cli-victorhqc-com sqlite:$PWD/api/api_victorhqc_com.db victorhqc-prod victorhqc.com
<edit>
<--id>
<abc>
<--title>
<dev>
<--description>
<>"
    [ "$actual" = "$expected" ] || { echo "Unexpected CLI invocation: $actual" >&2; exit 1; }
}

forward_cli_arguments_and_stdin
separate_launcher_options_from_cli_values
