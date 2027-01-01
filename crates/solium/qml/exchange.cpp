#include "exchange.h"

/* First: after QByteArray, gcc 16 warns of an incomplete QChar. */
#include <QtCore/QString>

#include <QtCore/QByteArray>
#include <QtCore/QCoreApplication>
#include <QtCore/QMimeData>
#include <QtCore/QPointer>
#include <QtCore/QUrl>
#include <QtGui/QClipboard>
#include <QtGui/QDropEvent>
#include <QtGui/QGuiApplication>
#include <QtGui/QNativeGestureEvent>
#include <QtGui/QPointingDevice>
#include <QtQuick/QQuickItem>
#include <QtQuick/QQuickWindow>

/* Whether the compositor is what changes Qt's clipboard now, and whether a
 * scene did since it was last asked. */
static bool setting = false;
static bool copied = false;

void solium_exchange_start()
{
    QClipboard *clipboard = QGuiApplication::clipboard();
    if (clipboard == nullptr) {
        return;
    }
    QObject::connect(clipboard, &QClipboard::dataChanged, clipboard, [] {
        if (!setting) {
            copied = true;
        }
    });
}

extern "C" void solium_qml_clipboard_set(const char *text, size_t len)
{
    if (QGuiApplication::instance() == nullptr) {
        return;
    }
    setting = true;
    if (text == nullptr) {
        QGuiApplication::clipboard()->clear();
    } else {
        QGuiApplication::clipboard()->setText(
            QString::fromUtf8(text, static_cast<qsizetype>(len)));
    }
    setting = false;
    copied = false;
}

extern "C" int solium_qml_clipboard_take(const char **text, size_t *len)
{
    if (!copied) {
        return 0;
    }
    copied = false;
    static QByteArray taken;
    taken = QGuiApplication::clipboard()->text().toUtf8();
    *text = taken.constData();
    *len = static_cast<size_t>(taken.size());
    return 1;
}

static bool drop_at(QQuickItem *item, const QPointF &at)
{
    if (!item->isVisible() || !item->isEnabled()) {
        return false;
    }
    const bool inside = item->contains(item->mapFromScene(at));
    if (item->clip() && !inside) {
        return false;
    }
    if (inside && item->flags().testFlag(QQuickItem::ItemAcceptsDrops)) {
        return true;
    }
    const auto children = item->childItems();
    for (QQuickItem *child : children) {
        if (drop_at(child, at)) {
            return true;
        }
    }
    return false;
}

extern "C" int solium_qml_scene_takes_drop(const SoliumQmlScene *scene, double x, double y)
{
    const QQuickWindow *window = solium_scene_window(scene);
    return window != nullptr && drop_at(window->contentItem(), QPointF(x, y)) ? 1 : 0;
}

/* What is dragged, by one drag at a time, with the scene it is over. */
static QMimeData *dragged = nullptr;
static QPointer<QQuickWindow> drag_over;

static void leave()
{
    if (drag_over) {
        QDragLeaveEvent event;
        QCoreApplication::sendEvent(drag_over, &event);
    }
    drag_over = nullptr;
}

extern "C" int solium_qml_scene_drag(SoliumQmlScene *scene, int kind, double x, double y,
                                     const char *mimes, const char *text, size_t text_len,
                                     const char *uris, size_t uris_len, unsigned buttons,
                                     unsigned modifiers)
{
    QQuickWindow *window = solium_scene_window(scene);
    if (kind == 2 || window == nullptr) {
        leave();
        return 0;
    }
    if (drag_over != window) {
        leave();
    }
    if (dragged == nullptr) {
        dragged = new QMimeData;
    }
    dragged->clear();
    /* Every format by name, so a DropArea's `keys` and its `onEntered` can
     * tell by them, with what is in those that were read. */
    const auto names = QByteArray(mimes != nullptr ? mimes : "").split('\n');
    for (const QByteArray &name : names) {
        if (!name.isEmpty()) {
            const bool plain = name.startsWith("text/plain");
            dragged->setData(QString::fromUtf8(name),
                             plain && text != nullptr
                                 ? QByteArray(text, static_cast<qsizetype>(text_len))
                                 : QByteArray());
        }
    }
    if (text != nullptr) {
        dragged->setText(QString::fromUtf8(text, static_cast<qsizetype>(text_len)));
    }
    if (uris != nullptr) {
        QList<QUrl> urls;
        const auto lines = QByteArray(uris, static_cast<qsizetype>(uris_len)).split('\n');
        for (const QByteArray &line : lines) {
            const QByteArray uri = line.trimmed();
            if (!uri.isEmpty() && !uri.startsWith('#')) {
                urls.append(QUrl::fromEncoded(uri));
            }
        }
        dragged->setUrls(urls);
    }
    const QPointF at(x, y);
    const auto held = Qt::MouseButtons::fromInt(static_cast<int>(buttons));
    const auto mods = Qt::KeyboardModifiers::fromInt(static_cast<int>(modifiers));
    const Qt::DropActions actions = Qt::CopyAction;
    if (drag_over != window) {
        drag_over = window;
        QDragEnterEvent enter(at.toPoint(), actions, dragged, held, mods);
        enter.setDropAction(Qt::CopyAction);
        QCoreApplication::sendEvent(window, &enter);
    }
    QDragMoveEvent move(at.toPoint(), actions, dragged, held, mods);
    move.setDropAction(Qt::CopyAction);
    QCoreApplication::sendEvent(window, &move);
    const bool takes = move.isAccepted();
    if (kind == 0) {
        return takes ? 1 : 0;
    }
    if (!takes) {
        leave();
        return 0;
    }
    QDropEvent drop(at, actions, dragged, held, mods);
    drop.setDropAction(Qt::CopyAction);
    QCoreApplication::sendEvent(window, &drop);
    drag_over = nullptr;
    return drop.isAccepted() ? 1 : 0;
}

extern "C" void solium_qml_scene_pinch(SoliumQmlScene *scene, int kind, double x, double y,
                                       int fingers, double scale, double degrees,
                                       unsigned long long time)
{
    QQuickWindow *window = solium_scene_window(scene);
    if (window == nullptr) {
        return;
    }
    static const QPointingDevice *touchpad = new QPointingDevice(
        QStringLiteral("solium-touchpad"), 1, QInputDevice::DeviceType::TouchPad,
        QPointingDevice::PointerType::Finger,
        QInputDevice::Capability::Position | QInputDevice::Capability::PixelScroll, 5, 0,
        QString(), QPointingDeviceUniqueId(), QCoreApplication::instance());
    const QPointF at(x, y);
    const auto send = [&](Qt::NativeGestureType type, double value) {
        QNativeGestureEvent event(type, touchpad, fingers, at, at, at, value, QPointF());
        event.setTimestamp(time);
        QCoreApplication::sendEvent(window, &event);
    };
    if (kind == 0) {
        send(Qt::BeginNativeGesture, 0.0);
    } else if (kind == 2) {
        send(Qt::EndNativeGesture, 0.0);
    } else {
        /* Qt's value of a zoom is what it adds to a scale of one. */
        send(Qt::ZoomNativeGesture, scale - 1.0);
        send(Qt::RotateNativeGesture, degrees);
    }
}
