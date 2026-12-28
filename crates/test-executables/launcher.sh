#!/bin/sh
# Every fake executable is a symlink to this file; the script it stands for is
# next to that symlink. Tests must never write this file: Linux refuses to
# execute a file that any process has open for writing.
IFS= read -r interpreter < "$0.script"
case $interpreter in
  '#!/bin/sh'*) ;;
  '#!'*) exec ${interpreter#??} "$0.script" "$@" ;;
esac
. "$0.script"
