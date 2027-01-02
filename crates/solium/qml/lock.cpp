#include "lock.h"

#include "attached.h"

#include <QtCore/QByteArray>
#include <QtCore/QCoreApplication>
#include <QtCore/QJsonArray>
#include <QtCore/QJsonDocument>
#include <QtCore/QJsonObject>
#include <QtCore/QJsonParseError>
#include <QtCore/QMetaMethod>
#include <QtCore/QMetaProperty>
#include <QtQml/QQmlContext>
#include <QtQml/QQmlEngine>
#include <QtQml/QQmlProperty>

#include <algorithm>
#include <cmath>

void SoliumLock::submit()
{
    if (!m_blank) {
        m_requests |= 1;
    }
}

void SoliumLock::clear()
{
    if (!m_blank) {
        m_requests |= 2;
    }
}

SoliumLockAttached::SoliumLockAttached(QObject *object)
    : QObject(object), m_lock(solium_lock_hosted(object) ? solium_lock() : solium_lock_blank())
{
    connect(m_lock, &SoliumLock::stateChanged, this, &SoliumLockAttached::stateChanged);
    connect(m_lock, &SoliumLock::modeChanged, this, &SoliumLockAttached::modeChanged);
    connect(m_lock, &SoliumLock::attemptsChanged, this, &SoliumLockAttached::attemptsChanged);
    connect(m_lock, &SoliumLock::retryAfterChanged, this, &SoliumLockAttached::retryAfterChanged);
    connect(m_lock, &SoliumLock::messageChanged, this, &SoliumLockAttached::messageChanged);
    connect(m_lock, &SoliumLock::userChanged, this, &SoliumLockAttached::userChanged);
    connect(m_lock, &SoliumLock::promptOnChanged, this, &SoliumLockAttached::promptOnChanged);
    connect(m_lock, &SoliumLock::lockedChanged, this, &SoliumLockAttached::lockedChanged);
    connect(m_lock, &SoliumLock::progressChanged, this, &SoliumLockAttached::progressChanged);
    connect(m_lock, &SoliumLock::enterMsChanged, this, &SoliumLockAttached::enterMsChanged);
    connect(m_lock, &SoliumLock::exitMsChanged, this, &SoliumLockAttached::exitMsChanged);
}

SoliumLockAttached *SoliumLockType::qmlAttachedProperties(QObject *object)
{
    return new SoliumLockAttached(object);
}

int SoliumLock::takeRequests()
{
    const int taken = m_requests;
    m_requests = 0;
    return taken;
}

void SoliumLock::publish(const QJsonObject &next)
{
    const QString state = next.value(QStringLiteral("state")).toString(m_state);
    const QString mode = next.value(QStringLiteral("mode")).toString(m_mode);
    const int attempts = next.value(QStringLiteral("attempts")).toInt(m_attempts);
    const int retry_after = next.value(QStringLiteral("retryAfter")).toInt(m_retry_after);
    const QString message = next.value(QStringLiteral("message")).toString(m_message);
    const QVariantMap user = next.value(QStringLiteral("user")).toObject().toVariantMap();
    const QString prompt_on = next.value(QStringLiteral("promptOn")).toString(m_prompt_on);
    const bool locked = next.value(QStringLiteral("locked")).toBool(m_locked);
    const double progress =
        std::clamp(next.value(QStringLiteral("progress")).toDouble(m_progress), 0.0, 1.0);
    const int enter_ms = next.value(QStringLiteral("enterMs")).toInt(m_enter_ms);
    const int exit_ms = next.value(QStringLiteral("exitMs")).toInt(m_exit_ms);

    const bool state_moved = state != m_state;
    const bool mode_moved = mode != m_mode;
    const bool attempts_moved = attempts != m_attempts;
    const bool retry_moved = retry_after != m_retry_after;
    const bool message_moved = message != m_message;
    const bool user_moved = user != m_user;
    const bool prompt_moved = prompt_on != m_prompt_on;
    const bool locked_moved = locked != m_locked;
    const bool progress_moved = progress != m_progress;
    const bool enter_moved = enter_ms != m_enter_ms;
    const bool exit_moved = exit_ms != m_exit_ms;
    m_state = state;
    m_mode = mode;
    m_attempts = attempts;
    m_retry_after = retry_after;
    m_message = message;
    m_user = user;
    m_prompt_on = prompt_on;
    m_locked = locked;
    m_progress = progress;
    m_enter_ms = enter_ms;
    m_exit_ms = exit_ms;

    if (mode_moved) {
        emit modeChanged();
    }
    if (attempts_moved) {
        emit attemptsChanged();
    }
    if (retry_moved) {
        emit retryAfterChanged();
    }
    if (message_moved) {
        emit messageChanged();
    }
    if (user_moved) {
        emit userChanged();
    }
    if (prompt_moved) {
        emit promptOnChanged();
    }
    if (enter_moved) {
        emit enterMsChanged();
    }
    if (exit_moved) {
        emit exitMsChanged();
    }
    if (locked_moved) {
        emit lockedChanged();
    }
    if (progress_moved) {
        emit progressChanged();
    }
    // Last, so a handler of the state reads the counts and the line that go
    // with it.
    if (state_moved) {
        emit stateChanged();
    }
}

