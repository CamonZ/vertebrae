#!/bin/bash
set -euo pipefail

links=$(otool -L "${1:?expected the packaged GUI executable}")
# Skip the executable header. Allow macOS libraries and bundle-relative links.
awk '
  NR == 1 { next }
  /^[[:space:]]+(\/System\/Library\/|\/usr\/lib\/|@(rpath|loader_path|executable_path)\/)/ { allowed++; next }
  { print "Unexpected GUI dependency: " $0 > "/dev/stderr"; failed = 1 }
  END { exit (failed || !allowed) }
' <<< "$links"
