#!/usr/bin/env bash
#
# Does dev/install.sh install, check and uninstall cleanly?
#
# A full install into a DESTDIR under /tmp, with --session-dir under /tmp too,
# then every file it put there (solium-session, the solium-auth helper, the
# solium-lua window manager, the PAM
# service file, the systemd units and the portal configuration included), the
# sudo lines it printed (the session file's run without sudo, since it points
# into /tmp; the PAM file's, which names /etc, only read), `--check` from the
# staged copy, and an uninstall that leaves nothing
# behind. Before and around that, the refusals: paths it
# cannot print safely, a link it would delete through, a Solium running from
# the binary (one started during the build included), and a check that fails
# after the files are in place. Everything it writes is under one directory of
# its own in /tmp, removed when every check passes and kept when one fails. A
# unit or portal configuration of the user's own, edited or linked, has to
# survive both an install and an uninstall. solium-session, run against a
# stand-in solium and systemctl, cleans up after a Solium that could not, and
# only then.
#
#   dev/install-check.sh [--no-build]
#
# --no-build is handed to install.sh, to install the release binary already in
# target/install instead of building it first.
set -uo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
install_sh="$root/dev/install.sh"
build_args=()
case "${1:-}" in
    "") ;;
    --no-build) build_args=(--no-build) ;;
    *) echo "usage: dev/install-check.sh [--no-build]" >&2; exit 2 ;;
esac

work="$(mktemp -d /tmp/solium-install-check.XXXXXX)"
destdir="$work/destdir"
sessions="$work/sessions"
config="$work/config"
mkdir -p "$config"
# The default prefix, so this checks what a bare `dev/install.sh` does.
prefix="$HOME/.local"
dest="$destdir$prefix"
share="$dest/share/solium"
staged="$share/solium.desktop"
# Where a bare dev/install.sh puts the units and the portal configuration,
# staged under DESTDIR like the rest.
config_home="${XDG_CONFIG_HOME:-$HOME/.config}"
units="$destdir$config_home/systemd/user"
portals="$destdir$config_home/xdg-desktop-portal"
config_files=(
    "solium-session.target:$units/solium-session.target"
    "solium-autostart.target:$units/solium-autostart.target"
    "solium-kwallet-pam.service:$units/solium-kwallet-pam.service"
    "lilium-portals.conf:$portals/lilium-portals.conf"
)

failures=0
pass() { echo "  ok    $*"; }
fail() { echo "  FAIL  $*"; failures=$((failures + 1)); }
check() {
    local what="$1"
    shift
    if "$@"; then pass "$what"; else fail "$what"; fi
}
count_files() { find "$@" -type f | wc -l; }

echo "work directory: $work"

echo "refusals"
DESTDIR="$work/refused" "$install_sh" --no-build --prefix "/tmp/with space" \
    >"$work/refused-space.log" 2>&1
check "a prefix with a space is refused" [ $? -ne 0 ]
check "  and says why" grep -q "may only contain" "$work/refused-space.log"
DESTDIR="$work/refused" "$install_sh" --no-build --prefix relative/path \
    >"$work/refused-relative.log" 2>&1
check "a relative prefix is refused" [ $? -ne 0 ]
check "  and nothing was written" [ ! -e "$work/refused" ]
DESTDIR="$work/refused-root" "$install_sh" --no-build --prefix / --session-dir "$sessions" \
    >"$work/refused-root.log" 2>&1
check "--prefix / is refused" [ $? -ne 0 ]
check "  and nothing was written" [ ! -e "$work/refused-root" ]
DESTDIR="$work/refused-root" "$install_sh" --no-build --session-dir // \
    >"$work/refused-root-sessions.log" 2>&1
check "--session-dir // is refused" [ $? -ne 0 ]
check "  and nothing was written" [ ! -e "$work/refused-root" ]
DESTDIR="$work/with space" "$install_sh" --no-build --session-dir "$sessions" \
    >"$work/refused-destdir.log" 2>&1
check "a DESTDIR with a space is refused" [ $? -ne 0 ]
check "  and says why" grep -q "may only contain" "$work/refused-destdir.log"
check "  and nothing was written" [ ! -e "$work/with space" ]

echo "refusing to delete through a link"
# Install replaces share/solium/{qml,lua,effects} and uninstall removes them.
# Through a link, that deletes whatever the link points at: a share/solium left
# linked to a checkout would lose its QML and Lua, uncommitted work included.
# Each case plants files where the link leads, and both install and uninstall
# have to refuse and leave them there.
wip() {
    mkdir -p "$1/qml" "$1/lua"
    echo wip >"$1/qml/Mine.qml"
    echo wip >"$1/lua/my-wip.lua"
}
refuses_through_link() {
    local name="$1" what="$2" destdir="$3" kept="$4" says="$5" script="$6" mode status
    for mode in install uninstall; do
        wip "$kept"
        if [[ "$mode" == install ]]; then
            DESTDIR="$destdir" "$script" --no-build --session-dir "$sessions" \
                >"$work/$name-$mode.log" 2>&1
        else
            DESTDIR="$destdir" "$script" --uninstall --session-dir "$sessions" \
                >"$work/$name-$mode.log" 2>&1
        fi
        status=$?
        check "$mode refuses $what" [ "$status" -ne 0 ]
        check "  saying \"$says\"" grep -q -- "$says" "$work/$name-$mode.log"
        check "  and what the link leads to keeps its files" \
            [ -f "$kept/qml/Mine.qml" -a -f "$kept/lua/my-wip.lua" ]
    done
    check "  and nothing was installed" [ ! -e "$destdir$prefix/bin" ]
}
# share/solium itself a link, as linking a checkout into ~/.local leaves it.
mkdir -p "$work/link-a$prefix/share"
ln -s "$work/link-a-target" "$work/link-a$prefix/share/solium"
refuses_through_link link-a "a linked share/solium" "$work/link-a" \
    "$work/link-a-target" "is a symlink" "$install_sh"
