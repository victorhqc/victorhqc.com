#!/bin/sh
set -eu

usage() {
    echo "Usage: $0 [dev|prod]" >&2
    exit 2
}

[ "$#" -le 1 ] || usage
case "${1-dev}" in
    dev) catalog=development.db ;;
    prod) catalog=api_victorhqc_com.db ;;
    *) usage ;;
esac

CDPATH='' cd "$(dirname "$0")/../.."
exec sqlx database setup --source core/migrations --database-url "sqlite:$PWD/api/$catalog"
