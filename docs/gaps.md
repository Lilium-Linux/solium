# Known limitations

Solium is alpha. This page describes compatibility gaps and known risks in the
current implementation, checked against `stage` and the tracker on 2026-11-05.
It is a guide to affected workflows, not an exhaustive protocol inventory or a
promise about priority.

Use the [project board](https://github.com/orgs/Lilium-Linux/projects/2) for
current work and the [`daily-drive` queue](https://github.com/Lilium-Linux/solium/issues?q=is%3Aissue%20is%3Aopen%20label%3Adaily-drive)
for daily-use priorities. [Status](status.md) describes what is implemented;
[roadmap](roadmap.md) describes the longer-term direction.

## Input and accessibility

| Limitation | Impact | Tracking |
|---|---|---|
| Input methods | `text-input-v3` supplies focus and caret information, but there is no input-method integration for IMEs or an on-screen keyboard. | [#26](https://github.com/Lilium-Linux/solium/issues/26), [#55](https://github.com/Lilium-Linux/solium/issues/55) |
| Gestures | Client pinch/swipe protocols and configurable compositor gestures remain incomplete. | [#70](https://github.com/Lilium-Linux/solium/issues/70), [#252](https://github.com/Lilium-Linux/solium/issues/252), [#7](https://github.com/Lilium-Linux/solium/issues/7) |
| Tablet tools | No tablet-v2 support for pen pressure and stylus tools. | [#62](https://github.com/Lilium-Linux/solium/issues/62) |

Keyboard layouts, repeat, tap-to-click, per-device libinput settings and
binding a touchscreen to its monitor are implemented; they are not missing
features. See
[input configuration](ricing.md) for defaults and overrides.

## External shells and desktop tools

Hosted QML scenes can read `Windows`, `Workspaces`, `Monitors`, `Apps` and
`Folder`. A shell that is its own program reaches the same through Wayland
protocols: it can list and manage windows (foreign-toplevel,
[#50](https://github.com/Lilium-Linux/solium/issues/50)), see and switch workspaces (ext-workspace, [#60](https://github.com/Lilium-Linux/solium/issues/60)),
arrange monitors (output management, [#51](https://github.com/Lilium-Linux/solium/issues/51)), capture one window for a
screen share ([#47](https://github.com/Lilium-Linux/solium/issues/47)) and have what is behind its surface blurred
(ext-background-effect, [#78](https://github.com/Lilium-Linux/solium/issues/78)). What is still missing:

| Limitation | Impact | Tracking |
|---|---|---|
| Clipboard managers | Data-control (wlr and ext) works, but every client is offered it, so any client can read every copy without focus. Limiting it to trusted clients needs security-context. | [#68](https://github.com/Lilium-Linux/solium/issues/68) |
| Client-supplied window icons | Application icons resolve through desktop files; per-toplevel icons through xdg-toplevel-icon are unavailable. | [#73](https://github.com/Lilium-Linux/solium/issues/73) |
| Portals | Screencopy and session portal configuration exist. Region screenshots keep hosted scenes and layers, recording clients get DMA-BUF feedback and upright buffers, and layer-shell choosers such as slurp get the keyboard; screen sharing through xdg-desktop-portal-wlr streams in a nested session (`dev/screencast-check.sh`) and through a browser. A run on hardware remains, a browser sharing a rotated output receives its frames upside down, and file-chooser grants and parenting are untested. | [#83](https://github.com/Lilium-Linux/solium/issues/83) |
| Desktop services | The default configuration has a taskbar and search. Solium is the notification server, reads audio from PipeWire, follows media players over MPRIS and hosts the tray, for scenes and Lua (#346, #347, #379, #363), and network, Bluetooth, power, brightness and the session's own actions (#167) with no password for an enterprise network and no secrets for a VPN that asks for them; every application's playback stream is listed and matched to its window (#416) but audio has no levels or ports, and notifications have no inline reply, grouping, history on disk or focus modes. | [#169](https://github.com/Lilium-Linux/solium/issues/169) |
| Native lock screen | Solium's own lock is the session's by default, taken by logind's `Lock`, sleep, `idle.lock_after`, `sol.lock_now` and `super+ctrl+l`, and it has run on hardware on a Surface Pro 7. A PIN (`solium pin set`) unlocks it in place of the password, with the password needed after a restart, after `lock.pin.attempts` wrong PINs and every `lock.pin.password_after_hours`; it has run on the same Surface and waits for a security review. What is drawn over it, the lock's scenes and the pointer's, sees no windows, workspaces or apps at all, only notifications (#346): what a lock may show of the rest (redaction in place), media on the lock, hiding notifications there, fingerprint, and glass behind the passcode are later work. | [#281](https://github.com/Lilium-Linux/solium/issues/281) |

## Displays, rendering and gaming

| Limitation | Impact | Tracking |
|---|---|---|
| Explicit sync | linux-drm-syncobj-v1 is implemented ([#59](https://github.com/Lilium-Linux/solium/issues/59)), offered when dmabuf and DRM syncobj-eventfd are supported. Vulkan/NVIDIA session, scanout and resume validation remains a hardware check; use `dev/explicit-sync-tty.sh`. | [#65](https://github.com/Lilium-Linux/solium/issues/65) |
| Multiple GPUs | `session.gpu` chooses the card that runs the desktop. Monitors in another one stay dark, and the log names them. | [#63](https://github.com/Lilium-Linux/solium/issues/63) |
| Monitor identity and mirroring | Configuration matches connectors; stable panel identity and mirrored outputs remain open. | [#44](https://github.com/Lilium-Linux/solium/issues/44), [#45](https://github.com/Lilium-Linux/solium/issues/45) |
| Runtime rotation | Output transform is applied when an output is added; automatic/runtime rotation is incomplete. | [#80](https://github.com/Lilium-Linux/solium/issues/80) |
| HDR and color management | `hdr = true` on a monitor drives it in PQ and BT.2020 at ten bits, with SDR content at `sdr_white`, and clients describe their surfaces through wp_color_management_v1. What a real driver and panel make of it remains a hardware check; use `dev/hdr-tty.sh`. Tone mapping, linear-light blending, ICC profiles, HLG, and HDR through effects and captures remain open. | [#46](https://github.com/Lilium-Linux/solium/issues/46), [#77](https://github.com/Lilium-Linux/solium/issues/77), [#248](https://github.com/Lilium-Linux/solium/issues/248), [#249](https://github.com/Lilium-Linux/solium/issues/249), [#250](https://github.com/Lilium-Linux/solium/issues/250), [#251](https://github.com/Lilium-Linux/solium/issues/251) |
| Night light | Solium's own and `wlr-gamma-control` are set in the display's gamma table, between two frames and not with one: a step taken while a screen draws every refresh can cost it one. A monitor whose driver has no table has neither. | [#69](https://github.com/Lilium-Linux/solium/issues/69) |
| Game presentation | Direct scanout, `vrr = "fullscreen"` and tearing flips are in and need checks on hardware: which drivers take the flips, and how displays take the switches. | [#37](https://github.com/Lilium-Linux/solium/issues/37), [#243](https://github.com/Lilium-Linux/solium/issues/243), [#244](https://github.com/Lilium-Linux/solium/issues/244) |
| Client frame pacing | fifo and commit-timing are not implemented. | [#76](https://github.com/Lilium-Linux/solium/issues/76) |
| VR and streaming | DRM leasing is open work. Virtual monitors and GPU screencopy for a stream exist and have run nested ([`examples/sunshine`](../examples/sunshine/README.md)); a real Sunshine stream, and a session with every display off, have not been tried. | [#247](https://github.com/Lilium-Linux/solium/issues/247), [#246](https://github.com/Lilium-Linux/solium/issues/246) |

## Window behavior and effects

| Limitation | Impact | Tracking |
|---|---|---|
| Close confirmation | An application asking for confirmation can disappear during close grace and return afterward. | [#231](https://github.com/Lilium-Linux/solium/issues/231) |
| Focus policy | A window an application opens by itself still takes the keyboard, unless a window rule says `focus = false`, and an X11 window asking to be activated is not answered; related correctness follow-ups remain open. | [#258](https://github.com/Lilium-Linux/solium/issues/258) |
| Frame styles | Per-window style selection and individual frame input problems remain tracked. | [#234](https://github.com/Lilium-Linux/solium/issues/234), [#158](https://github.com/Lilium-Linux/solium/issues/158) |
| User QML overrides | The shipped Solium module can win over user QML; do not assume a user Theme.qml will override it. | [#88](https://github.com/Lilium-Linux/solium/issues/88) |
| Live effect tuning | Effect files and shipped effects exist; schema-driven live tuning and presets remain planned. | [#259](https://github.com/Lilium-Linux/solium/issues/259) |
| Fast-resize glass | Backdrop quality during very fast resize still needs work. | [#262](https://github.com/Lilium-Linux/solium/issues/262) |
| Minimizing and morphs | Minimize and its way back exist (#30), with the genie into a fixed strip; and an item of one scene becomes an item of another (`Solium.morph`); an effects-driven minimize, live icon anchors, and a flight between monitors or of a window's own picture do not. | [#202](https://github.com/Lilium-Linux/solium/issues/202), [#204](https://github.com/Lilium-Linux/solium/issues/204), [#205](https://github.com/Lilium-Linux/solium/issues/205), [#206](https://github.com/Lilium-Linux/solium/issues/206), [#207](https://github.com/Lilium-Linux/solium/issues/207) |
| Other client protocols | Security-context and alpha-modifier remain missing. | [#68](https://github.com/Lilium-Linux/solium/issues/68), [#75](https://github.com/Lilium-Linux/solium/issues/75) |

## Session and reliability

| Limitation | Impact | Tracking |
|---|---|---|
| Hardware validation | Long hardware soaks remain a release-readiness check; nested tests cannot establish their reliability. Suspend and resume, closing and opening the lid included, were checked by hand on a Surface Pro 7 and a laptop (#64). | [#65](https://github.com/Lilium-Linux/solium/issues/65) |
| X11 launch placeholders | An X11 application may fail to replace its loading pane. | [#180](https://github.com/Lilium-Linux/solium/issues/180) |
| XWayland selections | The selection-flush workaround still needs upstream follow-up. | [#40](https://github.com/Lilium-Linux/solium/issues/40) |
| Drags of X11 applications | A drag an X11 application begins stays within XWayland: it cannot be dropped on a Wayland application, nor a Wayland application's on it, and the `drag` table, its scenes, effects and events do not apply to it. | |
| Crash recovery | A compositor crash ends the graphical session; applications are not recovered into a replacement compositor. | [#82](https://github.com/Lilium-Linux/solium/issues/82) |
| Distribution packages | Fedora 44 and 45 packages are built in [COPR](https://copr.fedorainfracloud.org/coprs/liliumlinux/solium/) from every push to `stage` (`solium-stage`) and every release (`solium`), and update with `dnf upgrade` ([#486](https://github.com/Lilium-Linux/solium/issues/486)). Other distributions, Arch first, have no package yet. | [#66](https://github.com/Lilium-Linux/solium/issues/66) |
| Test reliability | Parallel test crashes and timing-sensitive scenarios can undermine gate confidence and need investigation. | [#241](https://github.com/Lilium-Linux/solium/issues/241), [#256](https://github.com/Lilium-Linux/solium/issues/256) |

Logind lock/sleep handling is implemented, as is the input-startup fix. logind's
`Lock` and sleep take Solium's own lock screen (#281), or run `lock.command`
when one is set.
Their implementation does not replace suspend/resume testing on each machine.

For protocol validation, use the [external probes](../dev/README.md#wl-probe)
and `wayland-info` against the Solium socket. A global being advertised does
not establish every request's behavior. Backend-specific globals can differ.
Additional protocol requests are tracked under
[#79](https://github.com/Lilium-Linux/solium/issues/79).
