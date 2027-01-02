#!/usr/bin/env bash
# A monitor of its own for a Sunshine stream, at the size and refresh of the
# device that connects: `start` makes it, `stop` takes it away. See README.md.
#
#   VIRTUAL_NAME   what it is called, and Sunshine's `output_name`  (SUNSHINE)
#   VIRTUAL_SCALE  its scale; worked out from the size without one
#   VIRTUAL_ALONE  1 turns every other monitor off while it is there
set -euo pipefail

solium="${SOLIUM:-solium}"
name="${VIRTUAL_NAME:-SUNSHINE}"

start() {
    # Sunshine sets these from what the client asked for.
    local width="${SUNSHINE_CLIENT_WIDTH:-1920}"
    local height="${SUNSHINE_CLIENT_HEIGHT:-1080}"
    local refresh="${SUNSHINE_CLIENT_FPS:-60}"
    # 59.94 is a mode of 60.
    refresh="$(LC_ALL=C printf '%.0f' "$refresh")"
    local shorter=$((width < height ? width : height))
    local scale="${VIRTUAL_SCALE:-}"
    if [[ -z "$scale" ]]; then
        # Small screens held close: a tablet's 1600 lines are not a desk's.
        if ((shorter >= 1600)); then scale=2; elif ((shorter >= 1200)); then scale=1.5; else scale=1; fi
    fi
    local words=("$name" "${width}x${height}@$refresh" "scale=$scale")
    [[ "${VIRTUAL_ALONE:-0}" == 1 ]] && words+=(alone)
    # It is there when this returns, so Sunshine finds it in its next line.
    "$solium" msg virtual-monitor.add "${words[@]}"
}

case "${1:-}" in
    start) start ;;
    # One that is not there is what was wanted.
    stop) "$solium" msg virtual-monitor.remove "$name" || true ;;
    *) echo "usage: $0 start | stop" >&2; exit 2 ;;
esac
