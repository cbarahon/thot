#!/bin/sh
set -eu
if [ "$#" -ne 2 ] || [ "$1" != "--script" ]; then
  echo "usage: check-syntax.sh --script PATH" >&2
  exit 2
fi
exec bash -n "$2"
