#!/bin/sh
# Stop the build if a Dial in the dialplan has lost the options that contain it.
#
#   check-dialplan.sh <extensions.conf>
#
# Every Dial needs two options:
#   i                      Ignore forwarding set on the phone. A phone may name
#                          any context, so it could reach a trunk.
#   b(limit-duration^s^1)  Count the called phone, and end its call in time.
#
# Emergency routes, which are the contexts whose names start with "emergency",
# must not have any time limit instead.
set -eu

awk '
function fail(why) {
    printf "%s:%d: [%s] %s\n    %s\n", FILENAME, FNR, context, why, $0
    bad = 1
}

# The options of the Dial that starts text: its third argument, or "".
function options(text,    i, c, depth, commas, out) {
    for (i = index(text, "("); i <= length(text); i++) {
        c = substr(text, i, 1)
        if (c ~ /[({\[]/) depth++
        if (c ~ /[)}\]]/ && --depth == 0) break
        if (c == "," && depth == 1) commas++
        else if (commas == 2) out = out c
    }
    return out
}

{ line = $0; sub(/(^|[^\\]);.*/, "", line) }
line ~ /^[ \t]*$/ { next }

line ~ /^[ \t]*\[/ {
    context = line
    sub(/^[ \t]*\[/, "", context)
    sub(/\].*/, "", context)
    next
}

{
    lower = tolower(line)
    emergency = context ~ /^emergency/
    if (lower ~ /(retrydial|[^a-z]exec|tryexec|execif)[ \t]*\(/)
        fail("Use Dial itself, so that this check can read its options")
    if (emergency && lower ~ /limit-duration/)
        fail("An emergency call must not have a time limit")
    if (emergency && lower ~ /timeout\(absolute\)=/ && lower !~ /timeout\(absolute\)=0\)/)
        fail("An emergency call must not have a time limit")
    if (!match(lower, /(^|[^a-z])dial[ \t]*\(/)) next

    dials++
    flags = given = options(substr(line, RSTART))
    # Leave only the letters: take out what is in brackets, innermost first.
    while (gsub(/\([^()]*\)/, "", flags)) {}
    if (emergency) {
        if (flags ~ /[LS]/) fail("An emergency call must not have a time limit")
        next
    }
    if (flags ~ /\$/) fail("Write the options of Dial out in full")
    if (flags !~ /i/) fail("Dial needs the option i")
    if (index(given, "b(limit-duration^s^1)") == 0)
        fail("Dial needs the option b(limit-duration^s^1)")
}

END {
    if (!dials) { print FILENAME ": no Dial found, so this check is broken"; bad = 1 }
    exit bad
}' "$1" >&2
