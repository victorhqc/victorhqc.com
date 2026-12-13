#!/bin/sh
set -eu

if [ "$#" -eq 0 ]; then
    export WEB_PORT=7879 WEB_API_HOST=http://localhost:7878
elif [ "$#" -eq 1 ] && [ "$1" = --release ]; then
    export WEB_PORT=9998 WEB_API_HOST=http://localhost:9999
else
    echo "Usage: $0 [--release]" >&2
    exit 2
fi

CDPATH='' cd "$(dirname "$0")/../.."
export RUST_LOG="api_victorhqc_com=error,web_victorhqc_com=error,core_victorhqc_com=error,sqlx::query=error"
export WEB_INTERNAL_API_HOST="$WEB_API_HOST"
export WEB_ROOT=web/
export DATABASE_URL="sqlite:web/analytics.db"
export WEB_REUSE_REGEXES="${WEB_REUSE_REGEXES:-true}"

exec cargo run --locked -p web-victorhqc-com "$@"
