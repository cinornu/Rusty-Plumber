#pragma once
#include "workspace.h"

inline bool Workspace::confirmMemory(QWidget *parent, QSize area, const QJsonArray &layout) const {
    const QFontMetricsF fm(Terminal::terminalFont(config));
    const auto estimate = [&](QSize size) {
        const int cols = qMax(2, int((size.width() - 12) / qMax(1.0, fm.horizontalAdvance('M'))));
        const int rows = qMax(1, int((size.height() - 12) / (fm.height() + 2)));
        return history_bytes(cols, rows, config["history_lines"].toInt(2048),
                             config["archive_mib"].toInt(4));
    };
    quint64 bytes = 0;
    for (auto w : opened)
        for (auto page : w->pages)
            bytes += page->term->historyEstimate(config);
    if (layout.isEmpty())
        bytes += estimate(area);
    for (const auto value : layout) {
        const auto w = value.toObject();
        const auto rect = w["rect"].toArray();
        QSize size(rect[2].toInt(), rect[3].toInt());
        if (w["maximized"].toBool()) {
            auto screen = QGuiApplication::screenAt(QPoint(rect[0].toInt(), rect[1].toInt()));
            size = (screen ? screen : QGuiApplication::primaryScreen())->availableSize();
        }
        const auto right = w["outer"].toArray()[1].toInt();
        if (right > 0 && !w["floating"].toBool() && !w["maximized"].toBool())
            size.setWidth(right);
        bytes += estimate(size) * w["tabs"].toArray().size();
    }
    constexpr quint64 mib = 1024 * 1024;
    const auto limit = config["memory_warning_mib"].toInt(1024);
    if (bytes <= mib * limit)
        return true;
    return QMessageBox::warning(
               parent, UiText::tr("Terminal history memory"),
               UiText::tr("Estimated memory with full history is %1 MiB across all windows. The warning "
                          "threshold is %2 MiB. Continue without reducing existing history?")
                   .arg((bytes + mib - 1) / mib)
                   .arg(limit),
               QMessageBox::Yes | QMessageBox::No, QMessageBox::No) == QMessageBox::Yes;
}

inline QJsonArray Workspace::capture() const {
    QList<Window *> included;
    for (auto w : opened)
        if (!w->floating || (w->current() && w->current()->recoverable))
            included.append(w);
    QJsonArray layout;
    auto sizes = [](QSplitter *split) {
        const auto values = split->sizes();
        return QJsonArray{values.value(0), values.value(1)};
    };
    for (auto w : included) {
        const auto rect = w->normalGeometry().isValid() ? w->normalGeometry() : w->geometry();
        QJsonArray tabs;
        QHash<QSplitter *, int> groups;
        int active = 0;
        for (auto p : w->pages) {
            if (!p->recoverable)
                continue;
            if (p == w->current())
                active = int(tabs.size());
            auto split = p->group();
            if (split && !groups.contains(split))
                groups.insert(split, int(tabs.size()));
            const int position = split ? split->indexOf(p) : -1;
            int order = split ? 0 : -1;
            for (int k = 0; k < position; ++k)
                if (static_cast<Page *>(split->widget(k))->recoverable)
                    ++order;
            tabs.append(QJsonObject{{"host", p->host},
                                    {"port", p->port},
                                    {"phase", int(p->term->phase)},
                                    {"color", p->tabColor.isValid() ? p->tabColor.name() : QString()},
                                    {"group", groups.value(split, -1)},
                                    {"order", order},
                                    {"weight", split ? split->sizes().value(position) : 0},
                                    {"vertical", split && split->orientation() == Qt::Vertical}});
        }
        layout.append(QJsonObject{{"rect", QJsonArray{rect.x(), rect.y(), rect.width(), rect.height()}},
                                  {"maximized", w->isMaximized()},
                                  {"floating", w->floating},
                                  {"origin", int(included.indexOf(w->origin.data()))},
                                  {"active", active},
                                  {"book", w->ui.book->currentIndex()},
                                  {"outer", sizes(w->ui.outer)},
                                  {"left", sizes(w->ui.left)},
                                  {"tabs", tabs}});
    }
    return layout;
}

