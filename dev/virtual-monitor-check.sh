#!/usr/bin/env bash
# A monitor with no connector, end to end (#246): a nested Solium is asked for
# one with `solium msg`, grim takes its picture, xdg-desktop-portal-wlr streams
# it into PipeWire, and it is taken away again. Run with an explicit host
# WAYLAND_DISPLAY, after building.
#
# The stream is counted: at the monitor's own refresh, which is set below the
# host window's, and the picture changing all the way through. Everything it
# starts is its own, as `screencast-check.sh` says.
set -euo pipefail
: "${WAYLAND_DISPLAY:?explicit host Wayland socket required}"
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
if [[ -z "${SOLIUM_SCREENCAST_PRIVATE:-}" ]]; then
    exec env SOLIUM_SCREENCAST_PRIVATE=1 dbus-run-session -- "$0" "$@"
fi
binary="${SOLIUM_BIN:-$root/target/debug/solium}"
portal="${SOLIUM_XDPW:-/usr/libexec/xdg-desktop-portal-wlr}"
hertz="${SOLIUM_VIRTUAL_HZ:-24}"
seconds="${SOLIUM_CAST_SECONDS:-6}"
[[ -x "$binary" ]] || { echo 'build solium first' >&2; exit 1; }
probe="$root/target/debug/wl-probe"
[[ -x "$probe" ]] || { echo 'build wl-probe first' >&2; exit 1; }
for tool in "$portal" pipewire pw-link gdbus gst-launch-1.0 grim; do
    command -v "$tool" >/dev/null || { echo "skipped: $tool is not installed"; exit 0; }
done
out="${SOLIUM_CHECK_DIR:-$(mktemp -d -t solium-virtual-XXXXXX)}"
mkdir -p "$out/config" "$out/state" "$out/frames"
# A socket path has to fit in 108 bytes, which a check directory need not.
PIPEWIRE_RUNTIME_DIR="$(mktemp -d /tmp/solium-pw-XXXXXX)"
export PIPEWIRE_RUNTIME_DIR
unset PIPEWIRE_REMOTE
pids=()
cleanup() {
    for pid in "${pids[@]}"; do kill "$pid" 2>/dev/null || true; done
    for pid in "${pids[@]}"; do wait "$pid" 2>/dev/null || true; done
    rm -rf "$PIPEWIRE_RUNTIME_DIR"
}
trap cleanup EXIT
fail() { echo "VIRTUAL MONITOR FAILED: $1; evidence: $out"; exit 1; }

pipewire > "$out/pipewire.log" 2>&1 & pids+=($!)
for _ in $(seq 1 50); do [[ -S "$PIPEWIRE_RUNTIME_DIR/pipewire-0" ]] && break; sleep 0.1; done
[[ -S "$PIPEWIRE_RUNTIME_DIR/pipewire-0" ]] || fail "no private PipeWire"

cat > "$out/init.lua" <<LUA
sol.session{systemd=false,autostart=false}
require("virtual_monitors").apply()
sol.surface("fixture", {scene="$root/dev/screencast-check/moving.qml", layer="background"})
LUA
env -u WAYLAND_SOCKET -u SOLIUM_SESSION_BUS -u SOLIUM_LOGIND_BUS -u SOLIUM_SYSTEM_BUS \
    -u SOLIUM_CAPTURE_FRAMES -u SOLIUM_TRIGGER_AT -u SOLIUM_KEY_AT -u SOLIUM_DRAG_AT \
    SOLIUM_QML="${SOLIUM_QML:-software}" SOLIUM_LUA_INIT="$out/init.lua" \
    XDG_CONFIG_HOME="$out/config" XDG_STATE_HOME="$out/state" \
    RUST_LOG="${RUST_LOG:-solium=debug,smithay=warn}" \
    timeout -k 5s -s TERM 60s "$binary" > "$out/compositor.log" 2>&1 & pids+=($!)
compositor=$!
socket=""
for _ in $(seq 1 150); do
    kill -0 "$compositor" 2>/dev/null || fail "the compositor exited early"
    socket="$(sed -n 's/.*socket=\(wayland-[0-9]*\).*/\1/p' "$out/compositor.log" | tail -1)"
    [[ -n "$socket" ]] && break
    sleep 0.1
done
[[ -n "$socket" && "$socket" != "$WAYLAND_DISPLAY" && -S "$XDG_RUNTIME_DIR/$socket" ]] \
    || fail "no distinct nested socket"
sleep 3
export WAYLAND_DISPLAY="$socket"

"$binary" msg --list | grep -qx virtual-monitor.add || fail "the command is not there"
"$binary" msg virtual-monitor.add TABLET "1280x800@$hertz" scale=2 || fail "not made"
# In the next line, with no wait between: it is there when the command returns.
grim -o TABLET "$out/tablet.png" || fail "grim cannot capture it"
size="$(od -An -j16 -N8 -tu1 "$out/tablet.png" | awk '{print $3*256+$4 "x" $7*256+$8}')"
[[ "$size" == 1280x800 ]] || fail "its picture is $size"

