/*
 * The attached `Solium` object, and the rows it hands out.
 *
 * Every `Solium.<name>` a hosted scene writes or reads is a property of
 * SoliumAttached. A scene is "hosted" when the compositor built it for one
 * instance of a `sol.surface` on one monitor; it then carries a SoliumHosting
 * record, found from any object of its tree through its QML context.
 * `qml::hosted::tests::the_attached_type_shares_the_solium_uri_with_the_shipped_module`,
 * `scripted::tests::a_surface_instance_is_hosted_on_its_monitor`.
 */
#ifndef SOLIUM_QML_ATTACHED_H
#define SOLIUM_QML_ATTACHED_H

#include <QtCore/QHash>
#include <QtCore/QObject>
#include <QtCore/QByteArray>
#include <QtCore/QList>
#include <QtCore/QPointer>
#include <QtCore/QPointF>
#include <QtCore/QRectF>
#include <QtCore/QString>
#include <QtCore/QStringList>
#include <QtCore/QVariant>
#include <QtCore/QVariantMap>
#include <QtCore/QPair>
#include <QtQml/QJSValue>
#include <QtQml/QQmlParserStatus>
#include <QtQml/qqml.h>
#include <QtQuick/QQuickItem>

#include <utility>

#include "drag.h"
#include "morph.h"
#include "pointer.h"
#include "popout.h"

class QQmlContext;

/* The URI every native type is registered under: "Solium", the URI the
 * QML-only module has too, so one `import Solium` reaches both.
 * `qml::hosted::tests::the_attached_type_shares_the_solium_uri_with_the_shipped_module`. */
#define SOLIUM_NATIVE_URI "Solium"

/* One row of a model. Abstract: each kind of row declares its own typed
 * properties and its own `changed` signal. */
class SoliumRow : public QObject
{
    Q_OBJECT
public:
    using QObject::QObject;
    ~SoliumRow() override = default;

    QList<QByteArray> assign(const QVariantMap &next);
    QVariant value(const char *role) const { return values.value(QString::fromLatin1(role)); }
    virtual void announce() = 0;

    QVariantMap values;
    bool present = false;
};

/* A rectangle a row carries, `{ x, y, width, height }`, as QML's `rect`.
 * `qml::hosted::tests::a_published_monitor_reaches_solium_monitor_in_its_scene`. */
QRectF solium_rect(const QVariant &value);

/* A monitor's row: what `Solium.monitor` is, and one row of `Monitors`. Its
 * name, its whole and work areas in the global space, its scale, its
 * transform, whether it is the primary monitor, what is reserved on each
 * edge, its power, whether the pointer is on it and whether it is the active
 * one, all announced by one `changed` per batch.
 * `qml::hosted::tests::a_published_monitor_reaches_solium_monitor_in_its_scene`,
 * `qml::hosted::tests::the_monitors_model_lists_every_row_and_changes_one_role_at_a_time`,
 * `models::monitors::tests::a_monitor_row_says_what_is_reserved_and_where_the_pointer_is`. */
class SoliumMonitor : public SoliumRow
{
    Q_OBJECT
    Q_PROPERTY(bool present READ isPresent NOTIFY changed)
    Q_PROPERTY(bool valid READ isPresent NOTIFY changed)
    Q_PROPERTY(QString name READ name NOTIFY changed)
    Q_PROPERTY(QRectF whole READ whole NOTIFY changed)
    Q_PROPERTY(QRectF area READ area NOTIFY changed)
    Q_PROPERTY(double scale READ scale NOTIFY changed)
    Q_PROPERTY(QString transform READ transform NOTIFY changed)
    Q_PROPERTY(bool primary READ primary NOTIFY changed)
    Q_PROPERTY(QVariantMap reserved READ reserved NOTIFY changed)
    Q_PROPERTY(QString power READ power NOTIFY changed)
    Q_PROPERTY(bool pointer READ pointer NOTIFY changed)
    Q_PROPERTY(bool active READ active NOTIFY changed)
public:
    using SoliumRow::SoliumRow;
    bool isPresent() const { return present; }
    QString name() const { return value("name").toString(); }
    QRectF whole() const { return solium_rect(value("whole")); }
    QRectF area() const { return solium_rect(value("area")); }
    double scale() const { return value("scale").toDouble(); }
    QString transform() const { return value("transform").toString(); }
    bool primary() const { return value("primary").toBool(); }
    QVariantMap reserved() const { return value("reserved").toMap(); }
    QString power() const { return value("power").toString(); }
    bool pointer() const { return value("pointer").toBool(); }
    bool active() const { return value("active").toBool(); }
    void announce() override { emit changed(); }
signals:
    void changed();
};

