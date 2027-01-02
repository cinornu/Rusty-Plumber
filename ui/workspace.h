#pragma once
#include "accounts.h"
#include <optional>

class Window;
struct Workspace {
    QString root;
    QJsonObject config;
    rust::Box<Book> book;
    Languages &languages;
    Accounts &accounts;
    rust::Box<AiHub> ai;
    rust::Box<UpdateHub> updater;
    quint64 settings = 1;
    QList<Window *> opened{};
    QTimer periodic{}, changes{}, outputs{};
    std::optional<rust::Box<Recovery>> store{};
    struct Saved {
        qint64 time;
        bool outputFailed;
    };
    QFutureWatcher<Saved> *pending = nullptr;
    QEventLoop *finishLoop = nullptr;
    QByteArray written{};
    qint64 lastSaved = 0;
    bool paused = false, quitting = false, finishing = false, accessPending = false, aiPromptOpen = false;
    bool updatePromptOpen = false, updatePromptScheduled = false, relaunchAfterUpdate = false,
         updateRestarting = false, updateHelperLaunched = false;
    QString promptedUpdateVersion{};
    qint64 promptedUpdateCheck = -1;
    ~Workspace() {
        if (pending)
            pending->waitForFinished();
    }
    bool outputDue = false, outputFailed = false, rainbow = false;
    bool outputEnabled() const { return enabled() && config["recover_output"].toBool(); }
    void refreshAccess();
    void scheduleOutputs();
    void scheduleAiPrompt(Window *preferred = nullptr);
    int mode() const { return config["workspace_mode"].toInt(); }
    bool enabled() const { return mode() && config["record_history"].toBool(true); }
    void changed() {
        if (store && !paused && !quitting && !changes.isActive())
            changes.start(900);
    }
    bool confirmMemory(QWidget *parent, QSize area, const QJsonArray &layout = {}) const;
    QJsonArray capture() const;
    void restore(const QJsonArray &layout);
    void initialize();
    void reconfigure(bool wasEnabled, bool hadOutput = false);
    void report(const QString &message = {});
    void finishWrite();
    bool checkpoint(bool final);
};
