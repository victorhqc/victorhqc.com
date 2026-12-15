#!/bin/sh
set -eu

. "$(dirname "$0")/photo-env.sh"
[ "$#" -eq 0 ] || usage
exec cargo run --locked -p desktop-victorhqc-com ${release:+"$release"}
