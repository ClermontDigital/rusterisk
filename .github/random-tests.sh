#!/usr/bin/env bash
# random-tests.sh [file...]: the names of the tests that try things at random, one on each line, as
# "cargo test" takes them. When one of these fails, it prints what breaks the program, and that can be
# a hole that is still open. So they run behind quietly.sh, and all others where everyone can read
# along.
set -euo pipefail

if [ $# = 0 ]; then
  while IFS= read -r file; do set -- "$@" "$file"; done < <(git grep -lE "proptest!|TestRunner" -- "*.rs")
fi
awk '
  function no(why) { print FILENAME ":" FNR ": " why > "/dev/stderr"; bad = 1 }
  /^ *proptest! *\{$/ { end = $0; sub(/proptest.*/, "}", end); names = 0; next }
  /proptest!|TestRunner/ && !/^ *\/\// { no("random-tests.sh knows only \"proptest! {\" on a line of its own") }
  end != "" && /#\[test\]/ { is_test = 1 }
  is_test && /^ *fn [a-z0-9_]+/ {
    sub(/^ *fn /, ""); sub(/[^a-z0-9_].*/, ""); print "::" $0; names++; is_test = 0; next
  }
  end != "" && $0 == end { if (!names) no("no test in here"); end = "" }
  END { exit bad }
' "$@"