/* `Solium.surface.reserve`: what this instance takes out of its monitor's
 * work area, per edge, in logical pixels; a negative edge is unset, and
 * leaves the edge to the `sol.surface` declaration. Ruling 10.
 * `qml::hosted::tests::a_scene_reserve_is_reported_once_per_change`. */
class SoliumReserve : public QObject
{
    Q_OBJECT
    Q_PROPERTY(int top READ top WRITE setTop NOTIFY changed)
    Q_PROPERTY(int right READ right WRITE setRight NOTIFY changed)
    Q_PROPERTY(int bottom READ bottom WRITE setBottom NOTIFY changed)
    Q_PROPERTY(int left READ left WRITE setLeft NOTIFY changed)
public:
    using QObject::QObject;
    int top() const { return m_edges[0]; }
    int right() const { return m_edges[1]; }
    int bottom() const { return m_edges[2]; }
    int left() const { return m_edges[3]; }
    void setTop(int value) { set(0, value); }
    void setRight(int value) { set(1, value); }
    void setBottom(int value) { set(2, value); }
    void setLeft(int value) { set(3, value); }
    const int *edges() const { return m_edges; }
    /* Whether an edge changed since the last take: true from the start, so
     * a scene that never sets one still says so once.
     * `qml::hosted::tests::a_scene_reserve_is_reported_once_per_change`. */
    bool dirty = true;
signals:
    void changed();

private:
    void set(int edge, int value)
    {
        if (m_edges[edge] != value) {
            m_edges[edge] = value;
            dirty = true;
            emit changed();
        }
    }
    int m_edges[4] = {-1, -1, -1, -1};
};

/* `Solium.surface`: this instance of its `sol.surface`, as a whole.
 * `qml::hosted::tests::a_scene_reserve_is_reported_once_per_change`. */
class SoliumSurfaceInfo : public QObject
{
    Q_OBJECT
    Q_PROPERTY(SoliumReserve *reserve READ reserve CONSTANT)
public:
    using QObject::QObject;
    SoliumReserve *reserve() { return &m_reserve; }

private:
    SoliumReserve m_reserve;
};

struct SoliumHosting;

/* `Grab { name; target; active; onDismissed }`: while active, its scene
 * holds the pointer; a press outside every active target of the scene
 * dismisses them all, newest first. Ruling 12.
 * `qml::hosted::tests::a_grab_is_held_while_active_and_dismissed_on_request`,
 * `qml::hosted::tests::a_scenes_newest_grab_is_reported_and_every_active_one_counts`. */
class SoliumGrab : public QObject, public QQmlParserStatus
{
    Q_OBJECT
    Q_INTERFACES(QQmlParserStatus)
    Q_PROPERTY(QString name READ name WRITE setName NOTIFY nameChanged)
    Q_PROPERTY(QObject *target READ target WRITE setTarget NOTIFY targetChanged)
    Q_PROPERTY(bool active READ active WRITE setActive NOTIFY activeChanged)
public:
    explicit SoliumGrab(QObject *parent = nullptr) : QObject(parent) {}
    ~SoliumGrab() override;
    void classBegin() override {}
    void componentComplete() override;
    QString name() const { return m_name; }
    void setName(const QString &name);
    QObject *target() const { return m_target; }
    void setTarget(QObject *target);
    /* The item a point is asked of: the target itself, or, for a Qt Quick
     * Controls `Popup`, which is no item, the item Qt draws it as, as
     * `Solium.input` and `Solium.keyboard` find it.
     * `qml::hosted::tests::a_controls_popup_is_a_grabs_target`. */
    QQuickItem *target_item() const;
    bool active() const { return m_active; }
    void setActive(bool active);
    /* When it last became active, by a counter that only goes up.
     * `qml::hosted::tests::a_scenes_newest_grab_is_reported_and_every_active_one_counts`. */
    quint64 activated() const { return m_activated; }
    /* Its scene's hosting record is going, before the grab is. */
    void detach() { m_hosting = nullptr; }
signals:
    void nameChanged();
    void targetChanged();
    void activeChanged();
    void dismissed();

private:
    void mark();
    QString m_name;
    QPointer<QObject> m_target;
    bool m_target_warned = false;
    bool m_active = false;
    quint64 m_activated = 0;
    SoliumHosting *m_hosting = nullptr;
};

