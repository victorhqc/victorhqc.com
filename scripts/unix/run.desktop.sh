#!/bin/sh
set -eu

usage() {
    echo "Usage: $0 [dev|prod] [--release]" >&2
    exit 2
}

target=
release=
for arg do
    case "$arg" in
        dev|prod)
            [ -z "$target" ] || usage
            target=$arg
            ;;
        --release)
            [ -z "$release" ] || usage
            release=$arg
            ;;
        *) usage ;;
    esac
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

CDPATH='' cd "$(dirname "$0")/../.."
export DATABASE_URL="sqlite:$PWD/api/$catalog"
export AWS_REGION=eu-central-1 SQLX_OFFLINE=true
exec cargo run --locked -p desktop ${release:+"$release"}