# share a link, as a ~/.local/share moved to another disk leaves it: an
# ordinary setup, so install goes through it, and uninstall removes only what
# install put there. Another application's data beside it survives both.
mkdir -p "$work/link-b$prefix" "$work/link-b-target/other-app"
echo keep >"$work/link-b-target/other-app/data"
ln -s "$work/link-b-target" "$work/link-b$prefix/share"
DESTDIR="$work/link-b" "$install_sh" --no-build --session-dir "$sessions" >"$work/link-b-install.log" 2>&1
check "install goes through a linked share" [ $? -eq 0 ]
check "  and lands where the link leads" [ -d "$work/link-b-target/solium/qml" -a -d "$work/link-b-target/solium/lua" ]
DESTDIR="$work/link-b" "$install_sh" --uninstall --session-dir "$sessions" >"$work/link-b-uninstall.log" 2>&1
check "uninstall goes through a linked share" [ $? -eq 0 ]
check "  and removes what install put there" [ ! -e "$work/link-b-target/solium/qml" -a ! -e "$work/link-b-target/solium/lua" ]
check "  and another application's data survives" grep -qx keep "$work/link-b-target/other-app/data"
check "  and the link itself is left alone" [ -L "$work/link-b$prefix/share" ]
# A staged session file that is a link: writing it must replace the link, never
# write through it into what it points at.
mkdir -p "$work/link-d$prefix/share/solium"
echo planted >"$work/link-d-planted.desktop"
ln -s "$work/link-d-planted.desktop" "$work/link-d$prefix/share/solium/solium.desktop"
DESTDIR="$work/link-d" "$install_sh" --no-build --session-dir "$sessions" >"$work/link-d-install.log" 2>&1
check "a linked staged session file is replaced" [ $? -eq 0 -a ! -L "$work/link-d$prefix/share/solium/solium.desktop" ]
check "  and what it pointed at is untouched" grep -qx planted "$work/link-d-planted.desktop"
check "  and the new one has the absolute Exec" grep -qx "Exec=$prefix/bin/solium-session" "$work/link-d$prefix/share/solium/solium.desktop"
DESTDIR="$work/link-d" "$install_sh" --uninstall --session-dir "$sessions" >/dev/null 2>&1
# The prefix a link into the checkout, so no link sits where the two cases
# above look, and share/solium still resolves into the checkout. A stand-in
# checkout under $work, since the real one is what a failure would delete.
fake_root="$work/checkout"
mkdir -p "$fake_root/dev/session" "$fake_root/dev/pam" "$fake_root/target/install/release" "$fake_root/inside"
cp "$install_sh" "$fake_root/dev/install.sh"
cp "$root/dev/session/"* "$fake_root/dev/session/"
cp "$root/dev/pam/solium" "$fake_root/dev/pam/solium"
printf '#!/bin/sh\nexit 1\n' >"$fake_root/target/install/release/solium"
cp "$fake_root/target/install/release/solium" "$fake_root/target/install/release/solium-auth"
cp "$fake_root/target/install/release/solium" "$fake_root/target/install/release/solium-lua"
cp "$fake_root/target/install/release/solium" "$fake_root/target/install/release/solium-mcp"
chmod +x "$fake_root/target/install/release/solium" "$fake_root/target/install/release/solium-auth" \
    "$fake_root/target/install/release/solium-lua" "$fake_root/target/install/release/solium-mcp"
mkdir -p "$(dirname "$work/link-c$prefix")"
ln -s "$fake_root/inside" "$work/link-c$prefix"
refuses_through_link link-c "a prefix that resolves into the checkout" "$work/link-c" \
    "$fake_root/inside/share/solium" "inside this checkout" "$fake_root/dev/install.sh"

echo "install"
# What an earlier install of an older checkout would leave: a file this
# checkout no longer has. Reinstalling has to take it away, or it goes on being
# found.
mkdir -p "$share/qml"
touch "$share/qml/removed-since.qml"
DESTDIR="$destdir" "$install_sh" "${build_args[@]}" --session-dir "$sessions" \
    >"$work/install.log" 2>&1
status=$?
check "dev/install.sh exits 0" [ "$status" -eq 0 ]
if [[ "$status" -ne 0 ]]; then
    tail -20 "$work/install.log"
    echo "install-check: FAILED, install did not complete; kept $work"
    exit 1
fi

echo "files"
check "bin/solium is executable" [ -x "$dest/bin/solium" ]
check "bin/solium is the release build" cmp -s "$dest/bin/solium" "$root/target/install/release/solium"
check "bin/solium-session is executable" [ -x "$dest/bin/solium-session" ]
check "  and a copy of dev/session/solium-session" cmp -s "$dest/bin/solium-session" "$root/dev/session/solium-session"
check "libexec/solium-auth is executable" [ -x "$dest/libexec/solium-auth" ]
check "  and the release build" cmp -s "$dest/libexec/solium-auth" "$root/target/install/release/solium-auth"
check "libexec/solium-lua is executable" [ -x "$dest/libexec/solium-lua" ]
check "  and the release build" cmp -s "$dest/libexec/solium-lua" "$root/target/install/release/solium-lua"
check "bin/solium-mcp is executable" [ -x "$dest/bin/solium-mcp" ]
check "  and the release build" cmp -s "$dest/bin/solium-mcp" "$root/target/install/release/solium-mcp"
check "share/solium/solium.pam is a copy of dev/pam/solium" cmp -s "$share/solium.pam" "$root/dev/pam/solium"
check "  mode 644" [ "$(stat -c %a "$share/solium.pam" 2>/dev/null)" = 644 ]
check "share/solium/qml is a copy of crates/solium/qml" diff -r "$root/crates/solium/qml" "$share/qml"
check "share/solium/lua is a copy of crates/solium-lua/lua" diff -r "$root/crates/solium-lua/lua" "$share/lua"
check "share/solium/effects is a copy of crates/solium/effects" diff -r "$root/crates/solium/effects" "$share/effects"
check "a file left by an earlier install is gone" [ ! -e "$share/qml/removed-since.qml" ]
check "share/solium/default-config is a copy of crates/solium/default-config" \
    diff -r "$root/crates/solium/default-config" "$share/default-config"
check "  and, with no configuration there yet, so is the user's" \
    diff -r "$root/crates/solium/default-config" "$destdir$config_home/solium"
check "nothing staged is a symlink" [ -z "$(find "$destdir" -type l)" ]
# The binary, solium-session, solium-mcp, the helper, the window manager, the session
# file, the PAM file, four configuration files and the record of them.
# The default configuration twice: beside the shipped QML, and copied into a
# configuration directory that had none.
expected_files=$(($(count_files "$root/crates/solium/qml" "$root/crates/solium-lua/lua" "$root/crates/solium/effects") \
    + 2 * $(count_files "$root/crates/solium/default-config") + 12))