void SoliumSecretState::publish(const QJsonObject &field, const QJsonObject &keypad)
{
    const int next_length = field.value(QStringLiteral("length")).toInt(length);
    const bool next_selected = field.value(QStringLiteral("selected")).toBool(selected);
    const bool next_accepting = field.value(QStringLiteral("accepting")).toBool(accepting);
    const bool field_moved =
        next_length != length || next_selected != selected || next_accepting != accepting;
    length = next_length;
    selected = next_selected;
    accepting = next_accepting;

    const QString next_layout = keypad.value(QStringLiteral("layout")).toString(layout);
    QList<QList<SoliumPadKey>> next_rows;
    for (const QJsonValue &row : keypad.value(QStringLiteral("rows")).toArray()) {
        QList<SoliumPadKey> keys;
        for (const QJsonValue &key : row.toArray()) {
            const QJsonObject each = key.toObject();
            keys.append(SoliumPadKey{each.value(QStringLiteral("label")).toString(),
                                     each.value(QStringLiteral("letters")).toString(),
                                     each.value(QStringLiteral("kind")).toString()});
        }
        next_rows.append(keys);
    }
    const bool keypad_moved = next_layout != layout || next_rows != rows;
    layout = next_layout;
    rows = next_rows;

    const int next_held = keypad.value(QStringLiteral("held")).toInt(0);
    const bool held_moved = next_held != held;
    held = next_held;

    const bool next_pressed = keypad.value(QStringLiteral("pressed")).toBool(pressed);
    const bool pressed_moved = next_pressed != pressed;
    pressed = next_pressed;
    // A count, not a list of keys: how many were pressed is all a scene is
    // told, so its dots can bounce. Sent as a double by JSON, exact well past
    // any number of presses a session makes.
    const auto next_presses = static_cast<unsigned long long>(
        std::max(0.0, keypad.value(QStringLiteral("presses")).toDouble(0.0)));
    const unsigned long long fresh = next_presses > presses ? next_presses - presses : 0;
    presses = next_presses;

    if (keypad_moved) {
        emit keypadChanged();
    }
    if (field_moved) {
        emit fieldChanged();
    }
    if (pressed_moved) {
        emit pressedChanged();
    }
    if (held_moved) {
        emit heldChanged();
    }
    for (unsigned long long each = 0; each < fresh && each < 64; ++each) {
        emit keyPressed();
    }
}

SoliumLock *solium_lock()
{
    static SoliumLock *instance = nullptr;
    if (instance == nullptr) {
        instance = new SoliumLock();
        QQmlEngine::setObjectOwnership(instance, QQmlEngine::CppOwnership);
    }
    return instance;
}

SoliumLock *solium_lock_blank()
{
    static SoliumLock *instance = nullptr;
    if (instance == nullptr) {
        instance = new SoliumLock(true);
        QQmlEngine::setObjectOwnership(instance, QQmlEngine::CppOwnership);
    }
    return instance;
}

