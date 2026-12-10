#!/bin/sh
set -eu
cd "$(dirname "$0")"
case "${1:-}" in
    setup|deploy|https) playbook=$1; shift ;;
    *) echo "Usage: $0 setup|deploy|https [ansible-playbook options]" >&2; exit 2 ;;
esac
exec ansible-playbook -i inventory/droplet.yml "playbooks/$playbook.yml" "$@"
