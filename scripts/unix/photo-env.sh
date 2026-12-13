usage() {
    echo "Usage: $0 [dev|prod] [--release]${command_usage-}" >&2
    exit 2
}

target=
release=
while [ "$#" -gt 0 ]; do
    case "$1" in
        dev|prod)
            [ -z "$target" ] || usage
            target=$1
            ;;
        --release)
            [ -z "$release" ] || usage
            release=$1
            ;;
        *) break ;;
    esac
    shift
done

case "${target:-dev}" in
    dev)
        catalog=development.db
        export AWS_PROFILE=victorhqc-dev AWS_BUCKET_NAME=victorhqc.com-development
        ;;
    prod)
        catalog=api_victorhqc_com.db
        export AWS_PROFILE=victorhqc-prod AWS_BUCKET_NAME=victorhqc.com
        ;;
esac

CDPATH='' cd "$(dirname "$0")/../.." || exit 1
export DATABASE_URL="sqlite:$PWD/api/$catalog"
export AWS_REGION=eu-central-1 SQLX_OFFLINE=true

run_catalog_binary() {
    package=$1
    shift
    # cargo run would replace the selected catalog with the build profile's database.
    cargo build --locked -p "$package" ${release:+"$release"} </dev/null
    profile=debug
    if [ -n "$release" ]; then profile=release; fi
    exec "${CARGO_TARGET_DIR:-target}/$profile/$package" "$@"
}