SoliumSecretState *solium_secret_state()
{
    static SoliumSecretState *instance = nullptr;
    if (instance == nullptr) {
        instance = new SoliumSecretState();
    }
    return instance;
}

SoliumSecretState *solium_typed_state()
{
    static SoliumSecretState *instance = nullptr;
    if (instance == nullptr) {
        instance = new SoliumSecretState();
    }
    return instance;
}

SoliumSecretField::SoliumSecretField(QQuickItem *parent)
    : QQuickItem(parent), m_state(solium_typed_state())
{
}

void SoliumSecretField::componentComplete()
{
    QQuickItem::componentComplete();
    // The lock's in a lock scene, and in any other scene what is typed for a
    // network: `lock_auth::tests::a_session_scene_reads_nothing_of_the_lock_and_cannot_submit`.
    if (solium_lock_hosted(this)) {
        m_state = solium_secret_state();
    }
    connect(m_state, &SoliumSecretState::fieldChanged, this, &SoliumSecretField::follow);
    follow();
}

int SoliumSecretField::length() const
{
    return m_length;
}

bool SoliumSecretField::selected() const
{
    return m_selected;
}

bool SoliumSecretField::accepting() const
{
    return m_accepting;
}

void SoliumSecretField::follow()
{
    const SoliumSecretState *state = m_state;
    const bool length_moved = state->length != m_length;
    const bool selected_moved = state->selected != m_selected;
    const bool accepting_moved = state->accepting != m_accepting;
    m_length = state->length;
    m_selected = state->selected;
    m_accepting = state->accepting;
    if (accepting_moved) {
        emit acceptingChanged();
    }
    if (selected_moved) {
        emit selectedChanged();
    }
    if (length_moved) {
        emit lengthChanged();
    }
}

SoliumSecretKeypad::SoliumSecretKeypad(QQuickItem *parent) : QQuickItem(parent) {}

SoliumSecretKeypad::~SoliumSecretKeypad()
{
    for (const QPointer<QQuickItem> &key : m_keys) {
        delete key.data();
    }
}

void SoliumSecretKeypad::setDelegate(QQmlComponent *delegate)
{
    if (delegate == m_delegate) {
        return;
    }
    m_delegate = delegate;
    emit delegateChanged();
    if (isComponentComplete()) {
        rebuild();
    }
}

QString SoliumSecretKeypad::layout() const
{
    return m_lock ? solium_secret_state()->layout : QString();
}

bool SoliumSecretKeypad::pressed() const
{
    return m_lock && solium_secret_state()->pressed;
}

void SoliumSecretKeypad::componentComplete()
{
    QQuickItem::componentComplete();
    m_lock = solium_lock_hosted(this);
    if (m_lock) {
        SoliumSecretState *state = solium_secret_state();
        connect(state, &SoliumSecretState::keypadChanged, this, [this] {
            emit layoutChanged();
            rebuild();
        });
        connect(state, &SoliumSecretState::pressedChanged, this,
                &SoliumSecretKeypad::pressedChanged);
        connect(state, &SoliumSecretState::keyPressed, this, &SoliumSecretKeypad::keyPressed);
        connect(state, &SoliumSecretState::heldChanged, this, &SoliumSecretKeypad::tellHeld);
        emit layoutChanged();
    }
    rebuild();
}

void SoliumSecretKeypad::geometryChange(const QRectF &next, const QRectF &old)
{
    QQuickItem::geometryChange(next, old);
    place();
}

QRectF SoliumSecretKeypad::cell(int row, int column) const
{
    // Every row as tall as the others, and every key in a row as wide as the
    // others in it: the one rule both the delegates and `keyAt` follow.
    const int rows = static_cast<int>(m_lengths.size());
    if (rows == 0 || row < 0 || row >= rows) {
        return {};
    }
    const int columns = m_lengths.at(row);
    if (columns <= 0) {
        return {};
    }
    const qreal height = this->height() / rows;
    const qreal width = this->width() / columns;
    return {column * width, row * height, width, height};
}

