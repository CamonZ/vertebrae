#!/bin/sh
# Stand-in for vtb-daemon, launched through a symlink that each test creates.
# It runs the script the test wrote next to that symlink. Tests must never write
# this file: Linux refuses to execute a file that any process has open for
# writing, and a child forked by a parallel test inherits such a handle.
. "$0.script"