check "exactly those files, solium-session, solium-mcp, the helper, the window manager, the session and PAM files, the units, the portal choice and their record ($expected_files)" \
    [ "$(count_files "$destdir")" -eq "$expected_files" ]
for entry in "${config_files[@]}"; do
    name="${entry%%:*}"
    path="${entry#*:}"
    check "${path#"$destdir"} is a copy of dev/session/$name" cmp -s "$root/dev/session/$name" "$path"
    check "  mode 644" [ "$(stat -c %a "$path" 2>/dev/null)" = 644 ]
    check "  and share/solium/config.sha256 records it" \
        grep -qx "$(sha256sum <"$path" | cut -d' ' -f1) $path" "$share/config.sha256"
done
check "solium-session.target binds graphical-session.target" \
    grep -qx "BindsTo=graphical-session.target" "$units/solium-session.target"
check "  and stops it with itself" \
    grep -qx "PropagatesStopTo=graphical-session.target" "$units/solium-session.target"
check "  and is ordered before it" \
    grep -qx "Before=graphical-session.target" "$units/solium-session.target"
check "  and leaves XDG autostart to solium-autostart.target" \
    [ -z "$(grep -x "Wants=xdg-desktop-autostart.target" "$units/solium-session.target")" ]
check "solium-autostart.target wants XDG autostart" \
    grep -qx "Wants=xdg-desktop-autostart.target" "$units/solium-autostart.target"
check "  and stops with solium-session.target, after which it starts" \
    [ "$(grep -c -x -e "PartOf=solium-session.target" -e "After=solium-session.target" \
        "$units/solium-autostart.target")" = 2 ]
check "solium-session.target wants the wallet's hand-off" \
    grep -qx "Wants=solium-kwallet-pam.service" "$units/solium-session.target"
check "  which runs pam_kwallet_init" \
    grep -qx "ExecStart=/usr/libexec/pam_kwallet_init" "$units/solium-kwallet-pam.service"
check "  only where the login left a socket and the helper is installed" \
    [ "$(grep -c -x -e "ConditionEnvironment=PAM_KWALLET5_LOGIN" \
        -e "ConditionPathExists=/usr/libexec/pam_kwallet_init" \
        "$units/solium-kwallet-pam.service")" = 2 ]
check "  after the session's display is exported, before XDG autostart, and stops with it" \
    [ "$(grep -c -x -e "PartOf=solium-session.target" -e "After=solium-session.target" \
        -e "Before=solium-autostart.target xdg-desktop-autostart.target" \
        "$units/solium-kwallet-pam.service")" = 3 ]
check "the portals: gtk, Inhibit to gtk by name, wlr for ScreenCast and Screenshot, the wallet for Secret" \
    diff <(grep -v '^#' "$portals/lilium-portals.conf") <(printf '%s\n' '[preferred]' default=gtk \
        org.freedesktop.impl.portal.Inhibit=gtk \
        org.freedesktop.impl.portal.ScreenCast=wlr org.freedesktop.impl.portal.Screenshot=wlr \
        'org.freedesktop.impl.portal.Secret=kwallet;gnome-keyring')
check "install.sh names the units and the portal choice" \
    grep -q "portals       $portals/lilium-portals.conf" "$work/install.log"
check "the session file is mode 644" [ "$(stat -c %a "$staged")" = 644 ]
check "Exec is absolute: Exec=$prefix/bin/solium-session" \
    grep -qx "Exec=$prefix/bin/solium-session" "$staged"
check "  and is the only line that differs from dev/session/solium.desktop" \
    diff <(grep -v '^Exec=' "$root/dev/session/solium.desktop") <(grep -v '^Exec=' "$staged")
check "install.sh wrote nothing into --session-dir itself" [ ! -e "$sessions" ]

echo "the printed sudo lines"
mapfile -t lines < <(grep -E '^  sudo install -Dm644 ' "$work/install.log")
expected="  sudo install -Dm644 $staged $sessions/solium.desktop"
check "exactly two sudo lines are printed" [ "${#lines[@]}" -eq 2 ]
check "  the first install -Dm644 <staged> <session-dir>/solium.desktop" \
    [ "${lines[0]:-}" = "$expected" ]
# Not run: it names /etc/pam.d, which this check never writes.
check "  the second install -Dm644 <staged solium.pam> /etc/pam.d/solium" \
    [ "${lines[1]:-}" = "  sudo install -Dm644 $share/solium.pam /etc/pam.d/solium" ]
# Only the line just checked is run: any other could name any path.
if [[ "${lines[0]:-}" == "$expected" ]]; then
    read -ra command <<<"${lines[0]#  sudo }"
    "${command[@]}"
fi
check "run without sudo, it installs the session file" cmp -s "$staged" "$sessions/solium.desktop"
check "  mode 644" [ "$(stat -c %a "$sessions/solium.desktop")" = 644 ]
check "  and, the login screen's copy not being there yet, nothing says it is stale" \
    [ -z "$(grep "is not this" "$work/install.log")" ]

echo "a session file from an earlier install"
# What the login screen had before solium-session existed.
sed -i "s|^Exec=.*|Exec=$prefix/bin/solium --tty|" "$sessions/solium.desktop"
DESTDIR="$destdir" "$install_sh" --no-build --session-dir "$sessions" >"$work/reinstall.log" 2>&1
check "a reinstall exits 0" [ $? -eq 0 ]
check "  says the login screen's copy is stale, and what it starts" \
    grep -q "It starts '$prefix/bin/solium --tty', which tells systemd and D-Bus nothing" \
    "$work/reinstall.log"
install -m644 "$staged" "$sessions/solium.desktop"
DESTDIR="$destdir" "$install_sh" --no-build --session-dir "$sessions" >"$work/reinstall-current.log" 2>&1
check "  and says nothing once the sudo line has replaced it" \
    [ -z "$(grep "is not this" "$work/reinstall-current.log")" ]

echo "--check from the staged copy"
XDG_CONFIG_HOME="$config" RUST_LOG="info,solium::assets=debug" "$dest/bin/solium" --check \
    >"$work/check.out" 2>&1
check "exits 0" [ $? -eq 0 ]
# Resolved, as install.sh compares it: the binary finds its prefix through
# /proc/self/exe, so where $HOME or /tmp is reached through a link, the root it
# logs is the resolved one.
real_share="$(realpath "$share")"
check "its window manager reads the staged init.lua" \
    grep -qx "  configuration  $real_share/lua/init.lua" "$work/check.out"