/* `Solium.keyboard`, on one item, or a Qt Quick Controls `Popup` as its
 * item: whether it wants the keyboard, and the keys it claims while it holds
 * it, as `sol.bind` spells them. The scene holds the keyboard while any
 * visible item wants it. Ruling 14.
 * `qml::hosted::tests::a_field_that_wants_the_keyboard_reports_its_claims`,
 * `qml::hosted::tests::an_invisible_field_does_not_hold_the_keyboard`,
 * `qml::hosted::tests::a_field_in_a_popup_that_wants_the_keyboard_takes_the_keys`. */
class SoliumKeyboard : public QObject
{
    Q_OBJECT
    Q_PROPERTY(bool wants READ wants WRITE setWants NOTIFY wantsChanged)
    Q_PROPERTY(QStringList claims READ claims WRITE setClaims NOTIFY claimsChanged)
public:
    SoliumKeyboard(QQuickItem *item, SoliumHosting *hosting);
    ~SoliumKeyboard() override;
    bool wants() const { return m_wants; }
    void setWants(bool wants);
    QStringList claims() const { return m_claims; }
    void setClaims(const QStringList &claims);
    QQuickItem *item() const { return m_item; }
    /* When it last came to want the keyboard, by a counter that only goes up.
     * `qml::hosted::tests::the_holder_is_the_focused_wanting_item_else_the_one_that_wanted_last`. */
    quint64 wantedAt() const { return m_wanted_at; }
    /* The compositor took the keyboard back while it wanted it: it holds
     * none until it asks anew, by coming to want it, being shown again or
     * taking active focus again, whatever `wants` is bound to.
     * `qml::hosted::tests::a_scene_let_go_of_takes_the_keyboard_again_only_when_asked_anew`. */
    void letGo();
    bool isLetGo() const { return m_let_go; }
    /* Its window's active focus moved to its item or into it: asking anew
     * after a let-go, as its item taking active focus itself is.
     * `qml::hosted::tests::a_let_go_takes_the_focus_from_a_field_inside_the_container_that_wants_the_keyboard`. */
    void focusEntered();
    /* Its scene's hosting record is going, before it is. */
    void detach() { m_hosting = nullptr; }
signals:
    void wantsChanged();
    void claimsChanged();

private:
    void mark();
    QPointer<QQuickItem> m_item;
    SoliumHosting *m_hosting;
    bool m_wants = false;
    QStringList m_claims;
    quint64 m_wanted_at = 0;
    bool m_let_go = false;
};

class SoliumAttached;

/* What one hosted scene carries beside its object tree.
 * `qml::hosted::tests::the_attached_type_shares_the_solium_uri_with_the_shipped_module`,
 * `qml::hosted::tests::a_scene_reserve_is_reported_once_per_change`. */
