#!/bin/sh
# Emit every argument followed by NUL so tests can compare boundaries exactly.
for argument do
  printf '%s\000' "$argument"
done