check "resolves its assets to its own share/solium" \
    grep -q "shipped assets root=$real_share\$" "$work/check.out"
check "loads the bindings" grep -q '^  ok: [0-9]* binding(s)' "$work/check.out"
check "finds its own libexec/solium-auth" \
    grep -qx "  solium-auth  $(realpath "$dest/libexec/solium-auth")" "$work/check.out"
check "finds its own libexec/solium-lua" \
    grep -qx "  solium-lua  $(realpath "$dest/libexec/solium-lua")" "$work/check.out"
check "install.sh ran the same check and said so" grep -q -- "--check passed" "$work/install.log"
check "install.sh names the session log" grep -q "solium/session.log" "$work/install.log"
check "install.sh names the uninstall command" \
    grep -q "DESTDIR=$destdir dev/install.sh --uninstall --session-dir $sessions" "$work/install.log"

echo "refusing to touch a running Solium"
# A stand-in that runs from the path a binary would be installed at: a copy of
# bash, which stays the process while its loop runs.
busy="$work/busy"
fake="$busy$prefix/bin/solium"
mkdir -p "$(dirname "$fake")"
cp /usr/bin/bash "$fake"
"$fake" -c 'while :; do sleep 0.2; done' &
pid=$!
sleep 0.3
DESTDIR="$busy" "$install_sh" --no-build --session-dir "$sessions" >"$work/busy-install.log" 2>&1
check "install refuses" [ $? -ne 0 ]
check "  naming the pid" grep -q "pid $pid" "$work/busy-install.log"
DESTDIR="$busy" "$install_sh" --uninstall --session-dir "$sessions" >"$work/busy-uninstall.log" 2>&1
check "uninstall refuses" [ $? -ne 0 ]
check "the running binary was left alone" cmp -s /usr/bin/bash "$fake"
check "nothing was installed beside it" [ ! -e "$busy$prefix/share" ]
check "and the process is still running" kill -0 "$pid"
kill "$pid" 2>/dev/null
wait "$pid" 2>/dev/null

echo "refusing a Solium started during the build"
# A session can start from the old install while the build runs. A stand-in
# podman plays that: its `run`, the build, starts a process from the path the
# binary is about to be installed at.
mid="$work/mid-build"
mid_bin="$mid$prefix/bin/solium"
mkdir -p "$(dirname "$mid_bin")" "$work/fakebin"
cp /usr/bin/bash "$mid_bin"
cat >"$work/fakebin/podman" <<EOF
#!/bin/sh
case "\$1" in
    image) exit 0 ;;
    run)
        "$mid_bin" -c 'while :; do sleep 0.2; done' </dev/null >/dev/null 2>&1 &
        echo \$! >"$work/mid-build.pid"
        sleep 0.3
        exit 0 ;;
esac
exit 1
EOF
chmod +x "$work/fakebin/podman"
PATH="$work/fakebin:$PATH" SOLIUM_BUILD_LOCK="$work/build.lock" DESTDIR="$mid" \
    "$install_sh" --session-dir "$sessions" >"$work/mid-build.log" 2>&1
check "install refuses" [ $? -ne 0 ]
mid_pid="$(cat "$work/mid-build.pid" 2>/dev/null || true)"
check "  naming the pid" grep -q "pid ${mid_pid:-none}" "$work/mid-build.log"
check "  the running binary was left alone" cmp -s /usr/bin/bash "$mid_bin"
check "  and nothing was installed beside it" [ ! -e "$mid$prefix/share" ]
[[ -n "$mid_pid" ]] && kill "$mid_pid" 2>/dev/null

echo "a check that fails after installing"
# The files are in place by the time the check runs, and a session file from
# an earlier install would start them at the next login, so the failure has
# to say so. A configuration that raises an error fails the check.
broken="$work/broken-config"
mkdir -p "$broken/solium"
echo 'error("planted by dev/install-check.sh")' >"$broken/solium/init.lua"
XDG_CONFIG_HOME="$broken" DESTDIR="$work/failed" "$install_sh" --no-build \
    --session-dir "$sessions" >"$work/failed.log" 2>&1
check "install exits non-zero" [ $? -ne 0 ]
check "  saying the new files are already in place" grep -q "already in place" "$work/failed.log"
check "  and how to take them out, XDG_CONFIG_HOME included" \
    grep -q "XDG_CONFIG_HOME=$broken DESTDIR=$work/failed dev/install.sh --uninstall --session-dir $sessions" "$work/failed.log"
check "  having put the units under that XDG_CONFIG_HOME" [ -f "$work/failed$broken/systemd/user/solium-session.target" ]
XDG_CONFIG_HOME="$broken" DESTDIR="$work/failed" "$install_sh" --uninstall --session-dir "$sessions" \
    >"$work/failed-uninstall.log" 2>&1
# All but the default configuration it copied in, which is the user's now.
check "  which removes them" \
    [ "$(count_files "$work/failed")" -eq "$(count_files "$root/crates/solium/default-config")" ]
check "    but keeps the configuration it copied in" \
    diff -r "$root/crates/solium/default-config" "$work/failed$broken/solium"

echo "--no-check"
# For a package built from source, whose binary still finds its build tree
# during %install and so would fail the asset check (dev/rpm/solium.spec). A
# stand-in checkout whose binary fails anything it is asked.
nc_root="$work/no-check-checkout"
mkdir -p "$nc_root/dev" "$nc_root/crates/solium" "$nc_root/target/install/release"
cp "$install_sh" "$nc_root/dev/install.sh"
cp -R "$root/dev/session" "$nc_root/dev/session"
cp -R "$root/dev/pam" "$nc_root/dev/pam"
mkdir -p "$nc_root/crates/solium-lua"
cp -R "$root/crates/solium/qml" "$root/crates/solium/effects" \
    "$root/crates/solium/default-config" "$nc_root/crates/solium/"
cp -R "$root/crates/solium-lua/lua" "$nc_root/crates/solium-lua/"
printf '#!/bin/sh\nexit 1\n' >"$nc_root/target/install/release/solium"
cp "$nc_root/target/install/release/solium" "$nc_root/target/install/release/solium-auth"
cp "$nc_root/target/install/release/solium" "$nc_root/target/install/release/solium-lua"
cp "$nc_root/target/install/release/solium" "$nc_root/target/install/release/solium-mcp"
chmod +x "$nc_root/target/install/release/solium" "$nc_root/target/install/release/solium-auth" \
    "$nc_root/target/install/release/solium-lua" "$nc_root/target/install/release/solium-mcp"