struct SoliumHosting
{
    SoliumHosting(QString monitor_name, bool for_lock)
        : monitor(std::move(monitor_name)), lock(for_lock)
    {
    }
    ~SoliumHosting();
    SoliumHosting(const SoliumHosting &) = delete;
    SoliumHosting &operator=(const SoliumHosting &) = delete;
    QString monitor;
    /* Whether it is one of Solium's own lock's scenes (#281). Only these read
     * `Lock`, `SecretField` and `SecretKeypad`, and they read the session's
     * models empty at all times: what a lock may show, whatever a lock scene
     * is told while it waits, quiet, for the next lock.
     * `lock_auth::tests::a_session_scene_reads_nothing_of_the_lock_and_cannot_submit`,
     * `lock_auth::tests::a_lock_scene_reads_only_what_a_lock_may_show`. */
    bool lock = false;
    SoliumSurfaceInfo surface_info;
    /* Every Grab of the scene, active or not.
     * `qml::hosted::tests::a_grab_is_held_while_active_and_dismissed_on_request`. */
    QList<QPointer<SoliumGrab>> grabs;
    /* Whether its grabs changed since the last take: true from the start, so
     * a scene with none active says so once, and a scene rebuilt for an edit
     * lets go of the grab the one before it held.
     * `qml::hosted::tests::a_scene_with_no_active_grab_says_so_once`. */
    bool grab_dirty = true;
    /* Every item of the scene that has a `Solium.keyboard`.
     * `qml::hosted::tests::a_field_that_wants_the_keyboard_reports_its_claims`. */
    QList<QPointer<SoliumKeyboard>> keyboards;
    /* Whether who wants the keyboard changed since the last take: true from
     * the start, so a scene says what it has at its first take.
     * `qml::hosted::tests::a_field_that_wants_the_keyboard_reports_its_claims`. */
    bool keyboard_dirty = true;
    /* The actions the scene sent and the compositor has not taken yet, in
     * order, each with its data as `{"data": ...}` JSON. Ruling 15.
     * `qml::hosted::tests::solium_send_queues_every_action_with_its_data_in_order`. */
    QList<QPair<QString, QByteArray>> actions;
    /* Every item of the scene the compositor draws something for: one named
     * by `Solium.region` or given a `Solium.material` (region.cpp). In the
     * order each first was.
     * `qml::region::tests::a_region_is_where_its_item_is_drawn`. */
    QList<SoliumAttached *> regions;
    /* Whether the regions must be read though Qt has not marked the scene
     * dirty: a name, a material or a radius changed, which changes no pixel
     * of the scene's own.
     * `qml::region::tests::a_still_scene_is_not_asked_for_its_regions`. */
    bool regions_dirty = false;
    /* How high the scene is drawn over the others of its monitor, and where
     * it begins there: what a thing going from one scene to another goes by
     * (morph.h). */
    int height = 0;
    QPointF origin;
    /* Whether the scene is a window (`sol.window`), how much of the window is
     * out of the item it comes from, 0 to 1, and whether it is on its way:
     * what every `Solium.morph` of it says. */
    bool windowed = false;
    double way = 1.0;
    bool on_its_way = false;
    /* What is drawn under the scene for the flight it is an end of
     * (flight.cpp). */
    QHash<QString, QPointer<QQuickItem>> lifted;
    /* Its Popouts, open or not (popout.h). */
    QList<SoliumPopout *> popouts;
    /* What the scene is in, when it is a popout's. */
    QPointer<SoliumPopout> inside;
};

/* What `sol.status` last set, for `Solium.status`: one per process, made on
 * first use.
 * `qml::hosted::tests::the_workspaces_model_its_list_and_its_facades`. */
class SoliumStatus : public QObject
{
    Q_OBJECT
public:
    static SoliumStatus &instance();
    QString text;
signals:
    void changed();
};

/* What `Solium.groups` reads: every group's own pose this pass, by name,
 * as the compositor publishes it (`models::groups`). One per process, made on
 * first use, the same shape as `SoliumStatus`.
 * `qml::hosted::tests::a_published_group_reaches_solium_groups`. */
class SoliumGroups : public QObject
{
    Q_OBJECT
public:
    static SoliumGroups &instance();
    QVariantMap poses;
signals:
    void changed();
};

/* `Solium.dirs`: `crate::folder::desktop_dir`, for `Solium.dirs.desktop`.
 * One per process, made on first use, the same shape as `SoliumStatus`. */
class SoliumDirs : public QObject
{
    Q_OBJECT
    Q_PROPERTY(QString desktop READ desktop NOTIFY desktopChanged)
public:
    static SoliumDirs &instance();
    QString desktop() const { return m_desktop; }
    void setDesktop(const QString &desktop);
signals:
    void desktopChanged();

private:
    QString m_desktop;
};

/* What every item reads as `Solium.<name>`.
 * `qml::hosted::tests::the_attached_type_shares_the_solium_uri_with_the_shipped_module`. */
