#!/bin/sh
# Prove that check-dialplan.sh accepts the real dialplan and catches mistakes.
#
#   tests/check-dialplan.sh <check-dialplan.sh> <extensions.conf>
set -eu
check=$1
real=$2
work=$(mktemp -d)
trap 'rm -r "$work"' EXIT
failed=0

"$check" "$real" || { echo "FAILED: the real dialplan is refused"; failed=1; }

# caught WHAT LINE CONTEXT: add a line to a context, and expect a refusal.
caught() {
    awk -v add="$2" -v context="[$3]" '{ print } $0 == context { print add }' "$real" > "$work/bad.conf"
    if cmp -s "$real" "$work/bad.conf"; then
        echo "FAILED: there is no context [$3]"
        failed=1
    elif "$check" "$work/bad.conf" 2> /dev/null; then
        echo "FAILED: not caught: $1"
        failed=1
    fi
}

caught "no options" 'exten => 5,1,Dial(PJSIP/a,30)' extensions
caught "forwarding not ignored" 'exten => 5,1,Dial(PJSIP/a,30,b(limit-duration^s^1))' extensions
caught "an i that is not the option" 'exten => 5,1,Dial(PJSIP/a,30,U(i)b(limit-duration^s^1))' extensions
caught "no time limit" 'exten => 5,1,Dial(PJSIP/a,30,i)' extensions
# shellcheck disable=SC2016  # Asterisk expands it, not the shell.
caught "options in a variable" 'exten => 5,1,Dial(PJSIP/a,30,${OPTIONS})' extensions
caught "another way to dial" 'exten => 5,1,RetryDial(a,1,1,PJSIP/a,30,i)' extensions
caught "a limit on an emergency call" 'exten => s,2,Dial(PJSIP/a,30,L(5000))' emergency-call
caught "a timeout on an emergency call" 'exten => s,2,Set(TIMEOUT(absolute)=60)' emergency-call
caught "a trunk for transfers" 'include => trunks' restricted-transfer
caught "a trunk for transfers at some hours" 'include => trunks,9:00-17:00,mon-fri,*,*' restricted-transfer
caught "a trunk for forwards" 'include=trunks' restricted-forward
caught "emergency numbers for forwards" 'include => emergency' restricted-forward
caught "a number for transfers" 'exten => _0X.,1,NoOp()' restricted-transfer
caught "a trunk behind the extensions" 'include => trunks' extensions
caught "a trunk behind the transfers" 'include => trunks' transferred-calls
caught "a file that is not checked" '#include trunks.conf' extensions
caught "a template" '[restricted-forward](trunks)' restricted-forward

[ "$failed" -eq 0 ] && echo "check-dialplan: passed"
exit "$failed"