inline QRect visibleRect(QRect rect) {
    auto screen = QGuiApplication::screenAt(rect.center());
    if (!screen)
        screen = QGuiApplication::primaryScreen();
    const auto area = screen->availableGeometry();
    rect.setSize(rect.size().boundedTo(area.size()));
    rect.moveLeft(qBound(area.left(), rect.left(), area.right() - rect.width() + 1));
    rect.moveTop(qBound(area.top(), rect.top(), area.bottom() - rect.height() + 1));
    return rect;
}

inline void Workspace::restore(const QJsonArray &layout) {
    while (opened.size() < layout.size()) {
        auto extra = new Window(*this);
        extra->setAttribute(Qt::WA_DeleteOnClose);
    }
    for (int i = 0; i < layout.size(); ++i) {
        auto w = opened.at(i);
        auto data = layout.at(i).toObject();
        auto rect = data["rect"].toArray();
        w->setGeometry(
            visibleRect({rect[0].toInt(), rect[1].toInt(), rect[2].toInt(), rect[3].toInt()}));
        const auto tabs = data["tabs"].toArray();
        QMap<int, QMultiMap<int, int>> groups;
        for (int j = 0; j < tabs.size(); ++j) {
            auto tab = tabs.at(j).toObject();
            auto p = new Page(root, tab["host"].toString(), tab["port"].toInt(), config);
            p->core->restore_tab(rs(p->host), p->port);
            p->tabColor = QColor(tab["color"].toString());
            w->adopt(p);
            if (tab["group"].toInt() >= 0)
                groups[tab["group"].toInt()].insert(tab["order"].toInt(), j);
        }
        for (const auto &members : std::as_const(groups)) {
            if (members.size() < 2)
                continue;
            auto first = w->pages.at(members.first());
            auto orientation =
                tabs.at(members.first())["vertical"].toBool() ? Qt::Vertical : Qt::Horizontal;
            QList<int> weights;
            for (int j : members) {
                if (j != members.first())
                    w->splitPage(first, w->pages.at(j), orientation);
                weights << tabs.at(j)["weight"].toInt();
            }
            first->group()->setSizes(weights);
        }
        w->ui.tabs->setCurrentIndex(data["active"].toInt());
        w->ui.book->setCurrentIndex(data["book"].toInt());
        auto sizes = [&](QSplitter *split, QString key) {
            auto values = data[key].toArray();
            split->setSizes({values[0].toInt(), values[1].toInt()});
        };
        sizes(w->ui.outer, "outer");
        sizes(w->ui.left, "left");
        w->origin = opened.value(data["origin"].toInt());
        w->setFloating(data["floating"].toBool());
        if (data["maximized"].toBool())
            w->setWindowState(Qt::WindowMaximized);
        w->show();
        w->selectPage();
    }
}

inline void Workspace::report(const QString &message) {
    auto text = message;
    if (lastSaved)
        text += (text.isEmpty() ? "" : " · ") +
                UiText::tr("Workspace saved %1")
                    .arg(QDateTime::fromSecsSinceEpoch(lastSaved).toString("MM-dd HH:mm:ss"));
    for (auto w : opened) {
        w->recoveryStatus->setText(text);
        w->recoveryStatus->setToolTip(text);
        w->recoveryStatus->setVisible(!text.isEmpty());
    }
}

inline void Workspace::finishWrite() {
    if (!pending)
        return;
    auto job = std::exchange(pending, nullptr);
    const auto saved = job->result();
    job->deleteLater();
    if (!saved) {
        report(UiText::tr("Save failed. Layout changes may be lost."));
        return;
    }
    lastSaved = saved;
    report();
}

