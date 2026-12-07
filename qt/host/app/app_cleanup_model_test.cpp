// The Polish route's cleanup model row without a daemon (ADR 0111): the
// row reads the model the key names through the `cleanup` provider, sizes
// it with the Models table's helper, follows a download's events, sends
// the download for that model, drops an answer for an id the key no
// longer names, and clears when the key empties.
#include "cleanup_model.h"
#include "fake_link.h"

#include <QJsonArray>
#include <QSignalSpy>
#include <QTest>

using namespace dettivo;
using dettivo::test::FakeLink;

namespace {

QJsonObject statusOf(const QString &readiness, double done = 0, double total = 0)
{
    return QJsonObject{{QStringLiteral("models"),
                        QJsonArray{QJsonObject{{QStringLiteral("provider"), QStringLiteral("cleanup")},
                                               {QStringLiteral("id"), QStringLiteral("dettivo-cleanup-v1")},
                                               {QStringLiteral("readiness"), readiness},
                                               {QStringLiteral("size_bytes"), 67234485.0},
                                               {QStringLiteral("bytes_done"), done},
                                               {QStringLiteral("bytes_total"), total}}}}};
}

}  // namespace

class CleanupModelTest : public QObject {
    Q_OBJECT

private slots:
    void readsTheNamedModelThroughTheCleanupProvider()
    {
        FakeLink link;
        link.setConnected(true);
        link.answers.insert(QStringLiteral("speech.models.status"), statusOf(QStringLiteral("missing")));
        CleanupModel row(&link);
        row.setModelId(QStringLiteral(" dettivo-cleanup-v1 "));
        QCOMPARE(row.modelId(), QStringLiteral("dettivo-cleanup-v1"));
        const QJsonObject asked = link.lastParams.value(QStringLiteral("speech.models.status"));
        QCOMPARE(asked.value(QStringLiteral("provider")).toString(), QStringLiteral("cleanup"));
        QCOMPARE(asked.value(QStringLiteral("model")).toString(), QStringLiteral("dettivo-cleanup-v1"));
        QCOMPARE(row.readiness(), QStringLiteral("missing"));
        QVERIFY(!row.ready());
        QCOMPARE(row.size(), QStringLiteral("67 MB"));

        link.answers.insert(QStringLiteral("speech.models.status"), statusOf(QStringLiteral("ready")));
        link.answers.insert(QStringLiteral("speech.models.download"), QJsonObject());
        row.download();
        QCOMPARE(link.lastParams.value(QStringLiteral("speech.models.download")).value(QStringLiteral("provider")).toString(),
                 QStringLiteral("cleanup"));
        QVERIFY(row.ready());
    }

    void followsADownloadAndClearsWithTheKey()
    {
        FakeLink link;
        link.setConnected(true);
        link.answers.insert(QStringLiteral("speech.models.status"), statusOf(QStringLiteral("missing")));
        CleanupModel row(&link);
        row.setModelId(QStringLiteral("dettivo-cleanup-v1"));
        QSignalSpy changed(&row, &CleanupModel::changed);

        const QJsonObject running{{QStringLiteral("provider"), QStringLiteral("cleanup")},
                                  {QStringLiteral("model"), QStringLiteral("dettivo-cleanup-v1")},
                                  {QStringLiteral("state"), QStringLiteral("running")},
                                  {QStringLiteral("bytes_done"), 25.0},
                                  {QStringLiteral("bytes_total"), 100.0}};
        link.notify(QStringLiteral("model.download"), running);
        QVERIFY(row.downloading());
        QCOMPARE(row.progress(), 0.25);
        QVERIFY(!changed.isEmpty());

        // Another provider's event leaves the row alone.
        QJsonObject other = running;
        other.insert(QStringLiteral("provider"), QStringLiteral("whisper"));
        other.insert(QStringLiteral("bytes_done"), 90.0);
        link.notify(QStringLiteral("model.download"), other);
        QCOMPARE(row.progress(), 0.25);

        link.answers.insert(QStringLiteral("speech.models.status"), statusOf(QStringLiteral("ready")));
        QJsonObject done = running;
        done.insert(QStringLiteral("state"), QStringLiteral("done"));
        link.notify(QStringLiteral("model.download"), done);
        QVERIFY(row.ready());

        const int calls = int(link.calls.size());
        row.setModelId(QString());
        QCOMPARE(row.readiness(), QString());
        row.download();
        QCOMPARE(int(link.calls.size()), calls);
    }

    // With one download slot the daemon reports a model waiting behind
    // another as missing; once asked for here it reads as queued, and a
    // cancel takes it back to missing.
    void aDownloadWaitingForASlotReadsAsQueued()
    {
        FakeLink link;
        link.setConnected(true);
        link.answers.insert(QStringLiteral("speech.models.status"), statusOf(QStringLiteral("missing")));
        link.answers.insert(QStringLiteral("speech.models.download"), QJsonObject());
        link.answers.insert(QStringLiteral("speech.models.cancel"), QJsonObject());
        CleanupModel row(&link);
        row.setModelId(QStringLiteral("dettivo-cleanup-v1"));
        QCOMPARE(row.readiness(), QStringLiteral("missing"));
        row.download();
        QCOMPARE(row.readiness(), QStringLiteral("queued"));
        row.cancel();
        QCOMPARE(row.readiness(), QStringLiteral("missing"));
        row.download();
        link.notify(QStringLiteral("model.download"),
                    QJsonObject{{QStringLiteral("provider"), QStringLiteral("cleanup")},
                                {QStringLiteral("model"), QStringLiteral("dettivo-cleanup-v1")},
                                {QStringLiteral("state"), QStringLiteral("running")}});
        QCOMPARE(row.readiness(), QStringLiteral("downloading"));

        // A partial file asked to resume waits the same way, and a
        // reconnect (a restarted daemon keeps no queue) forgets the wait.
        link.answers.insert(QStringLiteral("speech.models.status"), statusOf(QStringLiteral("partial")));
        row.refresh();
        row.download();
        QCOMPARE(row.readiness(), QStringLiteral("queued"));
        link.setConnected(true);
        QCOMPARE(row.readiness(), QStringLiteral("partial"));
    }

    void aStaleAnswerOrARefusalNeverShowsAsReady()
    {
        FakeLink link;
        link.setConnected(true);
        link.defer = true;
        link.answers.insert(QStringLiteral("speech.models.status"), statusOf(QStringLiteral("ready")));
        CleanupModel row(&link);
        row.setModelId(QStringLiteral("dettivo-cleanup-v1"));
        row.setModelId(QStringLiteral("other-model"));
        link.answerPending();
        QVERIFY(!row.ready());
        QCOMPARE(row.readiness(), QStringLiteral("unlisted"));

        link.defer = false;
        link.errors.insert(QStringLiteral("speech.models.download"),
                           QJsonObject{{QStringLiteral("message"), QStringLiteral("unavailable")}});
        row.download();
        QCOMPARE(row.error(), QStringLiteral("unavailable"));
    }
};

QTEST_GUILESS_MAIN(CleanupModelTest)
#include "app_cleanup_model_test.moc"
