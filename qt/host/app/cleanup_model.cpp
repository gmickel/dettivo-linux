#include "cleanup_model.h"
#include "status_format.h"

#include <QJsonArray>
#include <QJsonValue>

namespace dettivo {

namespace {

const QString kProvider = QStringLiteral("cleanup");

}  // namespace

CleanupModel::CleanupModel(DaemonLink *link, QObject *parent) : QObject(parent), m_link(link)
{
    if (m_link != nullptr) {
        connect(m_link, &DaemonLink::connectedChanged, this, [this](bool connected) {
            // A restarted daemon has no queue, so nothing asked for here
            // is waiting any longer.
            m_requested = false;
            if (connected)
                refresh();
        });
        connect(m_link, &DaemonLink::notification, this, &CleanupModel::handleNotification);
    }
}

QString CleanupModel::readiness() const
{
    // The daemon reports a transfer waiting for a slot by what is on disk.
    const bool waiting = m_readiness == QStringLiteral("missing") || m_readiness == QStringLiteral("partial")
                         || m_readiness == QStringLiteral("quarantined");
    return m_requested && waiting ? QStringLiteral("queued") : m_readiness;
}

bool CleanupModel::ready() const
{
    return m_readiness == QStringLiteral("ready") || m_readiness == QStringLiteral("unverified");
}

void CleanupModel::setModelId(const QString &id)
{
    const QString trimmed = id.trimmed();
    if (trimmed == m_modelId)
        return;
    m_modelId = trimmed;
    m_requested = false;
    m_readiness.clear();
    m_error.clear();
    m_progress = 0.0;
    emit changed();
    refresh();
}

void CleanupModel::refresh()
{
    if (m_modelId.isEmpty() || m_link == nullptr || !m_link->connected())
        return;
    const QString asked = m_modelId;
    m_link->call(QStringLiteral("speech.models.status"), QJsonObject{{QStringLiteral("provider"), kProvider}, {QStringLiteral("model"), asked}},
                 [this, asked](const QJsonObject &result, const QJsonObject &error) {
                     // An answer for an id the key no longer names is stale.
                     if (asked != m_modelId)
                         return;
                     if (!error.isEmpty()) {
                         m_readiness.clear();
                         m_error = error.value(QStringLiteral("message")).toString();
                         emit changed();
                         return;
                     }
                     applyStatus(result);
                 });
}

void CleanupModel::applyStatus(const QJsonObject &result)
{
    for (const QJsonValue &v : result.value(QStringLiteral("models")).toArray()) {
        const QJsonObject m = v.toObject();
        if (m.value(QStringLiteral("provider")).toString() != kProvider || m.value(QStringLiteral("id")).toString() != m_modelId)
            continue;
        m_readiness = m.value(QStringLiteral("readiness")).toString();
        m_size = format::modelSize(quint64(m.value(QStringLiteral("size_bytes")).toDouble()));
        m_error = m.value(QStringLiteral("error")).toString();
        const double total = m.value(QStringLiteral("bytes_total")).toDouble();
        m_progress = total > 0 ? m.value(QStringLiteral("bytes_done")).toDouble() / total : 0.0;
        emit changed();
        return;
    }
    // The catalogue does not list the id: nothing to fetch.
    m_readiness = QStringLiteral("unlisted");
    m_size.clear();
    m_error.clear();
    emit changed();
}

void CleanupModel::download()
{
    act(QStringLiteral("speech.models.download"));
}

void CleanupModel::cancel()
{
    act(QStringLiteral("speech.models.cancel"));
}

void CleanupModel::act(const QString &method)
{
    if (m_modelId.isEmpty() || m_link == nullptr || !m_link->connected())
        return;
    m_error.clear();
    emit changed();
    m_link->call(method, QJsonObject{{QStringLiteral("provider"), kProvider}, {QStringLiteral("model"), m_modelId}},
                 [this, method](const QJsonObject &, const QJsonObject &error) {
                     if (!error.isEmpty()) {
                         m_error = error.value(QStringLiteral("message")).toString();
                         emit changed();
                         return;
                     }
                     // A download the daemon accepted but has not started
                     // waits in its queue; a cancel takes it out.
                     m_requested = method == QStringLiteral("speech.models.download");
                     refresh();
                 });
}

void CleanupModel::handleNotification(const QString &topic, const QJsonObject &payload)
{
    if (topic != QStringLiteral("model.download") || payload.value(QStringLiteral("provider")).toString() != kProvider
        || payload.value(QStringLiteral("model")).toString() != m_modelId)
        return;
    const QString state = payload.value(QStringLiteral("state")).toString();
    const double total = payload.value(QStringLiteral("bytes_total")).toDouble();
    m_progress = total > 0 ? payload.value(QStringLiteral("bytes_done")).toDouble() / total : m_progress;
    m_requested = false;
    if (state == QStringLiteral("running")) {
        m_readiness = QStringLiteral("downloading");
        emit changed();
        return;
    }
    m_error = payload.value(QStringLiteral("error")).toString();
    emit changed();
    // The daemon's row is the truth once the transfer ended (verified,
    // cancelled to a partial file, or failed).
    refresh();
}

}  // namespace dettivo