DESTDIR="$work/no-check" "$nc_root/dev/install.sh" --no-build --no-check --prefix /usr \
    >"$work/no-check.log" 2>&1
check "install exits 0 without running the binary" [ $? -eq 0 -a -x "$work/no-check/usr/bin/solium" ]
check "  and says the check was skipped" grep -q "^  check         skipped (--no-check)" "$work/no-check.log"
DESTDIR="$work/no-check-control" "$nc_root/dev/install.sh" --no-build --prefix /usr \
    >"$work/no-check-control.log" 2>&1
check "  where the same install without it fails" [ $? -ne 0 ]

echo "the user's own units and portal choice"
# ~/.config is the user's. A portal choice edited by hand and a unit linked
# from a dotfiles checkout are theirs, and survive an install and an uninstall;
# a copy this script wrote earlier and nobody touched since is replaced.
own="$work/own"
own_units="$own$config_home/systemd/user"
own_portals="$own$config_home/xdg-desktop-portal"
mkdir -p "$own_units" "$own_portals" "$own$prefix/share/solium"
echo "[preferred]
default=kde" >"$own_portals/lilium-portals.conf"
echo "dotfiles" >"$work/dotfiles-unit"
ln -s "$work/dotfiles-unit" "$own_units/solium-session.target"
echo "an older copy" >"$own_units/solium-autostart.target"
echo "$(sha256sum <"$own_units/solium-autostart.target" | cut -d' ' -f1) \
$own_units/solium-autostart.target" >"$own$prefix/share/solium/config.sha256"
DESTDIR="$own" "$install_sh" --no-build --session-dir "$sessions" >"$work/own-install.log" 2>&1
check "install exits 0" [ $? -eq 0 ]
check "  keeps an edited portal choice" grep -qx "default=kde" "$own_portals/lilium-portals.conf"
check "  keeps a linked unit, and what it leads to" \
    [ -L "$own_units/solium-session.target" -a "$(cat "$work/dotfiles-unit")" = dotfiles ]
check "  says it kept both" \
    [ "$(grep -c -e "$own_portals/lilium-portals.conf" -e "$own_units/solium-session.target\$" \
        "$work/own-install.log")" -ge 2 ]
check "  replaces a copy it wrote earlier" \
    cmp -s "$root/dev/session/solium-autostart.target" "$own_units/solium-autostart.target"
check "  writes the unit that was not there" \
    cmp -s "$root/dev/session/solium-kwallet-pam.service" "$own_units/solium-kwallet-pam.service"
check "  and records only those two" [ "$(wc -l <"$own$prefix/share/solium/config.sha256")" -eq 2 ]
DESTDIR="$own" "$install_sh" --uninstall --session-dir "$sessions" >"$work/own-uninstall.log" 2>&1
check "uninstall exits 0" [ $? -eq 0 ]
check "  removes the unit it wrote" [ ! -e "$own_units/solium-autostart.target" ]
check "  keeps the edited portal choice" grep -qx "default=kde" "$own_portals/lilium-portals.conf"
check "  keeps the linked unit" [ -L "$own_units/solium-session.target" ]
check "  and says so" grep -q "kept, because this script did not write them" "$work/own-uninstall.log"

echo "a system prefix: the layout a package installs"
# --prefix /usr, as the Fedora package's %install runs it (dev/rpm/solium.spec):
# everything under the prefix, where systemd, xdg-desktop-portal and the
# display manager read system files, and nothing in the user's configuration.
# Into a DESTDIR with a ~ and a ^ in it, as rpmbuild's buildroot has (a
# snapshot version, #486), and with the broken configuration above as XDG_CONFIG_HOME:
# what is checked is the configuration every user gets, not this user's.
sys="$work/BUILDROOT-0.3.0~rc^20261105.1.gitabc1234"
sys_share="$sys/usr/share/solium"
XDG_CONFIG_HOME="$broken" DESTDIR="$sys" "$install_sh" --no-build --prefix /usr \
    >"$work/system.log" 2>&1
status=$?
check "install exits 0, with a ~ in DESTDIR and a broken XDG_CONFIG_HOME" [ "$status" -eq 0 ]
[[ "$status" -eq 0 ]] || tail -20 "$work/system.log"
check "bin/solium and bin/solium-session are in /usr/bin" \
    [ -x "$sys/usr/bin/solium" -a -x "$sys/usr/bin/solium-session" ]
check "solium-auth is in /usr/libexec" [ -x "$sys/usr/libexec/solium-auth" ]
check "solium-lua is in /usr/libexec" [ -x "$sys/usr/libexec/solium-lua" ]
check "solium-mcp is in /usr/bin" [ -x "$sys/usr/bin/solium-mcp" ]
check "the PAM service file is /etc/pam.d/solium, a copy of dev/pam/solium" \
    cmp -s "$root/dev/pam/solium" "$sys/etc/pam.d/solium"
check "  mode 644" [ "$(stat -c %a "$sys/etc/pam.d/solium" 2>/dev/null)" = 644 ]
check "the QML and Lua are copies in /usr/share/solium" \
    diff -r "$root/crates/solium/qml" "$sys_share/qml"
check "  both of them" diff -r "$root/crates/solium-lua/lua" "$sys_share/lua"
check "  all three of them" diff -r "$root/crates/solium/effects" "$sys_share/effects"
sys_session="$sys/usr/share/wayland-sessions/solium.desktop"
check "the session file is in /usr/share/wayland-sessions" [ -f "$sys_session" ]
check "  mode 644" [ "$(stat -c %a "$sys_session" 2>/dev/null)" = 644 ]
check "  with Exec=/usr/bin/solium-session" grep -qx "Exec=/usr/bin/solium-session" "$sys_session"
check "  the only line that differs from dev/session/solium.desktop" \
    diff <(grep -v '^Exec=' "$root/dev/session/solium.desktop") <(grep -v '^Exec=' "$sys_session")
for entry in "solium-session.target:lib/systemd/user" "solium-autostart.target:lib/systemd/user" \
    "solium-kwallet-pam.service:lib/systemd/user" "lilium-portals.conf:share/xdg-desktop-portal"; do
    name="${entry%%:*}"
    path="$sys/usr/${entry#*:}/$name"
    check "/usr/${entry#*:}/$name is a copy of dev/session/$name" cmp -s "$root/dev/session/$name" "$path"
    check "  mode 644" [ "$(stat -c %a "$path" 2>/dev/null)" = 644 ]