# Into a buffer on the GPU, which is how Sunshine's Wayland capture asks.
# Once to be counted, and once to be looked at, on the window's own monitor.
WL_PROBE_GPU=TABLET WL_PROBE_GPU_FRAMES="$((hertz * 3))" timeout 20s "$probe" \
    > "$out/gpu.log" 2>&1 || { cat "$out/gpu.log"; fail "no capture on the GPU"; }
cat "$out/gpu.log"
WL_PROBE_GPU=TABLET WL_PROBE_GPU_FRAMES=2 WL_PROBE_GPU_SHOW=winit timeout 20s "$probe" \
    > "$out/show.log" 2>&1 & shown=$!
for _ in $(seq 1 50); do grep -q '^shown' "$out/show.log" && break; sleep 0.1; done
sleep 0.5
grim -o winit "$out/gpu.png" || fail "what was captured on the GPU cannot be shown"
kill "$shown"; wait "$shown" 2>/dev/null || true

printf '[screencast]\noutput_name=TABLET\nchooser_type=none\nmax_fps=240\n' > "$out/xdpw.conf"
timeout 50s "$portal" -l DEBUG -r -c "$out/xdpw.conf" > "$out/xdpw.log" 2>&1 & pids+=($!)
name=org.freedesktop.impl.portal.desktop.wlr
for _ in $(seq 1 50); do
    gdbus call --session -d org.freedesktop.DBus -o /org/freedesktop/DBus \
        -m org.freedesktop.DBus.NameHasOwner "$name" 2>/dev/null | grep -q true && break
    sleep 0.1
done
call() {
    gdbus call --session -d "$name" -o /org/freedesktop/portal/desktop \
        -m "org.freedesktop.impl.portal.ScreenCast.$1" "${@:2}"
}
request=/org/freedesktop/portal/desktop/request/1_1
session=/org/freedesktop/portal/desktop/session/1_1/check
call CreateSession "$request/r1" "$session" check '{}' > "$out/portal.log"
call SelectSources "$request/r2" "$session" check \
    "{'types': <uint32 1>, 'cursor_mode': <uint32 2>}" >> "$out/portal.log"
call Start "$request/r3" "$session" check '' '{}' >> "$out/portal.log"
node="$(sed -n "s/.*'streams': <\[(uint32 \([0-9]*\).*/\1/p" "$out/portal.log" | head -1)"
[[ -n "$node" ]] || fail "the portal started no stream"

# Small, as in screencast-check.sh: /tmp is often memory.
timeout "$((seconds + 2))s" gst-launch-1.0 -q pipewiresrc path="$node" target-object="$node" \
    always-copy=true ! videoconvert ! videoscale \
    ! video/x-raw,format=RGB,width=160,height=100 ! pnmenc \
    ! multifilesink location="$out/frames/f-%05d.ppm" > "$out/gst.log" 2>&1 & pids+=($!)
consumer=$!
for _ in $(seq 1 50); do
    from="$(pw-link -o | grep -m1 'xdg-desktop-portal-wlr:' || true)"
    to="$(pw-link -i | grep -m1 'gst-launch' || true)"
    [[ -n "$from" && -n "$to" ]] && break
    sleep 0.1
done
pw-link "$from" "$to"
# Counted over whole seconds in the middle of the stream.
sleep 1
before="$(find "$out/frames" -name 'f-*.ppm' | wc -l)"
sleep "$((seconds - 2))"
after="$(find "$out/frames" -name 'f-*.ppm' | wc -l)"
wait "$consumer" || true
rate="$(( (after - before) / (seconds - 2) ))"
changes="$(find "$out/frames" -name 'f-*.ppm' | sort | xargs -r md5sum \
    | awk '$1 != last { n++ } { last = $1 } END { print n + 0 }')"
echo "streamed $rate frames a second of a $hertz Hz monitor, the picture changed $changes times"
echo "host window: $(grep -o 'fps="*[0-9.]*' "$out/compositor.log" | sort | uniq -c | sort -rn | head -1)"

"$binary" msg virtual-monitor.remove TABLET || fail "not removed"
if grim -o TABLET "$out/gone.png" 2>/dev/null; then fail "it is still there"; fi
grim "$out/after.png" || fail "nothing is left to capture"
kill -0 "$compositor" 2>/dev/null || fail "the compositor exited"
(( rate >= hertz * 2 / 3 && rate <= hertz * 11 / 10 + 1 && changes >= seconds * 5 )) \
    || fail "the stream is not at the monitor's refresh"
echo "virtual monitor passed; evidence: $out"
