/*
 * Hosting a Qt Quick scene inside the compositor.
 *
 * A C ABI on purpose: it is the whole surface Rust has to reason about, and it
 * is small enough to read in one sitting. Everything Qt is behind it.
 */

#ifndef SOLIUM_QML_HOST_H
#define SOLIUM_QML_HOST_H

#ifdef __cplusplus
extern "C" {
#endif

typedef struct SoliumQmlScene SoliumQmlScene;

/*
 * Qt's diagnostics, on their way *out* of C++.
 *
 * The one declaration in this header that points the other way: the host calls
 * this, and whoever links the host defines it. `crates/solium/src/qml.rs` does,
 * with one `tracing` macro per level; `dev/wirecheck` has its own, because it
 * compiles host.cpp without the compositor crate behind it.
 *
 * It is installed as Qt's message handler before QGuiApplication exists, so QML
 * binding errors, `console.log`/`console.warn`, and Qt's own warnings all
 * arrive here rather than at Qt's default handler. That handler is not worth
 * chaining to, and not merely because everything would then be said twice:
 * measured on this Fedora Qt 6.11, it writes to stderr when stderr is a
 * console and to journald when it is not. On a TTY session stderr *is* a
 * console — the VT the compositor is about to take — so every one of these
 * messages was printed underneath the desktop and reached no log at all.
 *
 * The levels below are ours rather than Qt's `QtMsgType`, whose numbering is
 * Qt's to change and does not run in severity order.
 *
 * `category` is Qt's logging category ("default", "qml", "qt.qpa.…"). `file`
 * and `function` are null and `line` is 0 in a release Qt build, so all three
 * are optional. None of the pointers outlive the call — a QMessageLogContext's
 * strings are only valid for the duration of the handler — so an
 * implementation that keeps anything has to copy it.
 *
 * It may be called from any thread: that is `qInstallMessageHandler`'s
 * contract, whatever this compositor happens to do today.
 */
#define SOLIUM_QML_LOG_DEBUG 0
#define SOLIUM_QML_LOG_INFO 1
#define SOLIUM_QML_LOG_WARN 2
#define SOLIUM_QML_LOG_ERROR 3

void solium_qml_log_from_qt(int level, const char *category, const char *message,
                            const char *file, int line, const char *function);

/*
 * Start Qt. Must be called once, before any scene, and from the thread that
 * will render. Returns 0 on failure.
 *
 * `import_path` is added to the QML import path, so every scene can reach the
 * shared design system with `import Solium`. One engine serves all scenes, so
 * that theme is a single object rather than a copy per surface.
 */
int solium_qml_start(const char *import_path);

/* Start the host on the RHI (OpenGL) scene graph rather than the software one.
 *
 * Returns 1 when Qt came up on the GPU, 0 when it did not — in which case the
 * caller must fall back to solium_qml_start(). Only one of the two may be
 * called in a process: the scene graph backend is chosen once. Calling the
 * other one afterwards returns 0 rather than quietly handing back a host on
 * the wrong backend.
 *
 * Two limits on that contract, both of which the caller has to plan around
 * rather than discover:
 *
 * 1. It cannot always return. This selects the QPA platform plugin (eglfs), and
 *    the plugin is loaded inside QGuiApplication's constructor. When a named
 *    plugin cannot initialise — not built into this Qt, or eglfs unable to open
 *    a DRM device — Qt calls qFatal and the *process aborts*. Verified here:
 *    given a plugin name that does not exist, this call dies with SIGABRT
 *    rather than returning 0. So on a machine where the GPU path is unavailable
 *    in that particular way there is no fallback, there is a crash. A caller
 *    that needs the software path to stay reachable has to decide whether the
 *    GPU path is viable *before* calling this; the return value is too late.
 *
 * 2. Returning 1 does not mean the path works. It means Qt came up on an RHI
 *    backend. Everything the GPU path actually depends on — the render control
 *    initialising, the dmabuf importing — is per scene, and is reported by
 *    solium_qml_scene_new_gpu returning NULL. There is no way back at that
 *    point: Qt fixes its scene graph backend for the life of the process, so
 *    solium_qml_start() will then correctly refuse and the caller is left with
 *    a GPU host that cannot build GPU scenes. Treat NULL from the *first*
 *    scene_new_gpu as fatal to the GPU path, not as a per-scene error.
 */
int solium_qml_start_gpu(const char *import_path);

/* The monitor the next scene built is hosted on, or NULL for none. Consumed
 * by the next solium_qml_scene_new_with or solium_qml_scene_new_gpu, which
 * gives that scene a hosting record and a QML context of its own, so
 * `Solium.monitor` names this monitor inside it while it is being built.
 * `qml::hosted::tests::the_attached_type_shares_the_solium_uri_with_the_shipped_module`. */
void solium_qml_host_next_on(const char *monitor);

/* Whether the next scene hosted on a monitor is one of Solium's own lock's
 * (#281): it reads the lock's `Lock`, `SecretField` and `SecretKeypad`, and
 * the session's models empty. Consumed by the next build, whether it
 * succeeds or not.
 * `lock_auth::tests::a_session_scene_reads_nothing_of_the_lock_and_cannot_submit`. */
void solium_qml_host_next_for_lock(int lock);

/* Whether the next scene built reads only what a lock may show, though it is
 * no lock scene: the pointer's, which is drawn over Solium's own lock. It
 * gets a QML context of its own whose `Windows`, `Workspaces`, `Apps` and
 * `Folder` are always empty, as are `Solium.status`, `Solium.dirs`, a
 * `WindowList` and a `WorkspaceList` in it. Consumed by the next build,
 * whether it succeeds or not.
 * `lock_auth::tests::the_pointer_scene_reads_only_what_a_lock_may_show`. */
void solium_qml_host_next_redacted(int redacted);

/* Whether the next scene built says how big it is through its root item: the
 * host then never writes the root's width or height, and a root that sets
 * neither takes `width` by `height` logical pixels as its implicit size. 0 for
 * a scene the host sizes, as every other is. Consumed by the next build,
 * whether it succeeds or not.
 * `qml::pointer::tests::a_scene_sized_by_its_root_keeps_its_own_size`,
 * `qml::pointer::tests::a_scene_built_after_one_sized_by_its_root_is_sized_by_the_host`. */
void solium_qml_host_next_sized_by_root(int width, int height);

/* The QML text of the next scene built, or NULL for none: that scene is
 * compiled from this text rather than read from its path, which names it and
 * is what its relative imports resolve against. Consumed by the next build,
 * whether it succeeds or not. For a scene compiled into the compositor, which
 * has to load when nothing on disk does: the native lock's fallback.
 * `lock_scene::tests::the_fallback_is_compiled_in_and_loads_with_no_file_on_disk`. */
void solium_qml_host_next_from(const char *qml);

/* The scene's root item's width and height, in logical pixels. 0 for a scene
 * with no root. `qml::pointer::tests::a_scene_sized_by_its_root_keeps_its_own_size`. */
int solium_qml_scene_root_size(const SoliumQmlScene *scene, double *width, double *height);

/* `Solium.cursor.hotspot` as the scene's root set it, in logical pixels.
 * Returns 0, writing nothing, when the root set none.
 * `qml::pointer::tests::the_hotspot_the_root_sets_is_the_scenes`. */
int solium_qml_scene_cursor_hotspot(const SoliumQmlScene *scene, double *x, double *y);

/* The pointer as `Solium.cursor` reads it, as one JSON object: `shape`,
 * `pressed`, `velocity` (`{ x, y }`), `scale`, `size`, `moving`, `from` and
 * `to` (`{ x, y }` each). Returns 0 when Qt
 * has not started, so the compositor sends it again.
 * `qml::pointer::tests::a_published_pointer_reaches_solium_cursor`. */
int solium_qml_pointer_publish(const char *json);

/* What is dragged as `Solium.drag` reads it, as one JSON object: `state`,
 * `action`, `mimeTypes`, `icon`, `width`, `height`, `margin`, `velocity`
 * (`{ x, y }`) and `progress`. Returns 0 when Qt has not started, so the
 * compositor sends it again.
 * `qml::drag::tests::a_published_drag_reaches_solium_drag`. */
int solium_qml_drag_publish(const char *json);

/* A scene that renders into a buffer we allocated.
 *
 * `dmabuf_fd` is borrowed for the call — EGL takes its own reference on the
 * buffer during the import, so the caller may close its fd as soon as this
 * returns. `modifier` is the DRM format modifier, `fourcc` the DRM fourcc.
 *
 * Returns NULL on failure, having written the reason to the warning log. There
 * is no `error` out-parameter, unlike the software constructor: every way this
 * can fail is a property of the driver or of Qt rather than of the QML, so the
 * useful detail is an EGL or GL error code and not a component error string.
 */
SoliumQmlScene *solium_qml_scene_new_gpu(const char *qml_path, int width, int height,
                                         int dmabuf_fd, int stride,
                                         unsigned long long modifier,
                                         unsigned int fourcc,
                                         const char *initial_json);

/* Render, and hand back a fence that signals when the GPU is done.
 *
 * `*fence_fd` is set to -1 when the driver gave no fence, which the caller must
 * treat as "finished" only after glFinish. Ownership passes to the caller.
 *
 * Returns 1 when it rendered, SOLIUM_QML_UNCHANGED when the scene was already
 * up to date, 0 on failure.
 */
int solium_qml_scene_render_gpu(SoliumQmlScene *scene, int *fence_fd);

/* Point an existing GPU scene at a different buffer.
 *
 * Everything above the buffer — the render control, the RHI, the QML object
 * tree and its animation state — is kept. Only the EGLImage and the texture
 * are replaced, which is the whole of what a dmabuf's fixed size forces.
 *
 * That is not a performance note. A rebuilt scene is a *new object tree*, so
 * every animation, transition and stored property in it restarts from zero —
 * and a pane's scene is sized from an animating rectangle, so it is resized on
 * every frame of every window animation. A scene rebuilt per resize does not
 * animate slowly; it never advances.
 *
 * `buffer_width` and `buffer_height` are the new buffer's size in device
 * pixels; `width` and `height` the scene's, which may be smaller, and the
 * scene is drawn into the buffer's top-left corner at that size (the rest is
 * not the compositor's to sample). `scale` is how many device pixels make a
 * logical one, as in solium_qml_scene_resize. `dmabuf_fd` is borrowed for the
 * call, exactly as it is by solium_qml_scene_new_gpu.
 *
 * Returns false and leaves the scene on its previous buffer on failure, so a
 * surface whose resize failed keeps drawing last frame's picture.
 *
 * Leaves *no* GL context current on this thread — the same postcondition as
 * solium_qml_scene_new_gpu and solium_qml_scene_free, so that a caller with no
 * renderer to restore never has to know which of the three it just called. */
bool solium_qml_scene_rebind(SoliumQmlScene *scene, int dmabuf_fd, int stride,
                             unsigned long long modifier, unsigned int fourcc,
                             int buffer_width, int buffer_height, int width, int height,
                             double scale);

/*
 * Load `qml_path` into a scene rendering at `width` x `height`.
 *
 * Returns NULL on failure, with `error` set to a description.
 */
/* Like solium_qml_scene_new, but supplies properties the component requires
 * before it is built. `initial_json` is a JSON object, or null. */
/* Forget compiled QML, so the next scene is read from disk. */
void solium_qml_clear_cache(void);

SoliumQmlScene *solium_qml_scene_new_with(const char *qml_path, int width, int height,
                                          const char *initial_json, const char **error);

SoliumQmlScene *solium_qml_scene_new(const char *qml_path, int width, int height,
                                     const char **error);

/* Destroy a scene.
 *
 * For a scene from solium_qml_scene_new_gpu, call this with that scene's own GL
 * context current — the one Qt made current inside solium_qml_scene_new_gpu,
 * not the compositor's. The texture lives in Qt's context and a GL name only
 * means anything inside the context that issued it; both contexts number their
 * textures from 1, so deleting against the wrong one would destroy an unrelated
 * object. The host checks (at the EGL level, against what it recorded at
 * import) and skips the delete rather than risk that, so getting this wrong is
 * a warning and a slightly later reclaim, not corruption. The EGLImage is
 * released either way: it belongs to a display, not a context.
 *
 * Either way, this leaves *no* context current: Qt makes its own current to
 * tear down its RHI and then releases it, whatever was current on the way in.
 * Measured — eglGetCurrentContext() is NULL on return. So the compositor has to
 * make its own context current again after freeing a GPU scene, exactly as it
 * does after rendering one. */
void solium_qml_scene_free(SoliumQmlScene *scene);

/* Resize a scene. `width` and `height` are *device* pixels — the image the
 * compositor uploads — and `scale` is how many of those make a logical one, so
 * the scene is laid out in width/scale by height/scale and rasterised at the
 * full size. See the comment on the definition: getting this the wrong way
 * round gives either half-size text or blurry chrome.
 *
 * On a GPU scene the size may change up to its buffer's, and the scene is
 * drawn into the buffer's top-left corner at it; past that this function has
 * no buffer to change to. Pass one to solium_qml_scene_rebind instead. */
void solium_qml_scene_resize(SoliumQmlScene *scene, int width, int height, double scale);

/*
 * Advance QML animations to `elapsed_ms`.
 *
 * Driven by the compositor's clock rather than Qt's own timer: there is one
 * clock in this compositor, and a QML animation running off a second one would
 * drift against every transform around it.
 */
void solium_qml_tick(long long elapsed_ms);

/*
 * Milliseconds until Qt next has work of its own: a timer due, or 0 when
 * events are already waiting. -1 when nothing is scheduled at all.
 * `qml::wake::tests::an_idle_host_does_not_wake_repeatedly`.
 */
int solium_qml_next_due_ms(void);

/*
 * One descriptor Qt's event dispatcher waits on, and for what: GLib's GPollFD
 * on every platform this builds for, field for field, so the query writes
 * straight into it.
 */
typedef struct SoliumQmlPollFd {
    int fd;
    unsigned short events;
    unsigned short revents;
} SoliumQmlPollFd;

/*
 * Everything Qt's event dispatcher would wait for if it ran its own loop:
 * `*timeout_ms` as solium_qml_next_due_ms answers it, and up to `capacity` of
 * the descriptors it polls written into `fds`. Returns how many descriptors
 * there are, which may be more than `capacity`; -1, with no descriptors and no
 * timeout, when there is no dispatcher to ask.
 * `qml::wake::tests::a_ready_descriptor_reaches_its_scene_with_no_frame_drawn`.
 */
int solium_qml_poll_set(int *timeout_ms, SoliumQmlPollFd *fds, int capacity);

/*
 * Whether anything in the process is on the animation clock, drawn or not and
 * whoever holds it: whether the animation driver is running, which it is while
 * a job that is not a pause is registered.
 * `qml::wake::tests::a_timer_beside_an_undrawn_animation_fires_with_no_frame_drawn`,
 * `qml::wake::tests::a_singleton_timer_beside_a_parentless_animation_fires_with_no_frame_drawn`,
 * `qml::wake::tests::an_idle_host_does_not_wake_repeatedly`.
 */
int solium_qml_animating(void);

/*
 * Serve Qt between frames, on the same clock solium_qml_tick advances.
 *
 * Brings the animation clock to `elapsed_ms` before any event is delivered, so
 * an animation a Timer starts here starts here; then delivers Qt's due timers,
 * posted events and ready descriptors; then, when `advance` is non-zero,
 * advances every animation to `elapsed_ms` exactly as a frame's tick would.
 * Pass 0 while a frame is pending or in flight: that frame's tick advances
 * them. Returns 1 when any of it turned a clean scene dirty.
 * `qml::wake::tests::an_animation_a_timer_starts_between_frames_starts_at_the_timer`.
 */
int solium_qml_drain(long long elapsed_ms, int advance);

/*
 * The compositor's clock, in milliseconds, as solium_qml_tick or
 * solium_qml_drain last brought it: what a value that moves with time (a
 * media player's position, #379) is worked out against when it is read.
 * 0 before the host has started.
 */
long long solium_qml_clock_ms(void);

/*
 * For tests: watch `fd` for reading from inside Qt, with a QSocketNotifier the
 * scene's root owns, adding the bytes each read gets to the int property
 * `name`; end of file stops the watch. `fd` must stay open until the scene is
 * freed. Returns 0 when there is no scene to own the notifier.
 * `qml::wake::tests::a_ready_descriptor_reaches_its_scene_with_no_frame_drawn`.
 */
int solium_qml_scene_watch_for_test(SoliumQmlScene *scene, int fd, const char *name);
/* For tests: an object let go of with deleteLater from outside any event, and,
 * given no scene, whether it has been deleted yet (`qml/host.cpp`). */
int solium_qml_let_go_for_test(SoliumQmlScene *scene);

/*
 * Wait, up to `timeout_ms`, until Qt's worker-script thread has handled
 * everything posted to it before the call: among it, the delete of each
 * freed scene's `WorkerScript` engine, which must not run into the process's
 * exit (#503, `qml/host.cpp`). 1 when it has, or when there is no such thread;
 * 0 when the time ran out first. On the Qt thread. The test harness calls it
 * after each piece of work it runs there:
 * `qml::tests::the_qt_threads_work_ends_with_the_worker_scripts_it_freed_gone`.
 */
int solium_qml_settle_workers(int timeout_ms);

/*
 * For tests: which `Solium.Theme` an engine given `import_path` the way the
 * compositor's own is given it resolves, read as the int property `mark` off
 * that singleton; INT_MIN when nothing resolves. A fresh engine of its own,
 * after Qt has started. `qml::hosting_tests::the_shipped_theme_is_found_before_a_users_own`.
 */
int solium_qml_theme_mark_for_test(const char *import_path);

/*
 * For tests: the class name of the platform input context Qt built, or
 * "none". Qt has no public way to ask, so this goes through libQt6Gui's
 * exported private symbols, as spike SVC-S13 did; "?" when they are not
 * there. Valid until the next call.
 * `launch::tests::the_compositors_qt_takes_no_input_method_from_the_session`,
 * whose control run is how a probe that sees nothing is told apart.
 */
const char *solium_qml_input_context_for_test(void);

/* Returned by a render that was skipped because nothing had changed. */
#define SOLIUM_QML_UNCHANGED 2

/*
 * Render the scene if it has changed.
 *
 * Returns 1 when it rendered, SOLIUM_QML_UNCHANGED when the scene was already
 * up to date (the previous pixels are still valid), 0 on failure.
 */
int solium_qml_scene_render(SoliumQmlScene *scene);
int solium_qml_scene_dirty(const SoliumQmlScene *scene);

/*
 * Whether an animation inside this scene is still running.
 *
 * Not the same question as solium_qml_scene_dirty, and the compositor needs
 * both: a running animation leaves the scene clean on any tick that does not
 * move a rendered property, including the tick that starts it. See the long
 * note at the definition for what was measured, and for why
 * QAnimationDriver::isRunning() is not the answer on its own: it is the
 * process's, and only its "no" answers for every scene. `still` non-zero
 * says the caller knows nothing can be on the clock (the clock was still
 * after Qt last ran its queue, and Qt has not been touched since): then this
 * walks nothing and answers 0.
 */
int solium_qml_scene_animating(const SoliumQmlScene *scene, int still);

/* For the tests: how many scenes solium_qml_scene_animating has walked, and
 * whether it found QtQuick's classes to look for by pointer. */
unsigned long long solium_qml_census_walks(void);
int solium_qml_census_classes_found(void);

/*
 * Keep a scene but stop it ticking (`quiet` non-zero), or start it again: its
 * running Timers stopped and root animations paused, and its changes asking
 * for no frame. A native lock's scenes while the session is unlocked.
 */
void solium_qml_scene_set_quiet(SoliumQmlScene *scene, int quiet);

/* Whether a Timer or an animation in the scene is running: for tests. */
int solium_qml_scene_ticking(const SoliumQmlScene *scene);

/*
 * The pixels of the last render: premultiplied ARGB32, `*stride` bytes per row.
 *
 * Owned by the scene and valid until the next render or resize.
 */
const unsigned char *solium_qml_scene_pixels(const SoliumQmlScene *scene, int *stride);

/*
 * Read a string property and clear it, returning NULL when it was empty.
 *
 * How QML reports back: a button sets `action`, the compositor takes it. One
 * direction, one owner — a property the compositor also wrote would be two
 * authorities over one piece of state.
 *
 * The returned pointer is owned by the scene and valid until the next call.
 */
const char *solium_qml_scene_take_string(SoliumQmlScene *scene, const char *name);

void solium_qml_scene_set_string(SoliumQmlScene *scene, const char *name, const char *value);
void solium_qml_scene_set_bool(SoliumQmlScene *scene, const char *name, int value);
void solium_qml_scene_set_int(SoliumQmlScene *scene, const char *name, int value);

/* Write one property of the scene's root from a JSON value: a number, a
 * string, a boolean, null, an array or an object (which a `var` property
 * receives as a JavaScript object). `path` is a property path, as
 * solium_qml_scene_get_int's is, so `panel.open` reaches a grouped property,
 * here and in the initial properties a scene is built with.
 * Returns 1 when the property exists and took the value, 0 otherwise.
 * `scripted::tests::a_redeclared_property_is_written_into_the_live_scene`,
 * `scripted::tests::a_table_a_list_and_a_dotted_key_reach_the_live_scene`,
 * `scripted::tests::a_dotted_key_reaches_a_freshly_built_scene`. */
int solium_qml_scene_set_json(SoliumQmlScene *scene, const char *path, const char *json_value);

/* Read a whole-number property.
 *
 * `name` is a property *path*, not only a property name: `insetTop` and
 * `insets.top` both work, and the difference is why this goes through
 * QQmlProperty rather than QObject::property. QObject::property looks the whole
 * string up in the metaobject in one piece, so a dotted path finds nothing,
 * hands back an invalid QVariant, and `toInt()` turns that into a perfectly
 * plausible 0 — a style reserving 32 pixels at the top read back as reserving
 * none, with no error anywhere and the client drawn over its own titlebar. A
 * grouped property is a child QObject held in a property, and walking to it is
 * exactly what QQmlProperty does. Every shipped decoration reads flat names
 * (`insetTop`), so nothing noticed until `PaneStyle.insets` arrived.
 *
 * A path that resolves to nothing still reads 0, as it always has.
 */
int solium_qml_scene_get_int(const SoliumQmlScene *scene, const char *name);

/* How many times this process has looked a property's name up to read it, for
 * the test that it does so once a name and not once a read. */
unsigned long long solium_qml_property_lookups(void);

/* Read a bool property. Non-clearing: this is state QML owns and we observe.
 * Path-aware, exactly as solium_qml_scene_get_int is and for the same reason. */
int solium_qml_scene_get_bool(const SoliumQmlScene *scene, const char *name);

/* Read a number property, or `fallback` when the scene declares no property
 * by that path or it does not read as a number: a layer's `layerOpacity` is 1
 * where the layer never mentions it. Path-aware, as solium_qml_scene_get_int
 * is. `decoration::tests::a_layers_opacity_is_its_roots_and_one_when_it_has_none`. */
double solium_qml_scene_get_real(const SoliumQmlScene *scene, const char *name, double fallback);

/* How many Layer children the style declares.
 *
 * -1 if the root is not a PaneStyle, which is how a bundle with the wrong root
 * object is reported: no `layers` property, or one that is not a list. 0 is a
 * PaneStyle that declares no layers — a different complaint, and the caller's
 * to make.
 */
int solium_qml_scene_layer_count(const SoliumQmlScene *scene);

/* One field of one layer, as a string. "depth", "bleed", "source", "name".
 *
 * `bleed` comes back as a bare number or as a JSON object, because that is how
 * it is written: `bleed: 24` and `bleed: { "top": 48 }` are both legal and the
 * QML property is a `var`. Normalising it to JSON here means the Rust side has
 * one parser rather than a QVariant type switch reproduced across the ABI.
 *
 * NULL when the layer has no such property, which is also how an Item that is
 * not a Layer is reported — `layers` is a `list<Item>` and accepts any Item.
 *
 * The returned pointer is valid until the next call to this function on this
 * thread, and the caller copies it.
 */
const char *solium_qml_scene_layer_field(const SoliumQmlScene *scene, int index,
                                         const char *field);

/* One element of a string-list property, or NULL once `index` is past the end.
 *
 * `name` is a property *path*, exactly as solium_qml_scene_get_int's is.
 *
 * `PaneStyle.requires` is what this is for: a style says what it needs of the
 * machine it is loaded on, and is refused for wanting it when it cannot have
 * it. A list rather than a flag so that `["gpu", "effects/2"]` is versioning
 * through the same mechanism, which is why this reads a list rather than a
 * joined string.
 *
 * An empty element reads back as "" and only the end is NULL, so a list holding
 * an empty string is not mistaken for a shorter one.
 *
 * The returned pointer is valid until the next call to this function on this
 * thread, and the caller copies it.
 */
const char *solium_qml_scene_string_at(const SoliumQmlScene *scene, const char *name, int index);

/* Pointer input, in scene coordinates. `pressed`: 1 down, 0 up, -1 motion. */
void solium_qml_scene_pointer(SoliumQmlScene *scene, double x, double y, int pressed);

/* Pointer input, in scene coordinates, with everything a scene can be told.
 * `kind`: 0 motion, 1 press, 2 release, 3 wheel. `button` is the Qt button a
 * press or release is of; `buttons` the Qt buttons held after it;
 * `modifiers` Qt's keyboard modifiers; `time` when it happened, in
 * milliseconds on the compositor's clock. A press that doubles the one before
 * it, by Qt's rule, is followed by a double-click. The wheel's deltas are
 * Qt's `angleDelta` (eighths of a degree, 120 a notch, positive away from the
 * user) and `pixelDelta`.
 * `qml::hosted::tests::a_right_press_reaches_a_mouse_area_as_the_right_button`,
 * `qml::hosted::tests::the_wheel_reaches_a_wheel_handler_with_its_angle`,
 * `qml::hosted::tests::a_double_press_on_a_mouse_area_is_one_double_click`,
 * `qml::hosted::tests::a_tap_handler_counts_taps_by_when_they_happened`. */
void solium_qml_scene_touch_event(SoliumQmlScene *scene, int kind, int id,
                                  double x, double y, unsigned long long time);
void solium_qml_scene_pointer_event(SoliumQmlScene *scene, int kind, double x, double y,
                                    unsigned button, unsigned buttons, unsigned modifiers,
                                    unsigned long long time, double angle_x, double angle_y,
                                    double pixel_x, double pixel_y);

/* What the scene's items, and its open popups, claim at a point in scene
 * coordinates: 0 nothing, 1 hover, 2 a press.
 * `qml::hosted::tests::the_item_tree_decides_what_a_point_claims`,
 * `qml::hosted::tests::an_open_controls_popup_claims_its_press`. */
int solium_qml_scene_hit(const SoliumQmlScene *scene, double x, double y);

/* The pointer has left the scene: whatever it hovered is hovered no longer.
 * `qml::hosted::tests::a_left_scene_drops_its_hover`. */
void solium_qml_scene_pointer_leave(SoliumQmlScene *scene);

/* The `SecretKeypad` key at a point in scene coordinates, counted row by row
 * from 0, or -1 when no visible keypad is there. Rust asks before a press or
 * a finger reaches a lock scene, and a press on a key never reaches it.
 * `lock_auth::tests::a_keypad_key_types_into_the_secret_and_its_scene_never_hears_which`. */
int solium_qml_scene_keypad_at(const SoliumQmlScene *scene, double x, double y);

/* Whether a point in scene coordinates is within `margin` logical pixels of a
 * visible `SecretKeypad`: where the pointer's motion is kept from a lock
 * scene, so not even its way to a key is the scene's.
 * `lock_auth::tests::the_pointer_near_the_keypad_is_kept_from_the_scene`. */
int solium_qml_scene_keypad_near(const SoliumQmlScene *scene, double x, double y,
                                 double margin);

/* The native lock's state for the lock scenes' `Lock`, `SecretField` and
 * `SecretKeypad`, as one JSON object. 0 when Qt has not started.
 * `lock_auth::tests::the_fallback_shows_what_is_typed_as_dots`. */
int solium_qml_lock_publish(const char *json);

/* `Lock.submit()` (1) and `Lock.clear()` (2) since the last call, as bits. */
int solium_qml_lock_take_requests(void);

/* Every method, signal and property `which` ("lock", "field", "keypad")
 * declares itself, one per line. For tests. */
const char *solium_qml_lock_api_for_test(const char *which);

/* The scene's reserve, when it changed since the last take: returns 1 and
 * writes top, right, bottom and left into `edges` (negative is unset). 0
 * when it did not change, or for a scene that is not hosted.
 * `qml::hosted::tests::a_scene_reserve_is_reported_once_per_change`,
 * `qml::hosted::tests::an_unhosted_scene_may_bind_a_reserve_and_reserves_nothing`. */
int solium_qml_scene_take_reserve(SoliumQmlScene *scene, int *edges);

/* The scene's grab, when it changed since the last take: 1 and the newest
 * active grab's name in `*name` (valid until the next call), 0 when none is
 * active, -1 when nothing changed or for a scene that is not hosted. A scene
 * says what it has at its first take, whatever it is.
 * `qml::hosted::tests::a_grab_is_held_while_active_and_dismissed_on_request`,
 * `qml::hosted::tests::a_scene_with_no_active_grab_says_so_once`,
 * `qml::hosted::tests::a_scenes_newest_grab_is_reported_and_every_active_one_counts`. */
int solium_qml_scene_take_grab(SoliumQmlScene *scene, const char **name);

/* Whether a point in scene coordinates is inside any active grab's visible
 * target, by the target's own `contains()`.
 * `qml::hosted::tests::a_grab_is_held_while_active_and_dismissed_on_request`,
 * `qml::hosted::tests::a_scenes_newest_grab_is_reported_and_every_active_one_counts`. */
int solium_qml_scene_grab_contains(const SoliumQmlScene *scene, double x, double y);

/* Dismiss every active grab of the scene, newest first: each hears
 * `dismissed`.
 * `qml::hosted::tests::a_scenes_newest_grab_is_reported_and_every_active_one_counts`. */
void solium_qml_scene_dismiss(SoliumQmlScene *scene);

/* Who in the scene wants the keyboard, when that changed since the last
 * take: 1, with the holding item's claims in `*claims`, one per line, as the
 * scene spells them (a combination never holds a newline; valid until the
 * next call), 0 when no visible item wants it, -1 when nothing changed. A
 * scene says what it has at its first take. Ruling 14.
 * `qml::hosted::tests::a_field_that_wants_the_keyboard_reports_its_claims`,
 * `qml::hosted::tests::an_invisible_field_does_not_hold_the_keyboard`. */
int solium_qml_scene_take_keyboard(SoliumQmlScene *scene, const char **claims);

/* One key, to the scene's focused item: `qt_key` a Qt::Key, `modifiers`
 * Qt's, `text` what it types (UTF-8, from the compositor's xkb state),
 * `scan_code` the xkb keycode.
 * `qml::hosted::tests::text_typed_on_russian_reaches_the_field`. */
void solium_qml_scene_key(SoliumQmlScene *scene, int pressed, int qt_key, unsigned modifiers,
                          const char *text, int autorepeat, unsigned scan_code);

/* The compositor has taken the keyboard back: the holding item loses its
 * focus, so a `wants: activeFocus` binding lets go.
 * `qml::hosted::tests::a_field_that_wants_the_keyboard_reports_its_claims`. */
void solium_qml_scene_let_go_keyboard(SoliumQmlScene *scene);

/* The oldest action the scene queued with `Solium.send`, popped: 1 with its
 * name and its data as `{"data": ...}` JSON (both valid until the next
 * call), 0 when none is queued. Ruling 15.
 * `qml::hosted::tests::solium_send_queues_every_action_with_its_data_in_order`. */
int solium_qml_scene_take_action(SoliumQmlScene *scene, const char **action,
                                 const char **data_json);

/* The models hosted scenes read, by number.
 * `qml::hosted::tests::a_published_monitor_reaches_solium_monitor_in_its_scene`. */
#define SOLIUM_QML_ROWS_MONITORS 0
#define SOLIUM_QML_ROWS_WINDOWS 1
#define SOLIUM_QML_ROWS_WORKSPACES 2
#define SOLIUM_QML_ROWS_APPS 3
#define SOLIUM_QML_ROWS_FOLDER 4
/* `Notifications.banners` and `.history` (#346, notifications.h). */
#define SOLIUM_QML_ROWS_NOTIFICATION_BANNERS 5
#define SOLIUM_QML_ROWS_NOTIFICATION_HISTORY 6
/* `Audio.outputs` and `.inputs` (#347, audio.h). */
#define SOLIUM_QML_ROWS_AUDIO_OUTPUTS 7
#define SOLIUM_QML_ROWS_AUDIO_INPUTS 8
/* `Tray.items` (#363, tray.h). */
#define SOLIUM_QML_ROWS_TRAY 9
/* `Media.players` (#379, media.h). */
#define SOLIUM_QML_ROWS_MEDIA 10
/* `Audio.streams` (#416, audio.h). */
#define SOLIUM_QML_ROWS_AUDIO_STREAMS 11
/* The machine's services' lists (#167, system.h). */
#define SOLIUM_QML_ROWS_NETWORK_DEVICES 12
#define SOLIUM_QML_ROWS_ACCESS_POINTS 13
#define SOLIUM_QML_ROWS_VPNS 14
#define SOLIUM_QML_ROWS_BLUETOOTH_DEVICES 15
#define SOLIUM_QML_ROWS_BATTERIES 16
#define SOLIUM_QML_ROWS_PANELS 17
#define SOLIUM_QML_ROWS_INHIBITORS 18
#define SOLIUM_QML_ROWS_END 19

/* One of those services' own values, as a JSON object (`Which`'s number):
 * 1 when Qt took it. And an action it refused. And which of them a scene has
 * read, as bits: `qml::hosted::tests::a_service_is_wanted_once_a_scene_reads_it`. */
int solium_qml_set_service(int service, const char *json);
void solium_qml_service_failed(int service, const char *action, const char *error);
int solium_qml_system_wanted(void);
/* What a `SecretField` in a session's scene shows of what is typed for a
 * network's password: how much, whether it is all selected, and whether it
 * is taken now. And whether a scene shows one.
 * `input::tests::a_network_password_is_typed_past_the_scene`. */
int solium_qml_set_typed(int length, int selected, int accepting);
int solium_qml_scene_has_secret_field(const SoliumQmlScene *scene);

/* Apply one batch of row operations, rendered by `crate::models::diff::render`,
 * to a model: in order, every row's values written before any row is
 * announced, and each row announced once.
 * `qml::hosted::tests::a_published_monitor_reaches_solium_monitor_in_its_scene`.
 * Returns 1 when Qt took the whole batch and 0, having taken none of it, when
 * it did not, as for a step that does not match the rows held or text that is
 * not a batch.
 * `qml::hosted::tests::a_batch_that_does_not_match_the_rows_held_is_refused`,
 * `qml::hosted::tests::a_refused_batch_takes_none_of_its_steps`. */
int solium_qml_rows_apply(int model, const char *ops_json);

/* What `Solium.status` reads: the text `sol.status` set. 1 when Qt took it.
 * `qml::hosted::tests::the_workspaces_model_its_list_and_its_facades`. */
int solium_qml_set_status(const char *text);

/* `Workspaces.arrangement`, from JSON. 1 when Qt took it.
 * `models::tests::publish_models_carries_the_workspaces_the_status_and_the_arrangement`. */
int solium_qml_set_arrangement(const char *json);

/* `Apps.ready`: false until the first scan completes. 1 when Qt took it. */
int solium_qml_set_apps_ready(int ready);

/* `Solium.dirs.desktop`: `crate::folder::desktop_dir`, "" when nothing names
 * one. 1 when Qt took it. */
int solium_qml_set_dirs_desktop(const char *text);

#ifdef __cplusplus
}

/* A scene asks the compositor for something that changes none of its own
 * pixels, a material's param say: the next drain reports it, so a frame is
 * asked for. `qml::region::tests::a_changed_material_asks_for_a_frame`. */
void solium_qml_touched();

struct SoliumHosting;
/* Whether the process draws its scenes on the GPU. */
bool solium_qml_by_gpu();
/* Have the scene of a hosting record drawn again, or its items laid out. */
void solium_hosting_ask(SoliumHosting *hosting);
void solium_hosting_polish(SoliumHosting *hosting);

/* The one JavaScript engine every scene is in, or null before it starts. */
class QJSEngine;
QJSEngine *solium_qml_js_engine();
#endif

#endif /* SOLIUM_QML_HOST_H */