done
check "nothing went into XDG_CONFIG_HOME" [ ! -e "$sys$broken" ]
check "share/solium has no session file, no PAM file and no checksums" \
    [ ! -e "$sys_share/solium.desktop" -a ! -e "$sys_share/solium.pam" -a ! -e "$sys_share/config.sha256" ]
sys_expected=$(($(count_files "$root/crates/solium/qml" "$root/crates/solium-lua/lua" "$root/crates/solium/effects" \
    "$root/crates/solium/default-config") + 11))
check "exactly those files ($sys_expected)" [ "$(count_files "$sys")" -eq "$sys_expected" ]
check "no sudo line is printed" [ -z "$(grep -E '^  sudo ' "$work/system.log")" ]
check "--check passed, using the staged /usr/share/solium" \
    grep -qF -- "--check passed (ok: " "$work/system.log"
# A fixed string: the path has a ^ in it, which a pattern reads as an anchor.
check "  as the asset root the binary logged" \
    grep -qF -- ", using $(realpath "$sys_share")" <(grep -F -- "--check passed " "$work/system.log")
DESTDIR="$work/system-local" "$install_sh" --no-build --prefix /usr/local >"$work/system-local.log" 2>&1
check "--prefix /usr/local is a system prefix too" [ $? -eq 0 ]
check "  its units in /usr/local/lib/systemd/user" \
    [ -f "$work/system-local/usr/local/lib/systemd/user/solium-session.target" ]
check "  its session file in /usr/local/share/wayland-sessions" \
    grep -qx "Exec=/usr/local/bin/solium-session" "$work/system-local/usr/local/share/wayland-sessions/solium.desktop"
check "  its helper in /usr/local/libexec, and its PAM file still in /etc/pam.d" \
    [ -x "$work/system-local/usr/local/libexec/solium-auth" -a -f "$work/system-local/etc/pam.d/solium" ]
DESTDIR="$work/system-local" "$install_sh" --uninstall --prefix /usr/local >/dev/null 2>&1
DESTDIR="$work/system-refused" "$install_sh" --no-build --prefix /usr --session-dir "$sessions" \
    >"$work/system-refused.log" 2>&1
check "--session-dir is refused with a system prefix" [ $? -ne 0 ]
check "  saying where the session file goes instead" \
    grep -q "the session file goes in /usr/share/wayland-sessions" "$work/system-refused.log"
check "  and nothing was written" [ ! -e "$work/system-refused" ]

echo "the Fedora package (dev/rpm/solium.spec)"
# Its %files against what the system install above put in place, both ways,
# so neither can change without the other. rpmbuild fails on a difference too,
# but only when a package is built. The macros are spelt out by this table,
# which rpm is asked to confirm where it has systemd's macros.
spec="$root/dev/rpm/solium.spec"
spell() {
    sed -e 's|%{_bindir}|/usr/bin|g' -e 's|%{_datadir}|/usr/share|g' \
        -e 's|%{_userunitdir}|/usr/lib/systemd/user|g' -e 's|%{_prefix}|/usr|g' \
        -e 's|%{_libexecdir}|/usr/libexec|g' -e 's|%{_sysconfdir}|/etc|g'
}
macros='%{_bindir} %{_datadir} %{_userunitdir} %{_prefix} %{_libexecdir} %{_sysconfdir}'
if command -v rpm >/dev/null && [ "$(rpm --eval '%{_userunitdir}')" != '%{_userunitdir}' ]; then
    check "rpm's macros are the table's" [ "$(rpm --eval "$macros")" = "$(spell <<<"$macros")" ]
else
    echo "  skip  rpm's macros: no rpm with systemd-rpm-macros here"
fi
entries=()
dirs=()
while IFS= read -r line; do
    case "$line" in
        "" | "#"* | "%license "* | "%doc "*) ;;
        "%dir "*) dirs+=("${line#%dir }") ;;
        "%config(noreplace) "*) entries+=("${line#%config(noreplace) }") ;;
        *) entries+=("$line") ;;
    esac
done < <(awk '/^%files$/ { on = 1; next } on && /^%(changelog|package|files)/ { on = 0 } on' "$spec" | spell)
check "%files lists something" [ "${#entries[@]}" -gt 0 ]
uncovered=()
while IFS= read -r file; do
    covered=0
    for entry in "${entries[@]}"; do
        if [[ "$file" == "$entry" || ( "$entry" == */ && "$file" == "$entry"* ) ]]; then
            covered=1
            break
        fi
    done
    [[ $covered -eq 1 ]] || uncovered+=("$file")
