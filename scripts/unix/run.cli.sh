#!/bin/sh
set -eu

command_usage=" [--] <command> [args...]"
. "$(dirname "$0")/photo-env.sh"
if [ "${1-}" = -- ]; then shift; fi
run_catalog_binary cli-victorhqc-com "$@"