class SoliumAttached : public QObject
{
    Q_OBJECT
    Q_PROPERTY(SoliumMonitor *monitor READ monitor CONSTANT)
    /* `Solium.input`: true takes presses, "hover" only hover, false opts the
     * item out. Unset, the item's own handlers decide. Ruling 6.
     * `qml::hosted::tests::the_item_tree_decides_what_a_point_claims`. */
    Q_PROPERTY(QVariant input READ input WRITE setInput NOTIFY inputChanged)
    /* `Solium.surface`: the instance this scene is, its reserve above all.
     * `qml::hosted::tests::a_scene_reserve_is_reported_once_per_change`. */
    Q_PROPERTY(SoliumSurfaceInfo *surface READ surface CONSTANT)
    /* `Solium.keyboard`: whether this item wants the keyboard, and the keys
     * it claims. `qml::hosted::tests::a_field_that_wants_the_keyboard_reports_its_claims`. */
    Q_PROPERTY(SoliumKeyboard *keyboard READ keyboard CONSTANT)
    /* `Solium.status`: the text `sol.status` set.
     * `qml::hosted::tests::the_workspaces_model_its_list_and_its_facades`. */
    Q_PROPERTY(QString status READ status NOTIFY statusChanged)
    /* `Solium.groups`: each group's own pose this pass, by its name: `x`,
     * `y`, `z`, `rotateX`, `rotateY`, `rotateZ`, `scale`, `originX`,
     * `originY`, `originZ`, `perspective`, `dx`, `dy` and `opacity`. What a
     * scene drawing a world in three dimensions puts its camera by, in step
     * with the windows those groups carry.
     * `qml::hosted::tests::a_published_group_reaches_solium_groups`. */
    Q_PROPERTY(QVariantMap groups READ groups NOTIFY groupsChanged)
    /* `Solium.dirs.desktop`: `crate::folder::desktop_dir` (04-ui.md §4.9). */
    Q_PROPERTY(SoliumDirs *dirs READ dirs CONSTANT)
    /* `Solium.cursor`: the pointer as the compositor publishes it, and the
     * hotspot the pointer's scene sets on its root.
     * `qml::pointer::tests::a_published_pointer_reaches_solium_cursor`,
     * `qml::pointer::tests::the_hotspot_the_root_sets_is_the_scenes`. */
    Q_PROPERTY(SoliumCursor *cursor READ cursor CONSTANT)
    /* `Solium.drag`: what an application drags, as the compositor publishes
     * it. `qml::drag::tests::a_published_drag_reaches_solium_drag`. */
    Q_PROPERTY(SoliumDrag *drag READ drag CONSTANT)
    /* `Solium.data`: what `sol.publish` set, one property a name, undefined
     * for a name nothing has published (#474).
     * `qml::data::tests::only_what_reads_a_name_hears_it_change`. */
    Q_PROPERTY(QObject *data READ data CONSTANT)
    /* `Solium.region`: a name for this item, which a rule of the user's
     * names as `region:<name>`. `Solium.material`: an effect the compositor
     * draws behind the item, inside its rounded shape, wherever it is this
     * frame; an effect's name, a link or a chain, as a rule's `effect` is.
     * `Solium.radius`: its corners, a number or four of them (top-left,
     * top-right, bottom-right, bottom-left); the item's own `radius` when it
     * is not given. `Solium.materialState`: "full" while something is drawn
     * behind the item and "off" while nothing is, when a scene shows its
     * plain drawing (#199).
     * `qml::region::tests::a_region_is_where_its_item_is_drawn`,
     * `qml::region::tests::an_items_radius_is_its_regions`. */
    Q_PROPERTY(QString region READ region WRITE setRegion NOTIFY regionChanged)
    Q_PROPERTY(QVariant material READ material WRITE setMaterial NOTIFY materialChanged)
    Q_PROPERTY(QVariant radius READ radius WRITE setRadius NOTIFY radiusChanged)
    /* `Solium.smoothing`: how far the corners the compositor cuts to that
     * radius ease into the sides, 0 to 1; 0, arcs, when it is not given.
     * `qml::region::tests::an_items_smoothing_is_its_regions`. */
    Q_PROPERTY(qreal smoothing READ smoothing WRITE setSmoothing NOTIFY smoothingChanged)
    /* `Solium.morph`: this item is where a thing is that is an item in
     * another scene too, and goes from the one to the other (morph.h).
     * `qml::morph::tests::a_thing_goes_from_one_scene_to_the_other`. */
    Q_PROPERTY(SoliumMorph *morph READ morph CONSTANT)
    Q_PROPERTY(QString materialState READ materialState NOTIFY materialStateChanged)
public:
    explicit SoliumAttached(QObject *item);
    ~SoliumAttached() override;
    SoliumMonitor *monitor() const;
    SoliumSurfaceInfo *surface() const;
    QVariant input() const;
    void setInput(const QVariant &value);
    /* -1 unset, 0 opted out, 1 hover, 2 press, as solium_claim_at reads it.
     * `qml::hosted::tests::the_item_tree_decides_what_a_point_claims`. */
    int inputClaim() const { return m_input; }
    SoliumKeyboard *keyboard();
    SoliumMorph *morph();
    QString status() const;
    QVariantMap groups() const;
    SoliumDirs *dirs() const;
    QObject *data() const;
    SoliumCursor *cursor();
    SoliumDrag *drag() const { return solium_drag(); }
    /* The object's `Solium.cursor` if anything has made it, else null.
     * `qml::pointer::tests::the_hotspot_the_root_sets_is_the_scenes`. */
    SoliumCursor *cursorIfMade() const { return m_cursor; }
    QString region() const { return m_region; }
    void setRegion(const QString &region);
    QVariant material() const { return m_material; }
    void setMaterial(const QVariant &material);
    QVariant radius() const { return m_radius; }
    void setRadius(const QVariant &radius);
    qreal smoothing() const { return m_smoothing; }
    void setSmoothing(qreal smoothing);
    QString materialState() const
    {
        return m_drawn ? QStringLiteral("full") : QStringLiteral("off");
    }
    /* What region.cpp reads of it: its item, its number, which no other
     * item of the process has, its material as JSON and how many times that
     * changed. */
    QQuickItem *regionItem() const;
    unsigned int regionId() const { return m_region_id; }
    const QByteArray &materialJson() const { return m_material_json; }
    unsigned long long materialRevision() const { return m_material_revision; }
    /* What its item, a `Thumbnail`, is a picture of (thumbnail.h). */
    const QByteArray &picture() const { return m_picture; }
    void setPicture(const QByteArray &picture);
    /* What the region's item is changed in a way that draws nothing. */
    void readAgain() { registerRegion(); }
    /* Whether something is drawn behind it, as the compositor found. */
    void setDrawn(bool drawn);
    /* Its scene's hosting record is going, before it is. */
    void detachRegion() { m_hosting = nullptr; }
    /* `Solium.send(action, data)`: a named action with data, an object, a
     * value or nothing, queued for the compositor, which hands it to Lua at
     * its next settle, after every one sent before it. Ruling 15.
     * `qml::hosted::tests::solium_send_queues_every_action_with_its_data_in_order`. */
    Q_INVOKABLE void send(const QString &action, const QJSValue &data = QJSValue());
    /* `Solium.request(action, data, callback)`: as `send`, and `callback` is
     * called with what the configuration answers, `callback(value, error)`
     * (#474).
     * `qml::data::tests::a_request_is_queued_and_its_callback_hears_the_answer`. */
    Q_INVOKABLE void request(const QString &action, const QJSValue &data = QJSValue(),
                             const QJSValue &callback = QJSValue());
    /* `Solium.startDrag({ text, uris }, callback)`, while the item is pressed:
     * what is in it goes with the pointer, or the finger, to whatever
     * application or scene takes it, and `callback` is called with "copy",
     * "move", or "" when nothing took it (#369).
     * `state::tests::real_client::exchange::a_file_dragged_out_of_a_scene_is_dropped_on_an_application`. */
    Q_INVOKABLE void startDrag(const QJSValue &data, const QJSValue &callback = QJSValue());

signals:
    void inputChanged();
    void statusChanged();
    void groupsChanged();
    void regionChanged();
    void materialChanged();
    void radiusChanged();
    void smoothingChanged();
    void materialStateChanged();

private:
    void registerRegion();
    QObject *m_item;
    int m_input = -1;
    SoliumKeyboard *m_keyboard = nullptr;
    SoliumCursor *m_cursor = nullptr;
    SoliumMorph *m_morph = nullptr;
    QString m_region;
    QVariant m_material;
    QByteArray m_material_json;
    unsigned long long m_material_revision = 0;
    QByteArray m_picture;
    QVariant m_radius;
    qreal m_smoothing = 0.0;
    bool m_said_smoothing = false;
    bool m_drawn = false;
    unsigned int m_region_id = 0;
    SoliumHosting *m_hosting = nullptr;
};