done < <(cd "$sys" && find . -type f -printf '/%P\n' | sort)
check "every file the system install put in place is in %files" [ "${#uncovered[@]}" -eq 0 ]
[[ ${#uncovered[@]} -eq 0 ]] || printf '          not in %%files: %s\n' "${uncovered[@]}"
absent=()
for entry in "${entries[@]}"; do
    if [[ "$entry" == */ ]]; then
        [[ -d "$sys$entry" ]] || absent+=("$entry")
    else
        [[ -f "$sys$entry" ]] || absent+=("$entry")
    fi
done
for dir in "${dirs[@]}"; do
    [[ -d "$sys$dir" ]] || absent+=("%dir $dir")
done
check "every path in %files is one it put in place" [ "${#absent[@]}" -eq 0 ]
[[ ${#absent[@]} -eq 0 ]] || printf '          not installed: %s\n' "${absent[@]}"
check "%install is dev/install.sh --prefix %{_prefix}, built either way" \
    [ "$(grep -c '^DESTDIR=%{buildroot} dev/install.sh --no-build .*--prefix %{_prefix}$' "$spec")" -eq 2 ]
license_tag=" $(sed -n 's/^License:[[:space:]]*//p' "$spec") "
code_license="$(sed -n 's/^license *= *"\(.*\)"$/\1/p' "$root/Cargo.toml")"
check "License names the code's, $code_license" [ -n "$code_license" -a -z "${license_tag##* "$code_license" *}" ]
while IFS= read -r file; do
    id="$(sed -n 's/^SPDX-License-Identifier:[[:space:]]*//p' "$file")"
    check "  and ${file#"$sys"}'s, $id" [ -n "$id" -a -z "${license_tag##* "$id" *}" ]
done < <(find "$sys" -name '*.license' | sort)
# A second argument is a version clause the line may end with.
requires() { grep -qE "^Requires:[[:space:]]+$1(%\{\?_isa\})?${2:-}$" "$spec"; }
qt_clause='(%\{\?_qt6_version: >= %\{_qt6_version\}\})?'
recommends() { grep -qE "^Recommends:[[:space:]]+$1$" "$spec"; }
# Which package has a file here, when one does.
owner() { [[ -e "$1" ]] && rpm -qf --qf '%{name}\n' "$1" 2>/dev/null | head -1; }
qml_dir="$(rpm --eval '%{_libdir}' 2>/dev/null)/qt6/qml"
mapfile -t modules < <(grep -rhoE '^[[:space:]]*import[[:space:]]+Qt[A-Za-z0-9.]*' \
    "$root/crates/solium/qml" | awk '{ print $2 }' | sort -u)
check "the shipped QML imports Qt modules (${modules[*]})" [ "${#modules[@]}" -gt 0 ]
for module in "${modules[@]}"; do
    if pkg="$(owner "$qml_dir/${module//.//}/qmldir")" && [[ -n "$pkg" ]]; then
        check "Requires $pkg, which has the $module QML module" requires "$pkg" "$qt_clause"
    else
        echo "  skip  the $module QML module is not installed here"
    fi
done
check "solium-session takes its lock with flock" grep -q '^if ! flock ' "$root/dev/session/solium-session"
for program in Xwayland flock; do
    if pkg="$(owner "/usr/bin/$program")" && [[ -n "$pkg" ]]; then
        check "Requires $pkg, which has /usr/bin/$program" requires "$pkg"
    else
        echo "  skip  /usr/bin/$program is not installed here"
    fi
done
# The lock screen's password check: PAM's modules and configuration (rpm finds
# libpam.so.0 itself, but not what it loads), and the service dev/pam/solium
# includes.
check "dev/pam/solium includes the login service" grep -qE '^auth[[:space:]]+include[[:space:]]+login$' "$root/dev/pam/solium"
for file in "$(rpm --eval '%{_libdir}' 2>/dev/null)/security/pam_unix.so" /etc/pam.d/login; do
    if pkg="$(owner "$file")" && [[ -n "$pkg" ]]; then
        check "Requires $pkg, which has $file" requires "$pkg"
    else
        echo "  skip  $file is not installed here"
    fi
done
check "Recommends xdg-desktop-portal, which reads lilium-portals.conf" recommends xdg-desktop-portal
while IFS= read -r backend; do
    check "Recommends xdg-desktop-portal-$backend, which lilium-portals.conf names" \
        recommends "xdg-desktop-portal-$backend"
done < <(sed -n 's/^[^#=]*=\([a-z]*\)$/\1/p' "$root/dev/session/lilium-portals.conf" | sort -u)
check "Recommends slurp, which xdg-desktop-portal-wlr asks which screen to share" \
    recommends slurp
check "Recommends foot, which super+return opens when no other terminal is installed" \
    recommends foot
check "  and init.lua still looks for it" grep -qx '    "foot",' "$root/crates/solium-lua/lua/init.lua"
if command -v rpmspec >/dev/null; then
    rpmspec -q "$spec" >"$work/rpmspec-bare.log" 2>&1
    check "the spec refuses to parse without commit and commitdate" [ $? -ne 0 ]
    check "  saying what to define" grep -q "define commit" "$work/rpmspec-bare.log"
    q() { rpmspec -q --with prebuilt --define 'commit abc1234' --define 'commitdate 20261001' \
        --define 'count 42' --define 'base 0.3.0' "$@" "$spec" 2>/dev/null; }
    check "  and with them it is solium-stage, a snapshot after the version (#486)" \
        [ "$(q --qf '%{name} %{version}\n')" = "solium-stage 0.3.0^20261001.42.gitabc1234" ]
    check "  which conflicts with solium" [ "$(q --conflicts)" = "solium" ]
    check "  and --without stage it is solium at the version" \
        [ "$(q --without stage --qf '%{name} %{version}\n')" = "solium 0.3.0" ]
    check "  which conflicts with solium-stage" [ "$(q --without stage --conflicts)" = "solium-stage" ]
    check "  and a later snapshot, and the next version, are newer" \
        python3 -c "import rpm, sys
s = lambda v: ('0', v, '1')
sys.exit(not (rpm.labelCompare(s('0.3.0^20261001.43.gitdef5678'), s('0.3.0^20261001.42.gitabc1234')) > 0
              and rpm.labelCompare(s('0.3.1'), s('0.3.0^20261001.42.gitabc1234')) > 0))"
    # Qt's symbols are all versioned Qt_6, so rpm's own dependencies take any
    # Qt 6; dev/rpm.sh defines _qt6_version as the build image's.
    check "  and it Requires the Qt it was built against, or newer" \
        grep -qE '^qt6-qtdeclarative(\([^)]*\))? >= 6\.11\.2$' \
        <(rpmspec -q --requires --with prebuilt --define 'commit abc1234' \
            --define 'commitdate 20261001' --define '_qt6_version 6.11.2' "$spec" 2>/dev/null)
else
    echo "  skip  parsing the spec: no rpmspec here (it is in rpm-build)"
fi
XDG_CONFIG_HOME="$broken" DESTDIR="$sys" "$install_sh" --uninstall --prefix /usr \
    >"$work/system-uninstall.log" 2>&1
check "uninstall exits 0" [ $? -eq 0 ]
check "  and leaves no file, the session file, units and portal choice included" \
    [ "$(count_files "$sys")" -eq 0 ]
check "  and prints no sudo line" [ -z "$(grep -E '^  sudo ' "$work/system-uninstall.log")" ]

echo "solium-session, after a Solium that could not clean up"
# A stand-in solium beside a copy of the script, as the prefix has them, and a
# stand-in systemctl on PATH that logs what it is asked and answers is-active
# for solium-session.target and graphical-session.target from two files. In
# the crash case the stand-in solium kills itself with SIGTERM, which also
# shows the script's trap does not leave it ignoring that. XDG_RUNTIME_DIR is
# one of this check's own, for the script's lock.
wrap="$work/wrapper"
mkdir -p "$wrap/bin" "$wrap/fakebin" "$wrap/run"
cp "$root/dev/session/solium-session" "$wrap/bin/solium-session"
cat >"$wrap/bin/solium" <<STANDIN
#!/bin/sh
echo "\$*" >"$wrap/args"
[ -e /proc/\$\$/fd/9 ] && echo held >"$wrap/held"
case "\$(cat "$wrap/mode")" in
    crash) kill -s TERM \$\$; sleep 5 ;;
    slow) sleep 1 ;;
esac
echo gone >"$wrap/gone"
exit 0
STANDIN
cat >"$wrap/fakebin/systemctl" <<STANDIN
#!/bin/sh
case "\$*" in
    *is-active*solium-session.target*) exit "\$(cat "$wrap/active")" ;;
    *is-active*graphical-session.target*) exit "\$(cat "$wrap/graphical")" ;;
    *is-active*) echo "is-active of an unexpected unit: \$*" >>"$wrap/systemctl.log"; exit 3 ;;
esac
echo "\$*" >>"$wrap/systemctl.log"
[ -e "$wrap/gone" ] || echo "before solium had gone" >>"$wrap/systemctl.log"
STANDIN
chmod +x "$wrap/bin/solium" "$wrap/fakebin/systemctl"
stop_line="--user stop solium-session.target solium-autostart.target"
unset_line="--user unset-environment WAYLAND_DISPLAY DISPLAY XDG_CURRENT_DESKTOP XDG_SESSION_TYPE PAM_KWALLET5_LOGIN"
# solium-session with the stand-in in mode $1, is-active answering $2 for
# solium-session.target and $3 (inactive unless given) for
# graphical-session.target. The log is wrapper-$4.log, or wrapper-$1.log.
wrapped() {
    rm -f "$wrap/systemctl.log" "$wrap/gone" "$wrap/args" "$wrap/held"
    echo "$1" >"$wrap/mode"
    echo "$2" >"$wrap/active"
    echo "${3:-3}" >"$wrap/graphical"
    XDG_RUNTIME_DIR="$wrap/run" PATH="$wrap/fakebin:$PATH" "$wrap/bin/solium-session" \
        >"$work/wrapper-${4:-$1}.log" 2>&1
}
wrapped crash 0
status=$?
check "it runs solium --tty --session" grep -qx -- "--tty --session" "$wrap/args"
check "  exits as Solium did (killed by SIGTERM: 143)" [ "$status" -eq 143 ]
check "  stops the targets a crash left active" grep -qx -- "$stop_line" "$wrap/systemctl.log"
check "  and unsets what Solium exported" grep -qx -- "$unset_line" "$wrap/systemctl.log"
check "  and Solium does not hold its lock" [ ! -e "$wrap/held" ]
wrapped crash 3 3 early
check "a crash before the target started unsets what Solium may have exported" \
    grep -qx -- "$unset_line" "$wrap/systemctl.log"
check "  and stops nothing" [ -z "$(grep -x -- "$stop_line" "$wrap/systemctl.log")" ]
wrapped crash 3 0 other
check "  but not while another desktop holds graphical-session.target" [ ! -e "$wrap/systemctl.log" ]
wrapped clean 3
check "a Solium that stopped its own target is left alone" [ ! -e "$wrap/systemctl.log" ]
# A second session while one runs: the running one's wrapper holds the lock.
exec 8>>"$wrap/run/solium-session.lock"
flock -n 8
wrapped clean 3 3 second
status=$?
exec 8>&-
check "a second session is refused while one runs" [ "$status" -eq 1 -a ! -e "$wrap/args" ]
check "  says so" grep -q "already running" "$work/wrapper-second.log"
check "  and touches nothing" [ ! -e "$wrap/systemctl.log" ]
# logind's SIGTERM reaches the script too: it has to wait for Solium, and
# clean up after it rather than before.
rm -f "$wrap/systemctl.log" "$wrap/gone"
echo slow >"$wrap/mode"
echo 0 >"$wrap/active"
echo 3 >"$wrap/graphical"
XDG_RUNTIME_DIR="$wrap/run" PATH="$wrap/fakebin:$PATH" "$wrap/bin/solium-session" \
    >"$work/wrapper-term.log" 2>&1 &
wrapper_pid=$!
sleep 0.3
kill -s TERM "$wrapper_pid"
wait "$wrapper_pid"
status=$?
check "SIGTERM to it waits for Solium to go" [ "$status" -eq 0 -a -e "$wrap/gone" ]
check "  and then cleans up" grep -qx -- "$stop_line" "$wrap/systemctl.log"
check "  and not before" [ -z "$(grep -x "before solium had gone" "$wrap/systemctl.log")" ]

echo "uninstall"
DESTDIR="$destdir" "$install_sh" --uninstall --session-dir "$sessions" >"$work/uninstall.log" 2>&1
check "exits 0" [ $? -eq 0 ]
check "no file is left under DESTDIR but the configuration it copied in" \
    [ "$(count_files "$destdir")" -eq "$(count_files "$root/crates/solium/default-config")" ]
check "  which is the user's now, and kept" \
    diff -r "$root/crates/solium/default-config" "$destdir$config_home/solium"
check "  the units and the portal choice included" \
    [ ! -e "$units/solium-session.target" -a ! -e "$units/solium-autostart.target" \
        -a ! -e "$units/solium-kwallet-pam.service" -a ! -e "$portals/lilium-portals.conf" ]
check "share/solium is gone" [ ! -e "$share" ]
mapfile -t lines < <(grep -E '^  sudo ' "$work/uninstall.log")
expected="  sudo rm -f $sessions/solium.desktop"
check "exactly one sudo line: sudo rm -f <session-dir>/solium.desktop" \
    [ "${#lines[@]}:${lines[0]:-}" = "1:$expected" ]
if [[ "${#lines[@]}:${lines[0]:-}" == "1:$expected" ]]; then
    read -ra command <<<"${lines[0]#  sudo }"
    "${command[@]}"
fi
check "run without sudo, it removes the session file" [ ! -e "$sessions/solium.desktop" ]
DESTDIR="$destdir" "$install_sh" --uninstall --session-dir "$sessions" >"$work/uninstall-again.log" 2>&1
check "a second uninstall exits 0" [ $? -eq 0 ]
check "  says there is nothing installed" grep -q "nothing installed" "$work/uninstall-again.log"
check "  and prints no sudo line" [ -z "$(grep -E '^  sudo ' "$work/uninstall-again.log")" ]

if [[ "$failures" -ne 0 ]]; then
    echo "install-check: FAILED, $failures check(s); kept $work"
    exit 1
fi
rm -rf "$work"
echo "install-check: passed"
