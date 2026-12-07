// The Polish route's cleanup model row (ADR 0111): the readiness of the
// model `[polish] cleanup_model` names, its download size and progress,
// and the download that fetches it, read from `speech.models.status`
// with the `cleanup` provider and kept current by `model.download`.
// Whether the tagger is on is the key itself, which the settings model
// writes; the row sets `modelId` from it.
#pragma once

#include "daemon_link.h"

#include <QJsonObject>
#include <QObject>
#include <QString>

namespace dettivo {

class CleanupModel : public QObject {
    Q_OBJECT
    Q_PROPERTY(QString modelId READ modelId WRITE setModelId NOTIFY changed)
    // `ready`, `unverified`, `missing`, `partial`, `downloading`,
    // `quarantined`, `queued` (asked for here and waiting for a download
    // slot, which the daemon reports by what is on disk), `unlisted` (the
    // catalogue has no such id), or empty while unknown or switched off.
    Q_PROPERTY(QString readiness READ readiness NOTIFY changed)
    Q_PROPERTY(bool ready READ ready NOTIFY changed)
    Q_PROPERTY(bool downloading READ downloading NOTIFY changed)
    Q_PROPERTY(double progress READ progress NOTIFY changed)
    Q_PROPERTY(QString size READ size NOTIFY changed)
    Q_PROPERTY(QString error READ error NOTIFY changed)

public:
    explicit CleanupModel(DaemonLink *link, QObject *parent = nullptr);

    QString modelId() const { return m_modelId; }
    /// The key's value; a new id is read from the daemon, an empty one
    /// clears the row.
    void setModelId(const QString &id);
    QString readiness() const;
    bool ready() const;
    bool downloading() const { return m_readiness == QStringLiteral("downloading"); }
    double progress() const { return m_progress; }
    QString size() const { return m_size; }
    QString error() const { return m_error; }

    Q_INVOKABLE void refresh();
    /// `speech.models.download` for the model; the daemon verifies it.
    Q_INVOKABLE void download();
    Q_INVOKABLE void cancel();

    /// Applies a `speech.models.status` answer (tests, the sample).
    void applyStatus(const QJsonObject &result);

public slots:
    void handleNotification(const QString &topic, const QJsonObject &payload);

signals:
    void changed();

private:
    void act(const QString &method);

    DaemonLink *m_link;
    QString m_modelId;
    QString m_readiness;
    QString m_size;
    QString m_error;
    double m_progress = 0.0;
    bool m_requested = false;
};

}  // namespace dettivo