/* The name `Solium` in QML. It exists only to carry the attached object.
 * `qml::hosted::tests::the_attached_type_shares_the_solium_uri_with_the_shipped_module`. */
class SoliumAttachedType : public QObject
{
    Q_OBJECT
    QML_ATTACHED(SoliumAttached)
public:
    static SoliumAttached *qmlAttachedProperties(QObject *object);
};

/* The hosting of the scene `object` belongs to, or null for a scene that is
 * not hosted on a monitor.
 * `qml::hosted::tests::a_scene_hosted_on_no_monitor_reads_an_absent_monitor`. */
SoliumHosting *solium_hosting_of(QObject *object);
/* Whether `object` belongs to one of Solium's own lock's scenes. */
bool solium_lock_hosted(QObject *object);
/* Whether `object` belongs to a scene that reads only what a lock may show:
 * one of Solium's own lock's scenes, or the pointer's, which is drawn over
 * the lock. Its `Windows`, `Workspaces`, `Apps`, `Folder`, `WindowList`,
 * `WorkspaceList`, `Solium.status` and `Solium.dirs` read empty at all
 * times; its monitors and its keyboard read as anywhere.
 * `lock_auth::tests::a_lock_scene_reads_only_what_a_lock_may_show`,
 * `lock_auth::tests::the_pointer_scene_reads_only_what_a_lock_may_show`. */
