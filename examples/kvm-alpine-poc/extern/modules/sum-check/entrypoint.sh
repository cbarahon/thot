#!/bin/sh
set -eu

if [ "$#" -ne 2 ] || [ "$1" != "--script" ] || [ "$2" = "" ]; then
    echo "usage: entrypoint.sh --script PATH" >&2
    exit 2
fi
exec bash "$2" 17 25