void SoliumSecretKeypad::rebuild()
{
    for (const QPointer<QQuickItem> &key : m_keys) {
        delete key.data();
    }
    m_keys.clear();
    m_lengths.clear();
    if (!m_lock) {
        return;
    }
    const SoliumSecretState *state = solium_secret_state();
    for (const QList<SoliumPadKey> &row : state->rows) {
        m_lengths.append(static_cast<int>(row.size()));
    }
    if (m_delegate == nullptr) {
        return;
    }
    QQmlContext *context = qmlContext(this);
    for (int row = 0; row < state->rows.size(); ++row) {
        const QList<SoliumPadKey> &keys = state->rows.at(row);
        for (int column = 0; column < keys.size(); ++column) {
            const SoliumPadKey &key = keys.at(column);
            QObject *made = m_delegate->beginCreate(context);
            if (made == nullptr) {
                continue;
            }
            m_delegate->setInitialProperties(made, QVariantMap{
                                                       {QStringLiteral("label"), key.label},
                                                       {QStringLiteral("letters"), key.letters},
                                                       {QStringLiteral("kind"), key.kind},
                                                       {QStringLiteral("row"), row},
                                                       {QStringLiteral("column"), column},
                                                   });
            auto *item = qobject_cast<QQuickItem *>(made);
            if (item == nullptr) {
                m_delegate->completeCreate();
                delete made;
                continue;
            }
            item->setParentItem(this);
            m_delegate->completeCreate();
            m_keys.append(item);
        }
    }
    place();
    tellHeld();
}

/* Each delegate that has a `held` property: whether it is the key held, as
 * far as `lock.keypad_held` lets the scene know. */
void SoliumSecretKeypad::tellHeld()
{
    const int held = m_lock ? solium_secret_state()->held : 0;
    for (int at = 0; at < m_keys.size(); ++at) {
        QQuickItem *key = m_keys.at(at);
        if (key == nullptr) {
            continue;
        }
        QQmlProperty property(key, QStringLiteral("held"));
        if (property.isValid() && property.isWritable()) {
            property.write(held == at + 1);
        }
    }
}

void SoliumSecretKeypad::place()
{
    int at = 0;
    for (int row = 0; row < m_lengths.size(); ++row) {
        for (int column = 0; column < m_lengths.at(row); ++column, ++at) {
            if (at >= m_keys.size()) {
                return;
            }
            QQuickItem *key = m_keys.at(at);
            if (key == nullptr) {
                continue;
            }
            const QRectF rect = cell(row, column);
            key->setPosition(rect.topLeft());
            key->setSize(rect.size());
        }
    }
}

int SoliumSecretKeypad::keyAt(QPointF local) const
{
    if (local.x() < 0 || local.y() < 0 || local.x() >= width() || local.y() >= height()) {
        return -1;
    }
    const int rows = static_cast<int>(m_lengths.size());
    if (rows == 0) {
        return -1;
    }
    const int row = std::min(rows - 1, static_cast<int>(std::floor(local.y() / (height() / rows))));
    const int columns = m_lengths.at(row);
    if (columns <= 0) {
        return -1;
    }
    const int column =
        std::min(columns - 1, static_cast<int>(std::floor(local.x() / (width() / columns))));
    int index = 0;
    for (int before = 0; before < row; ++before) {
        index += m_lengths.at(before);
    }
    return index + column;
}

namespace {

/* Whether `item` is drawn at all: visible, enabled, and not faded out by
 * itself or anything over it. */
bool shown(const QQuickItem *item)
{
    if (!item->isVisible() || !item->isEnabled()) {
        return false;
    }
    for (const QQuickItem *each = item; each != nullptr; each = each->parentItem()) {
        if (each->opacity() <= 0.0) {
            return false;
        }
    }
    return true;
}

} // namespace

int solium_keypad_at(QQuickItem *root, QPointF at)
{
    if (root == nullptr) {
        return -1;
    }
    if (auto *pad = qobject_cast<SoliumSecretKeypad *>(root); pad != nullptr && shown(pad)) {
        const int key = pad->keyAt(pad->mapFromScene(at));
        if (key >= 0) {
            return key;
        }
    }
    for (QQuickItem *child : root->childItems()) {
        const int key = solium_keypad_at(child, at);
        if (key >= 0) {
            return key;
        }
    }
    return -1;
}

