#!/bin/sh
set -eu

. "$(dirname "$0")/photo-env.sh"
[ "$#" -eq 0 ] || usage
export ROCKET_DATABASE_URL="$DATABASE_URL"
run_catalog_binary api-victorhqc-com
