#include <QtCore/QString>

#include "popout.h"

#include "attached.h"
#include "host.h"

#include <QtCore/QHash>

#include <algorithm>

namespace {

const QString kEdges[4] = {QStringLiteral("bottom"), QStringLiteral("top"),
                           QStringLiteral("left"), QStringLiteral("right")};
const QString kAligns[3] = {QStringLiteral("start"), QStringLiteral("center"),
                            QStringLiteral("end")};

template <int N>
int among(const QString (&words)[N], const QString &word)
{
    const auto *found = std::find(words, words + N, word);
    return found == words + N ? -1 : int(found - words);
}

QHash<unsigned int, SoliumPopout *> &all()
{
    static QHash<unsigned int, SoliumPopout *> popouts;
    return popouts;
}

int g_open = 0;

} // namespace

SoliumPopout *solium_popout(unsigned int id)
{
    return all().value(id);
}

SoliumPopout::~SoliumPopout()
{
    all().remove(m_id);
    if (m_open) {
        --g_open;
    }
    if (m_hosting != nullptr) {
        m_hosting->popouts.removeAll(this);
        solium_qml_touched();
    }
}

void SoliumPopout::componentComplete()
{
    static unsigned int last = 0;
    m_id = ++last;
    all().insert(m_id, this);
    m_hosting = solium_hosting_of(this);
    if (m_hosting != nullptr && !m_hosting->lock) {
        m_hosting->popouts.append(this);
        ask();
        return;
    }
    m_hosting = nullptr;
    qWarning("a Popout opens from a scene hosted on a monitor, and not from a window's frame or "
             "the lock's");
}

void SoliumPopout::ask()
{
    solium_qml_touched();
}

void SoliumPopout::setContent(QQmlComponent *content)
{
    if (content != m_content) {
        m_content = content;
        emit contentChanged();
    }
}

QQuickItem *SoliumPopout::anchor() const
{
    return m_anchor != nullptr ? m_anchor.data() : qobject_cast<QQuickItem *>(parent());
}

void SoliumPopout::setAnchor(QQuickItem *anchor)
{
    if (anchor != m_anchor) {
        m_anchor = anchor;
        ask();
        emit anchorChanged();
    }
}

void SoliumPopout::setOpen(bool open)
{
    if (open != m_open) {
        m_open = open;
        g_open += open ? 1 : -1;
        ask();
        emit openChanged();
    }
}

void SoliumPopout::setEdge(const QString &edge)
{
    if (among(kEdges, edge) < 0) {
        qWarning("a Popout's edge is \"bottom\", \"top\", \"left\" or \"right\", not \"%s\"",
                 qPrintable(edge));
        return;
    }
    if (edge != m_edge) {
        m_edge = edge;
        ask();
        emit placeChanged();
    }
}

void SoliumPopout::setAlign(const QString &align)
{
    if (among(kAligns, align) < 0) {
        qWarning("a Popout's align is \"start\", \"center\" or \"end\", not \"%s\"",
                 qPrintable(align));
        return;
    }
    if (align != m_align) {
        m_align = align;
        ask();
        emit placeChanged();
    }
}

void SoliumPopout::setGap(qreal gap)
{
    if (gap != m_gap) {
        m_gap = gap;
        ask();
        emit placeChanged();
    }
}

void SoliumPopout::setSide(const QString &side)
{
    if (side != m_side) {
        m_side = side;
        emit sideChanged();
    }
}

void SoliumPopout::setItem(QQuickItem *item)
{
    /* One that went is told of though it is null by now: it was deleted before
     * its scene's hosting record. */
    if (item != m_item || item == nullptr) {
        m_item = item;
        emit itemChanged();
    }
}

extern "C" int solium_qml_popouts_open(void)
{
    return g_open;
}

int solium_popouts_read(const SoliumHosting *hosting, SoliumQmlPopout *out, int cap)
{
    int count = 0;
    for (const SoliumPopout *each : hosting->popouts) {
        const QQuickItem *anchor = each->anchor();
        if (!each->isOpen() || each->content() == nullptr || anchor == nullptr
            || anchor->window() == nullptr) {
            continue;
        }
        if (count < cap) {
            SoliumQmlPopout &popout = out[count];
            popout.id = each->id();
            const QRectF at =
                anchor->mapRectToScene(QRectF(0.0, 0.0, anchor->width(), anchor->height()));
            popout.anchor[0] = at.x();
            popout.anchor[1] = at.y();
            popout.anchor[2] = at.width();
            popout.anchor[3] = at.height();
            popout.edge = among(kEdges, each->edge());
            popout.align = among(kAligns, each->align());
            popout.gap = each->gap();
        }
        ++count;
    }
    return count;
}

extern "C" void solium_qml_popout_side(unsigned int id, int edge)
{
    SoliumPopout *popout = solium_popout(id);
    if (popout != nullptr && edge >= 0 && edge < 4) {
        popout->setSide(kEdges[edge]);
    }
}
