#!/usr/bin/env bash
# Run by a person logged into a free VT. Never switches VTs itself.
#
# HDR on a real monitor (#248, #249, #250). Nested cannot show any of it, and
# whether a driver and a panel take it is exactly what is being asked.
#
#   1. Turn HDR off in whatever session drives the monitor now.
#   2. cargo build --workspace
#   3. Ctrl+Alt+F3, log in, then from the repository:
#        dev/hdr-tty.sh                     the monitor chosen by its EDID
#        MONITOR=DP-2 dev/hdr-tty.sh        that one
#   4. Read what it prints, press Enter, and watch. Super+Shift+Q ends it.
#
# The run drives itself, by the clock from the first picture:
#     0 s   HDR, white at 203 nits
#    15 s   white at 400 nits, with nothing going dark
#    30 s   SDR: dark for a moment, then as the monitor always looked
#    45 s   HDR again, until you quit or HDR_SECONDS (240) pass
#
# With HDR_CLIP=<an HDR10 file> and mpv installed, it plays over the last part.
# A game: in the last part, from the terminal Solium opens (Super+Return),
#     gamescope --hdr-enabled --hdr-debug-force-output -f -- vkcube
# or a Proton game with PROTON_ENABLE_WAYLAND=1 PROTON_ENABLE_HDR=1.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
source "$root/dev/pacing/tty-lib.sh"
tty_refuse
binary="${SOLIUM_BINARY:-$root/target/debug/solium}"
[[ -x "$binary" ]] || { echo "build Solium first: $binary" >&2; exit 1; }
cap="${HDR_SECONDS:-240}"
dir="$(mktemp -d /tmp/solium-hdr-XXXXXX)"
pids="$dir/pids"
: > "$pids"
trap tty_stop EXIT
printf 'Evidence: %s\n' "$dir"
tty_meta "$dir/meta.txt"
"$binary" --probe > "$dir/probe-before.txt" 2>&1
monitor="${MONITOR:-$(awk '/ connected, / { name = $1 } /hdr: yes/ { print name; exit }' "$dir/probe-before.txt")}"
[[ -n "$monitor" ]] || { grep -E 'connected|hdr:' "$dir/probe-before.txt"; echo "no monitor here offers HDR by its EDID" >&2; exit 1; }
mkdir -p "$dir/config/solium"
cat > "$dir/config/solium/user.lua" <<LUA
local function drive(row)
    row.name = "$monitor"
    sol.monitors({ row })
end
sol.after(15000, function() drive({ hdr = true, sdr_white = 400 }) end)
sol.after(30000, function() drive({ hdr = false }) end)
sol.after(45000, function() drive({ hdr = true, sdr_white = 203 }) end)
return {
    session = { systemd = false, autostart = false },
    monitors = { { name = "$monitor", hdr = true, sdr_white = 203 } },
}
LUA
cat <<TEXT

$monitor will be driven in HDR. Look for, and write down:
  1. at the start, the monitor's own menu (or its pop-up) says HDR;
  2. the desktop looks as it does in SDR: greys are grey, shadows are not
     washed out, colours are not neon. Move the pointer: it is drawn right;
  3. at 15 s everything gets brighter with no flicker and nothing going dark;
  4. at 30 s it goes dark for a moment and comes back in SDR, colours right,
     and the monitor's menu no longer says HDR;
  5. at 45 s HDR again. Then Ctrl+Alt+F2 and back with Ctrl+Alt+F3 (or the VT
     you are on): the other VT's colours are right, and HDR is right again;
  6. Super+Shift+Q: the console's colours are right.
If the picture is ever unusable, Ctrl+Alt+Backspace ends the session.

TEXT
read -r -p 'Press Enter to begin. '
tty_start "$dir" "$cap" "$binary" RUST_LOG=solium=debug
(
    while kill -0 "$solium" 2>/dev/null; do
        printf '%s ' "$(date +%T)"
        "$binary" --probe 2>/dev/null | grep -A1 "^ *$monitor " | grep -o 'told: .*' || echo 'not read'
        sleep 3
    done
) > "$dir/told.log" 2>&1 &
printf '%s\n' "$!" >> "$pids"
if [[ -n "${HDR_CLIP:-}" ]] && command -v mpv >/dev/null; then
    (
        sleep 48
        WAYLAND_DISPLAY="$socket" exec mpv --no-config --no-audio --loop-file=inf --fs \
            --vo=gpu-next --gpu-api=vulkan --target-colorspace-hint=yes "$HDR_CLIP"
    ) > "$dir/mpv.log" 2>&1 &
    printf '%s\n' "$!" >> "$pids"
fi
set +e
wait "$solium"
result=$?
set -e
tty_stop
printf 'solium_exit=%s\n' "$result" >> "$dir/meta.txt"
"$binary" --probe > "$dir/probe-after.txt" 2>&1 || true
grep -iE 'hdr|display is told|lit again|GL error|panicked|could not|refus' "$dir/stderr.log" > "$dir/hdr.log" || true
printf '\nWhat the kernel was told, each time it changed:\n'
cut -d' ' -f2- "$dir/told.log" | uniq
printf '\nAnd after the session:\n'
grep -A1 "^ *$monitor " "$dir/probe-after.txt" | grep -o 'told: .*' || true
printf '\nExpected: BT2020_RGB and set, then Default and none, then BT2020_RGB and set;\n'
printf 'after the session, Default and none. What Solium said: %s/hdr.log (%s lines).\n' "$dir" "$(wc -l < "$dir/hdr.log")"
printf 'Say what you saw for 1 to 6; the evidence directory holds the rest.\n'
