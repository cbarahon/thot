#!/usr/bin/env bash
if [[ $# -ne 2 || ! $1 =~ ^-?[0-9]+([.][0-9]+)?$ || ! $2 =~ ^-?[0-9]+([.][0-9]+)?$ ]]; then
  echo 'Incorrect parameter format' >&2
  exit 1
fi
if [[ $2 == 0 || $2 == 0.0 ]]; then
  echo 'Division by 0' >&2
  exit 99
fi
awk -v a="$1" -v b="$2" 'BEGIN { printf "%.6g\n", a * b }'
