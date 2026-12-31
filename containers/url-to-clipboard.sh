#!/bin/bash

set -f

[ -n "${1:-}" ] || exit 0

here=$(dirname "$(readlink -f "$0")")
printf '%s' "$1" | bash "$here/osc52-copy.sh" >/dev/null 2>&1

exit 0
