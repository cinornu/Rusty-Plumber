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
        if (!w->floating || std::any_of(w->pages.cbegin(), w->pages.cend(),
                                        [](Page *p) { return p->recoverable; }))
            included.append(w);
    QJsonArray layout;
    auto sizes = [](QSplitter *split) {
        const auto values = split->sizes();
        return QJsonArray{values.value(0), values.value(1)};
    };
    auto collectSplitPages = [](QSplitter *root) {
        QList<Page *> list;
        auto walk = [&](auto &&self, QSplitter *s) -> void {
            for (int i = 0; i < s->count(); ++i) {
                QWidget *w = s->widget(i);
                if (auto *p = dynamic_cast<Page *>(w))
                    list.append(p);
                else if (auto *sub = qobject_cast<QSplitter *>(w);
                         sub && sub->objectName() == "panes")
                    self(self, sub);
            }
        };
        walk(walk, root);
        return list;
    };
    for (auto w : included) {
        const auto rect = w->normalGeometry().isValid() ? w->normalGeometry() : w->geometry();
        QJsonArray tabs;
        QHash<QSplitter *, int> groups;
        int active = 0;
        for (auto p : w->pages) {
            if (!p->recoverable)
                continue;
            if (p == w->current() || (!w->current() && p == w->beforeLock))
                active = int(tabs.size());
            auto split = p->group();
            if (split && !groups.contains(split))
                groups.insert(split, int(tabs.size()));
            int order = split ? 0 : -1;
            int weight = 0;
            if (split) {
                const auto members = collectSplitPages(split);
                for (auto *member : members) {
                    if (member == p)
                        break;
                    if (member->recoverable)
                        ++order;
                }
                const int position = p->parentWidget() == split ? split->indexOf(p) : -1;
                const auto weights = split->property("lockedSizes").isValid()
                                         ? split->property("lockedSizes").value<QList<int>>()
                                         : split->sizes();
                weight = position >= 0 ? weights.value(position) : 1000;
            }
            tabs.append(QJsonObject{{"host", p->host},
                                    {"output", outputEnabled() ? p->outputId : QString()},
                                    {"port", p->port},
                                    {"sftp_enabled", p->sftpEnabled},
                                    {"phase", int(p->term->phase)},
                                    {"color", p->tabColor.isValid() ? p->tabColor.name() : QString()},
                                    {"group", groups.value(split, -1)},
                                    {"order", order},
                                    {"weight", weight},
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
            auto p = new Page(root, tab["host"].toString(), tab["port"].toInt(), config,
                              tab["sftp_enabled"].toBool(true));
            p->core->restore_tab(rs(p->host), p->port);
            if (outputEnabled() && !tab["output"].toString().isEmpty()) {
                p->outputId = tab["output"].toString();
                p->restored = true;
                p->restoreOwner = &accounts;
            }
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
        w->ui.book->setCurrentIndex(data["book"].toInt());
        auto sizes = [&](QSplitter *split, QString key) {
            auto values = data[key].toArray();
            split->setSizes({values[0].toInt(), values[1].toInt()});
        };
        sizes(w->ui.outer, "outer");
        sizes(w->ui.left, "left");
        w->origin = opened.value(data["origin"].toInt());
        w->setFloating(data["floating"].toBool());
        if (const int activeTab = w->tabIndexForPage(data["active"].toInt()); activeTab >= 0)
            w->ui.tabs->setCurrentIndex(activeTab);
        else if (w->hasHomeTab())
            w->ui.tabs->setCurrentIndex(0);
        if (data["maximized"].toBool())
            w->setWindowState(Qt::WindowMaximized);
        w->selectPage();
    }
    if (outputEnabled())
        refreshAccess();
    for (auto w : opened)
        if (!w->hiddenForLock)
            w->show();
}

inline void Workspace::refreshAccess() {
    if (opened.isEmpty() || quitting)
        return;
    if (finishing) {
        accessPending = true;
        return;
    }
    const bool enabledNow = outputEnabled();
    bool lock = enabledNow && !accounts.vault->unlocked();
    if (enabledNow && !lock && !accounts.vault->enable_output_key())
        lock = true;
    Window *anchor = opened.first();
    int count = 0;
    for (auto w : opened) {
        if (anchor->floating && !w->floating)
            anchor = w;
        for (auto p : w->pages)
            if (p->restored && lock)
                ++count;
    }
    for (auto w : opened) {
        auto tabs = w->ui.tabs;
        QSignalBlocker block(tabs);
        auto active = w->current();
        const bool onHome = w->onHomeTab();
        const bool grouped = w->onLockedGroup();
        const int offset = w->homeOffset();
        const int n = w->pages.size();
        if (tabs->count() > offset + n)
            tabs->removeTab(offset + n);
        if (count && w == anchor) {
            const auto group = tabs->addTab(UiText::tr("Locked tabs (%1)").arg(count));
            for (auto side : {QTabBar::LeftSide, QTabBar::RightSide})
                tabs->setTabButton(group, side, nullptr);
            tabs->setTabData(group, QStringLiteral("locked"));
        }
        for (int i = 0; i < n; ++i) {
            auto p = w->pages[i];
            if (!p->restored)
                continue;
            if (lock || !enabledNow) {
                p->clearRecovered();
                if (p->inspection)
                    p->inspection->close();
            }
            if (!enabledNow)
                p->restored = false;
            p->locked = lock;
            if (lock) {
                if (active == p)
                    w->beforeLock = p;
                if (auto group = p->group(); group && !group->property("lockedSizes").isValid())
                    group->setProperty("lockedSizes", QVariant::fromValue(group->sizes()));
                p->hide();
                tabs->setTabText(offset + i, {});
            } else if (p->group()) {
                p->show();
            }
            tabs->setTabVisible(offset + i, !lock);
        }
        if (!lock) {
            for (auto p : w->pages)
                if (auto split = p->group(); split && split->property("lockedSizes").isValid()) {
                    auto sizes = split->property("lockedSizes").value<QList<int>>();
                    if (sizes.size() == split->count())
                        split->setSizes(sizes);
                    split->setProperty("lockedSizes", {});
                }
        }
        if (onHome) {
            tabs->setCurrentIndex(0);
        } else if (active && !active->locked) {
            tabs->setCurrentIndex(offset + w->pages.indexOf(active));
        } else if (count && w == anchor && (grouped || !active || active->locked)) {
            tabs->setCurrentIndex(offset + n);
        } else if (lock && w != anchor && (!active || active->locked)) {
            for (int i = 0; i < n; ++i)
                if (!w->pages[i]->locked && tabs->isTabVisible(offset + i)) {
                    tabs->setCurrentIndex(offset + i);
                    break;
                }
        } else if (!lock && w->beforeLock) {
            const int before = w->pages.indexOf(w->beforeLock);
            if (before >= 0)
                tabs->setCurrentIndex(offset + before);
        }
        if (!lock && (tabs->currentIndex() < 0 || !tabs->isTabVisible(tabs->currentIndex()))) {
            bool picked = false;
            for (int i = 0; i < n; ++i)
                if (tabs->isTabVisible(offset + i)) {
                    tabs->setCurrentIndex(offset + i);
                    picked = true;
                    break;
                }
            if (!picked && w->hasHomeTab())
                tabs->setCurrentIndex(0);
        }
        if (!lock)
            w->beforeLock.clear();
        const bool hasUnlockedPage =
            std::any_of(w->pages.cbegin(), w->pages.cend(), [](Page *p) { return !p->locked; });
        const bool hide = count && w != anchor && !hasUnlockedPage;
        if (hide)
            w->hide();
        if (w->floating)
            w->setWindowTitle(w->current() && !w->current()->locked
                                  ? w->current()->address() + " · Rusty Plumber"
                                  : "Rusty Plumber");
        w->selectPage();
        if (!hide && w->hiddenForLock)
            w->show();
        w->hiddenForLock = hide;
        for (auto p : w->pages)
            p->loadRecovered();
        if (!hide)
            if (auto cur = w->current())
                cur->focusContent();
    }
    if (enabledNow && !lock) {
        outputDue = true;
        changed();
    }
    if (!paused)
        report();
}

inline void Workspace::scheduleOutputs() {
    if (outputEnabled() && !paused)
        outputs.start(60000);
    else
        outputs.stop();
}

inline void Workspace::report(const QString &message) {
    auto text = message;
    if (text.isEmpty() && outputEnabled()) {
        if (!accounts.vault->unlocked())
            text = UiText::tr("Locked · Output saving paused");
        else if (outputFailed)
            text = UiText::tr("Recent output could not be saved.");
    }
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
    auto *job = pending;
    if (!job->isFinished()) {
        if (!finishing && !QCoreApplication::closingDown()) {
            QScopedValueRollback<bool> guard(finishing, true);
            QEventLoop loop;
            QScopedValueRollback<QEventLoop *> loopGuard(finishLoop, &loop);
            QObject::connect(job, &QFutureWatcherBase::finished, &loop, &QEventLoop::quit);
            QObject::connect(job, &QObject::destroyed, &loop, &QEventLoop::quit);
            if (!job->isFinished())
                loop.exec(QEventLoop::ExcludeUserInputEvents);
        }
        if (!job->isFinished())
            job->waitForFinished();
    }
    if (pending != job) {
        if (std::exchange(accessPending, false) && !quitting && !finishing)
            refreshAccess();
        return;
    }
    pending = nullptr;
    if (finishLoop)
        finishLoop->quit();
    const auto result = job->result();
    job->deleteLater();
    if (!result.time) {
        written.clear();
        report(UiText::tr("Save failed. Layout changes may be lost."));
    } else {
        lastSaved = result.time;
        outputFailed = result.outputFailed;
        report();
    }
    if (std::exchange(accessPending, false) && !quitting && !finishing)
        refreshAccess();
}

inline bool Workspace::checkpoint(bool final) {
    if (!store || paused || !enabled())
        return true;
    if (finishing && !final) {
        changed();
        return true;
    }
    if (pending) {
        if (!final) {
            changed();
            return true;
        }
        finishWrite();
    }
    const auto data = QJsonDocument(capture()).toJson(QJsonDocument::Compact);
    const bool layoutChanged = final || written != data;
    const bool discard = final && mode() == 1;
    const bool flush = (std::exchange(outputDue, false) || final) && outputEnabled() && !discard &&
                       accounts.vault->unlocked();
    if (!layoutChanged && !flush) {
        report();
        return true;
    }
    std::optional<rust::Box<OutputJob>> batch;
    if (flush) {
        batch.emplace(accounts.vault->output_job());
        for (auto w : opened)
            for (auto p : w->pages)
                if (p->recoverable)
                    (*batch)->collect_output(rs(p->outputId), *p->core);
    }
    written = data;
    auto save = [storage = store->operator->(), data, final, discard, layoutChanged,
                 batch = std::move(batch), result = Saved{lastSaved, outputFailed}]() mutable -> Saved {
        try {
            if (discard) {
                storage->clear_workspace();
                return {QDateTime::currentSecsSinceEpoch(), false};
            }
            if (layoutChanged)
                result.time = storage->save_workspace(rs(QString::fromUtf8(data)), final);
        } catch (const std::exception &) {
            return {};
        }
        if (batch) {
            try {
                storage->save_outputs(std::move(*batch));
                result.outputFailed = false;
            } catch (const std::exception &) {
                result.outputFailed = true;
            }
        }
        return result;
    };
    pending = new QFutureWatcher<Saved>(&changes);
    QObject::connect(pending, &QFutureWatcherBase::finished, &changes, [this, job = pending] {
        if (job == pending && !finishing)
            finishWrite();
    });
    pending->setFuture(runAsync(std::move(save)));
    if (final) {
        finishWrite();
        if (written.isEmpty() || outputFailed) {
            QMessageBox::warning(
                nullptr, UiText::tr("Workspace recovery"),
                (written.isEmpty() ? UiText::tr("Save failed. Layout changes may be lost.")
                                   : UiText::tr("Recent output could not be saved.")) +
                    "\n" +
                    (lastSaved ? UiText::tr("Workspace saved %1")
                                     .arg(QDateTime::fromSecsSinceEpoch(lastSaved).toString())
                               : UiText::tr("No successful save.")));
            return false;
        }
    }
    return true;
}

inline void Workspace::initialize() {
    changes.setSingleShot(true);
    QObject::connect(&outputs, &QTimer::timeout, &outputs, [this] {
        if (!quitting) {
            outputDue = true;
            checkpoint(false);
        }
    });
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
        scheduleOutputs();
        checkpoint(false);
    } catch (const std::exception &) {
        report(UiText::tr("Recovery unavailable. Check the files or another running instance."));
    }
}

inline void Workspace::reconfigure(bool wasEnabled, bool hadOutput) {
    if (!config["record_history"].toBool(true))
        for (auto w : opened)
            for (auto p : w->pages)
                p->recoverable = false;
    if (enabled() == wasEnabled && hadOutput == outputEnabled()) {
        if (outputEnabled())
            refreshAccess();
        return;
    }
    finishWrite();
    outputFailed = false;
    if (hadOutput || outputEnabled())
        refreshAccess();
    scheduleOutputs();
    try {
        if (!enabled() && !wasEnabled)
            return;
        if (!store)
            store.emplace(open_recovery(rs(root)));
        if (enabled() && wasEnabled) {
            if (!outputEnabled())
                (*store)->clear_outputs();
            changed();
            return;
        }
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
            scheduleOutputs();
            changed();
        }
    } catch (const std::exception &) {
        paused = true;
        report(UiText::tr("Recovery unavailable. Check the files or another running instance."));
    }
}
