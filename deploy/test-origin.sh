#!/bin/sh
set -eu

ip=${1:?usage: sh deploy/test-origin.sh IP [http|https]}
scheme=${2:-http}
case "$scheme" in
    http) port=80 ;;
    https) port=443 ;;
    *) exit 2 ;;
esac

get() {
    curl --fail --silent --show-error --max-time 30 --resolve "$1:$port:$ip" "$scheme://$1$2"
}

test "$(get api.victorhqc.com /)" = 'Hello, world!'
for host in victorhqc.com www.victorhqc.com; do
    page=$(get "$host" /)
    printf '%s' "$page" | grep -q 'Victor Quiroz Castro'
    css=$(get "$host" /static/styles.min.css)
    test -n "$css"
done
gallery=$(get victorhqc.com /photography)
image=$(printf '%s' "$gallery" | python3 -c 'import html, sys; print(html.unescape(sys.stdin.read()))' |
    grep -oE 'https://api\.victorhqc\.com/v1/images/[[:alnum:]-]+/[[:alnum:]-]+' | sed -n '1p')
test -n "$image"
get api.victorhqc.com "${image#https://api.victorhqc.com}" >/dev/null
