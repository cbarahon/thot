#!/bin/sh
set -eu

ova=
for parameter in "$@"; do
    case "$parameter" in
        ova=*) ova=${parameter#ova=} ;;
        *) printf 'unknown parameter: %s\n' "${parameter%%=*}" >&2; exit 64 ;;
    esac
done

case "$ova" in
    /work/*) ;;
    *) echo 'ova must be staged below /work' >&2; exit 64 ;;
esac
[ -f "$ova" ] && [ ! -L "$ova" ] || { echo 'ova must be a regular non-symlink file' >&2; exit 1; }
size_bytes=$(stat -c '%s' -- "$ova")
printf '{"size_bytes":%s}\n' "$size_bytes"