inline bool Workspace::checkpoint(bool final) {
    if (!store || paused || !enabled())
        return true;
    if (pending) {
        if (!final) {
            changed();
            return true;
        }
        finishWrite();
    }
    const auto data = QJsonDocument(capture()).toJson(QJsonDocument::Compact);
    if (!final && written == data)
        return true;
    written = data;
    auto save = [storage = store->operator->(), data, final, crashOnly = mode() == 1]() -> qint64 {
        try {
            if (final && crashOnly) {
                storage->clear_workspace();
                return QDateTime::currentSecsSinceEpoch();
            }
            return storage->save_workspace(rs(QString::fromUtf8(data)), final);
        } catch (const std::exception &) {
            return 0;
        }
    };
    if (final) {
        if (save())
            return true;
        QMessageBox::warning(nullptr, UiText::tr("Workspace recovery"),
                             UiText::tr("Save failed. Layout changes may be lost.") + "\n" +
                                 (lastSaved
                                      ? UiText::tr("Workspace saved %1")
                                            .arg(QDateTime::fromSecsSinceEpoch(lastSaved).toString())
                                      : UiText::tr("No successful save.")));
        return false;
    }
    pending = new QFutureWatcher<qint64>(&changes);
    QObject::connect(pending, &QFutureWatcherBase::finished, &changes, [this, job = pending] {
        if (job == pending)
            finishWrite();
    });
    pending->setFuture(QtConcurrent::run(save));
    return true;
}

inline void Workspace::initialize() {
    changes.setSingleShot(true);
    for (auto timer : {&changes, &periodic})
        QObject::connect(timer, &QTimer::timeout, timer, [this] {
            if (!quitting)
                checkpoint(false);
        });
    if (!enabled())
        return;
    paused = true;
    try {
        store.emplace(open_recovery(rs(root)));
        auto raw = qs((*store)->read_workspace());
        if (!raw.isEmpty()) {
            auto file = QJsonDocument::fromJson(raw.toUtf8()).object();
            auto snapshot = file["snapshot"].toObject();
            const bool clean = snapshot["clean"].toBool();
            const bool fallback = file["fallback"].toBool();
            lastSaved = snapshot["saved"].toInteger();
            auto layout = snapshot["windows"].toArray();
            if (!layout.isEmpty() && (fallback || !clean || mode() == 2)) {
                int tabs = 0;
                for (const QJsonValue w : layout)
                    tabs += int(w.toObject()["tabs"].toArray().size());
                QMessageBox question(
                    QMessageBox::Question, UiText::tr("Workspace recovery"),
                    fallback ? UiText::tr("The latest layout is unreadable. Restore the previous copy?")
                    : clean  ? UiText::tr("Restore your saved workspace?")
                             : UiText::tr("The last run ended unexpectedly. Restore the workspace?"),
                    QMessageBox::NoButton);
                question.setInformativeText(
                    UiText::tr("%1 · %2 windows · %3 tabs\nTabs open disconnected. Choose Later to keep "
                               "this copy without saving this run.")
                        .arg(QDateTime::fromSecsSinceEpoch(lastSaved).toString("yyyy-MM-dd HH:mm:ss"))
                        .arg(layout.size())
                        .arg(tabs));
                auto recover = question.addButton(UiText::tr("Restore"), QMessageBox::AcceptRole);
                auto later = question.addButton(UiText::tr("Later"), QMessageBox::RejectRole);
                question.setDefaultButton(later);
                question.exec();
                if (question.clickedButton() != recover) {
                    report(UiText::tr("Recovery deferred. Saving paused."));
                    return;
                }
            } else if (clean && mode() == 1)
                layout = {};
            if (!layout.isEmpty()) {
                if (!confirmMemory(nullptr, {}, layout)) {
                    report(UiText::tr("Recovery deferred. Saving paused."));
                    return;
                }
                restore(layout);
            }
        }
        paused = false;
        periodic.start(30000);
        checkpoint(false);
    } catch (const std::exception &) {
        report(UiText::tr("Recovery unavailable. Check the files or another running instance."));
    }
}

inline void Workspace::reconfigure(bool wasEnabled) {
    if (!config["record_history"].toBool(true))
        for (auto w : opened)
            for (auto p : w->pages)
                p->recoverable = false;
    if (enabled() == wasEnabled)
        return;
    finishWrite();
    try {
        if (!store)
            store.emplace(open_recovery(rs(root)));
        if (!enabled()) {
            periodic.stop();
            changes.stop();
            (*store)->clear_workspace();
            store.reset();
            written.clear();
            lastSaved = 0;
            report();
        } else {
            if (!qs((*store)->read_workspace()).isEmpty()) {
                paused = true;
                report(UiText::tr("Recovery deferred. Saving paused."));
                return;
            }
            paused = false;
            periodic.start(30000);
            changed();
        }
    } catch (const std::exception &) {
        paused = true;
        report(UiText::tr("Recovery unavailable. Check the files or another running instance."));
    }
}