bool solium_redacted(QObject *object);
/* Mark `context` as a scene's that reads only what a lock may show, though
 * it is no lock scene (solium_redacted). */
void solium_redacted_mark(QQmlContext *context);
/* Mark `context` as `hosting`'s, so solium_hosting_of finds it from every
 * object created in it or in a context below it.
 * `qml::hosted::tests::every_object_of_a_hosted_scene_finds_its_monitor_after_the_build`. */
void solium_hosting_mark(QQmlContext *context, SoliumHosting *hosting);
/* What the items under `scene_point` claim: 0 nothing, 1 hover, 2 a press.
 * The strongest claim of every visible, enabled, non-transparent item there,
 * inside its ancestors' clips and its own contains(), as Qt's own delivery
 * lets an item that takes no press leave it to one below. Ruling 6.
 * `qml::hosted::tests::the_item_tree_decides_what_a_point_claims`. */
int solium_claim_at(QQuickItem *item, const QPointF &scene_point);
/* The item of a hosted scene holding the keyboard: of the visible items
 * that want it and have not been let go of since, the one with active
 * focus, else the one that came to want it last; null when none does.
 * Ruling 14.
 * `qml::hosted::tests::the_holder_is_the_focused_wanting_item_else_the_one_that_wanted_last`,
 * `qml::hosted::tests::an_invisible_field_does_not_hold_the_keyboard`,
 * `qml::hosted::tests::a_scene_let_go_of_takes_the_keyboard_again_only_when_asked_anew`. */
SoliumKeyboard *solium_keyboard_holder(SoliumHosting *hosting);
/* The row for a connector name: until the compositor publishes one, an
 * absent row carrying the name. Created on first ask and never freed, so a
 * monitor that goes and comes back is the same row.
 * `qml::hosted::tests::the_attached_type_shares_the_solium_uri_with_the_shipped_module`,
 * `qml::hosted::tests::a_published_monitor_reaches_solium_monitor_in_its_scene`. */
SoliumMonitor *solium_monitor_row(const QString &name);
/* Register every native type, once, before the engine exists.
 * `qml::hosted::tests::the_attached_type_shares_the_solium_uri_with_the_shipped_module`. */
void solium_qml_register_types();
/* Give `context` the models that differ between a scene that reads only
 * what a lock may show (solium_redacted) and every other: `Windows`,
 * `Workspaces`, `Apps` and `Folder`. The engine's root context gets the
 * session's (`redacted` false); a lock scene's own context, and the
 * pointer's, get models that are always empty. They are context properties
 * and not singletons because a singleton is the same object in every scene
 * of the one engine. (`Lock` differs between a lock scene and the rest too,
 * and is an attached object for it: lock.h.)
 * `lock_auth::tests::a_session_scene_reads_nothing_of_the_lock_and_cannot_submit`,
 * `lock_auth::tests::a_lock_scene_reads_only_what_a_lock_may_show`,
 * `lock_auth::tests::the_pointer_scene_reads_only_what_a_lock_may_show`. */
void solium_qml_name_scope(QQmlContext *context, bool redacted);

#endif /* SOLIUM_QML_ATTACHED_H */
