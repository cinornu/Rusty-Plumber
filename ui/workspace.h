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
    quint64 settings = 1;
    QList<Window *> opened{};
    QTimer periodic{}, changes{};
    std::optional<rust::Box<Recovery>> store{};
    QFutureWatcher<qint64> *pending = nullptr;
    QByteArray written{};
    qint64 lastSaved = 0;
    bool paused = false, quitting = false;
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
    void reconfigure(bool wasEnabled);
    void report(const QString &message = {});
    void finishWrite();
    bool checkpoint(bool final);
};