bool solium_keypad_near(QQuickItem *root, QPointF at, qreal margin)
{
    if (root == nullptr) {
        return false;
    }
    if (auto *pad = qobject_cast<SoliumSecretKeypad *>(root); pad != nullptr && shown(pad)) {
        const QPointF local = pad->mapFromScene(at);
        if (local.x() >= -margin && local.y() >= -margin && local.x() < pad->width() + margin
            && local.y() < pad->height() + margin) {
            return true;
        }
    }
    for (QQuickItem *child : root->childItems()) {
        if (solium_keypad_near(child, at, margin)) {
            return true;
        }
    }
    return false;
}

/* What Rust publishes once a frame when it moved: the lock's state, the
 * field and the keypad. 0 when Qt has not started, so it is sent again. */
extern "C" int solium_qml_lock_publish(const char *json)
{
    if (QCoreApplication::instance() == nullptr || json == nullptr) {
        return 0;
    }
    QJsonParseError parsed{};
    const QJsonDocument document = QJsonDocument::fromJson(QByteArray(json), &parsed);
    if (parsed.error != QJsonParseError::NoError || !document.isObject()) {
        return 0;
    }
    const QJsonObject next = document.object();
    solium_secret_state()->publish(next.value(QStringLiteral("field")).toObject(),
                                   next.value(QStringLiteral("keypad")).toObject());
    solium_lock()->publish(next);
    return 1;
}

extern "C" int solium_qml_set_typed(int length, int selected, int accepting)
{
    if (QCoreApplication::instance() == nullptr) {
        return 0;
    }
    solium_typed_state()->publish(QJsonObject{{QStringLiteral("length"), length},
                                              {QStringLiteral("selected"), selected != 0},
                                              {QStringLiteral("accepting"), accepting != 0}},
                                  {});
    return 1;
}

bool solium_shows_secret_field(const QQuickItem *item)
{
    if (item == nullptr || !item->isVisible() || !item->isEnabled()) {
        return false;
    }
    if (qobject_cast<const SoliumSecretField *>(item) != nullptr) {
        return true;
    }
    const QList<QQuickItem *> children = item->childItems();
    return std::any_of(children.begin(), children.end(), solium_shows_secret_field);
}

/* `Lock.submit()` and `Lock.clear()` since the last call, as bits. */
extern "C" int solium_qml_lock_take_requests()
{
    if (QCoreApplication::instance() == nullptr) {
        return 0;
    }
    return solium_lock()->takeRequests();
}

/* Every method and property a type declares itself, one per line, for the
 * tests that nothing in QML can unlock: `method <name>`, `signal <name>`, and
 * `property <name> <read-only|writable>`. "lock", "field" or "keypad".
 * `lock_auth::tests::nothing_in_qml_can_unlock_or_read_the_secret`. */
extern "C" const char *solium_qml_lock_api_for_test(const char *which)
{
    static QByteArray text;
    const QMetaObject *meta = nullptr;
    const QByteArray name(which != nullptr ? which : "");
    if (name == "lock") {
        meta = &SoliumLockAttached::staticMetaObject;
    } else if (name == "field") {
        meta = &SoliumSecretField::staticMetaObject;
    } else if (name == "keypad") {
        meta = &SoliumSecretKeypad::staticMetaObject;
    }
    text.clear();
    if (meta == nullptr) {
        return text.constData();
    }
    for (int index = meta->methodOffset(); index < meta->methodCount(); ++index) {
        const QMetaMethod method = meta->method(index);
        text += method.methodType() == QMetaMethod::Signal ? "signal " : "method ";
        text += method.name();
        text += '\n';
    }
    for (int index = meta->propertyOffset(); index < meta->propertyCount(); ++index) {
        const QMetaProperty property = meta->property(index);
        text += "property ";
        text += property.name();
        text += property.isWritable() ? " writable\n" : " read-only\n";
    }
    return text.constData();
}
