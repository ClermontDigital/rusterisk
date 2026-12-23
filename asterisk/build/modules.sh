#!/bin/sh
# Select the modules to build, and check that those are what was installed.
#
#   modules.sh select <modules.list>              (run in the source tree)
#   modules.sh check  <modules.list> <module dir>
set -eu

wanted() {
    sed -e 's/#.*//' -e 's/[[:space:]]//g' -e '/^$/d' "$1" | LC_ALL=C sort
}

case "$1" in
select)
    # OPTIONAL_API is on by default and modules rely on it. BUILD_NATIVE is
    # also on by default and must stay off: it tunes the code to the build
    # machine, and the image may run on a different CPU.
    set -- "$2" --disable-all \
        --enable OPTIONAL_API \
        --enable CORE-SOUNDS-EN-GSM \
        --enable MOH-OPSOUND-WAV
    list=$1
    shift
    for module in $(wanted "$list"); do
        set -- "$@" --enable "$module"
    done
    menuselect/menuselect "$@" menuselect.makeopts
    menuselect/menuselect --check-deps menuselect.makeopts
    ;;
check)
    installed=$(mktemp)
    expected=$(mktemp)
    find "$3" -name '*.so' -exec basename {} .so \; | LC_ALL=C sort > "$installed"
    wanted "$2" > "$expected"
    # Lines marked < were wanted but not built. Lines marked > are extra.
    if ! diff "$expected" "$installed"; then
        echo "The installed modules do not match $2" >&2
        exit 1
    fi
    rm -f "$installed" "$expected"
    ;;
*)
    echo "Unknown command: $1" >&2
    exit 2
    ;;
esac
