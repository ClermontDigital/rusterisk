#!/usr/bin/env bash
# random-tests.sh [file...]: the names of the tests that try things at random, one on each line, as
# "cargo test" takes them. When one of these fails, it prints what breaks the program, and that can be
# a hole that is still open. So they run behind quietly.sh, and all others where everyone can read
# along. If it cannot tell for sure, it fails.
set -euo pipefail

if [ $# = 0 ]; then
  files=$(git grep -lE "proptest!|TestRunner|property_test" -- "*.rs") ||
    { echo "no test at random was found" >&2; exit 1; }
  while IFS= read -r file; do set -- "$@" "$file"; done <<<"$files"
fi
awk '
  function no(why) { print FILENAME ":" FNR ": " why > "/dev/stderr"; bad = 1 }
  # Tests that are in no module have a name without "::", and nothing could tell them from others.
  function is_root(file) {
    return file ~ /(^|\/)((lib|main)\.rs|src\/bin\/[^\/]*)$/ ||
      file !~ /(^|\/)src\// && file ~ /(^|\/)tests\/[^\/]*$/
  }
  FNR == 1 { after = 0 }
  # Then it was the end of a test that looked like the end of the block.
  after && NF && !/^ *\/\// { if (match($0, /[^ ]/) > after) { no("this stands further in than the block that ended above it") } after = 0 }
  /^ *proptest! *\{$/ {
    end = $0; sub(/proptest.*/, "}", end); names = is_test = 0
    if (end == "}" && is_root(FILENAME)) { no("put this into a module, such as \"mod random\"") }
    next
  }
  /proptest!|TestRunner|property_test/ && !/^ *\/\// { no("random-tests.sh knows only \"proptest! {\" on a line of its own") }
  end == "" { next }
  {
    tests = gsub(/#\[test\]/, "&")
    if (tests + is_test > 1) { no("a second test before the name of the first") }
    if (tests) {
      is_test = 1
      # Or else the end of the test looks like the end of the block.
      if (index($0, "#[test]") <= length(end)) { no("a test has to stand further in than its block") }
      sub(/^.*#\[test\]/, "")
    }
  }
  # A comment can name another test.
  is_test { sub(/\/\/.*/, "") }
  is_test && match($0, /(^|[] ])fn +[a-z0-9_]+ *\(/) {
    $0 = substr($0, RSTART, RLENGTH); sub(/^[] ]?fn +/, ""); sub(/ *\($/, "")
    print "::" $0; names++; is_test = 0; next
  }
  $0 == end { if (is_test || !names) { no("there is no test in this block, or one with a name that nobody can read") } after = length(end); end = "" }
  END { exit bad }
' "$@"
