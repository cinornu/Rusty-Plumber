#if !defined(RP_SELF_TEST) && defined(__GNUC__) && !defined(__clang__)
// Keep the GCC warning enabled for handwritten code; build.rs suppresses CXX's false positive.
#pragma GCC diagnostic warning "-Wmaybe-uninitialized"
#endif

#include "page.h"
#include "art.h"
#include "layout.h"
#include "split.h"
#include "tutorial.h"
#include "theme.h"
#include "search.h"
#include "hostkeys.h"
#include "workspace.h"
#include "ai.h"
#include "update.h"
#include <QScopeGuard>
#include <atomic>
#include <mutex>
#include <cstdio>
#include <optional>
#include <tuple>

#if defined(Q_OS_WIN) && defined(QT_STATIC)
#include <QtPlugin>
Q_IMPORT_PLUGIN(QWindowsIntegrationPlugin)
Q_IMPORT_PLUGIN(QOffscreenIntegrationPlugin)
Q_IMPORT_PLUGIN(QJpegPlugin)
#endif

namespace {
std::mutex wakeLock;
QSet<QObject *> windows;
QHash<QObject *, bool> queued;
const auto activity = static_cast<QEvent::Type>(QEvent::User + 12);
} // namespace
void wake() {
    const bool screenOnly = take_screen_wake();
    std::lock_guard guard(wakeLock);
    for (auto window : windows) {
        auto pending = queued.find(window);
        if (pending == queued.end()) {
            queued.insert(window, screenOnly);
            QCoreApplication::postEvent(window, new QEvent(activity));
        } else if (!screenOnly) {
            *pending = false;
        }
    }
}
struct ExitSummary {
    int active = 0;
    int transfers = 0;
    void count(Phase phase, bool transferring) {
        switch (phase) {
        case Phase::Online:
            if (transferring)
                ++transfers;
            ++active;
            break;
        case Phase::Connecting:
        case Phase::Login:
        case Phase::HostKey:
            ++active;
            break;
        default:
            break;
        }
    }
    QString question() const {
        if (!active)
            return UiText::tr("Discard unsaved output and close this window?");
        if (active == 1)
            return UiText::tr("There is currently 1 active session. Exit?");
        return UiText::tr("There are currently %1 active sessions. Exit?").arg(active);
    }
};

class Window final : public QMainWindow {
    friend struct Workspace;
    Workspace &desk;
    quint64 seen = 0, settings = 0;
    FrameGate frames;
    QTimer frameTimer, statusTimer;
    QElapsedTimer lastFullSync, vaultCheckTimer;
    bool cachedHasVault = false, forceVaultCheck = true;
    std::optional<bool> statsBorder;
    std::optional<std::tuple<bool, bool, QString>> vaultDisplay;
    bool switching = false;
    static qint64 nowNs() {
        return std::chrono::duration_cast<std::chrono::nanoseconds>(
                   std::chrono::steady_clock::now().time_since_epoch())
            .count();
    }
    void scheduleFrame() {
        if (frameTimer.isActive() || isMinimized())
            return;
        frames.visible = frames.dirty = true;
        const auto wait = frames.waitNs(nowNs());
        frameTimer.start(int((wait + 999999) / 1000000));
    }
    void dispatchFrames() {
        frames.visible = isVisible() && !isMinimized();
        if (!frames.visible)
            return;
        if (!frames.take(nowNs())) {
            if (frames.dirty)
                scheduleFrame();
            return;
        }
        for (auto p : pages)
            p->term->flushFrame();
    }
    void refreshVisible() {
        frameTimer.stop();
        for (auto p : pages)
            if (p->term->isVisible())
                p->term->dirty();
    }
    QList<Page *> pages;
    Layout ui;
    QOpenGLWidget *gpuWindowSurface = nullptr;
    Captions captions;
    QString language;
    bool floating = false;
    QPointer<Window> origin;
    QByteArray mainGeometry;
    QAction *reconnect, *stop, *save, *previous, *favorite, *search, *splitAction,
        *securityMenuAction, *settingsMenuAction, *updateAction = nullptr;
    QPointer<QSplitter> emptySplitGroup;
    QPointer<SplitPicker> splitPicker;
    QPointer<TutorialOverlay> tutorial;
    QLabel *stats, *status, *recoveryStatus, *logStatus, *rainbowStatus;
    QFrame *vaultSeparator, *vaultRightSeparator;
    QToolButton *vaultStatus, *aiStatus, *updateStatus;
    QTimer logFlushTimer;
    QPushButton *prompt;
    WelcomeArt *artwork;
    QScrollArea *artView;
    QWidget *lockedView;
    QPointer<Page> beforeLock;
    bool hiddenForLock = false;
    bool hasHomeTab() const {
        return ui.tabs->count() > 0 && ui.tabs->tabData(0).toString() == "home";
    }
    int homeOffset() const { return hasHomeTab() ? 1 : 0; }
    int pageIndexForTab(int tab) const {
        const int index = tab - homeOffset();
        return index >= 0 && index < pages.size() ? index : -1;
    }
    int tabIndexForPage(int index) const {
        return index >= 0 && index < pages.size() ? index + homeOffset() : -1;
    }
    int tabIndexForPage(const Page *p) const { return tabIndexForPage(pages.indexOf(p)); }
    int lockedGroupTab() const { return homeOffset() + pages.size(); }
    bool onHomeTab() const { return hasHomeTab() && ui.tabs->currentIndex() == 0; }
    bool onLockedGroup() const {
        const int idx = ui.tabs->currentIndex();
        return idx >= 0 && idx == lockedGroupTab() && ui.tabs->tabData(idx).toString() == "locked";
    }
    Page *pageAtTab(int tab) const {
        const int index = pageIndexForTab(tab);
        return index >= 0 ? pages.at(index) : nullptr;
    }
    Page *current() const {
        auto page = pageAtTab(ui.tabs->currentIndex());
        return page && !page->locked ? page : nullptr;
    }
    void syncHomeTab() {
        QSignalBlocker guard(ui.tabs);
        const int prev = ui.tabs->currentIndex();
        if (!floating && !hasHomeTab()) {
            ui.tabs->insertTab(0, toolIcon(Tool::Home), UiText::tr("Home"));
            for (auto side : {QTabBar::LeftSide, QTabBar::RightSide})
                ui.tabs->setTabButton(0, side, nullptr);
            ui.tabs->setTabData(0, QStringLiteral("home"));
            ui.tabs->setTabToolTip(0, UiText::tr("Double-click Home to toggle RAINBOW MODE"));
            ui.tabs->setCurrentIndex(prev >= 0 ? prev + 1 : 0);
        } else if (floating && hasHomeTab()) {
            ui.tabs->removeTab(0);
            if (prev > 0)
                ui.tabs->setCurrentIndex(prev - 1);
            else if (ui.tabs->count() > 0)
                ui.tabs->setCurrentIndex(0);
        }
    }
    QAction *action(const char *text, Tool icon, std::function<void()> handler) {
        auto a = captions.bind(new QAction(toolIcon(icon), {}, this), text);
        connect(a, &QAction::triggered, this, handler);
        return a;
    }
    void begin(QString h = {}, int p = 22, EmptyPane *targetSlot = nullptr, bool sftp = true) {
        QPointer<EmptyPane> slot(targetSlot);
        DirectKeyAuth directKey;
        if (h.isEmpty()) {
            NewSessionDialog d(this);
            if (!d.exec())
                return;
            h = d.host();
            p = d.port();
            sftp = d.sftpEnabled();
            if (d.useSshKey())
                d.takeDirectKey(directKey);
        }
        if (!desk.confirmMemory(this, ui.pages->size()))
            return;
        auto page = new Page(desk.root, h, p, desk.config, sftp);
        if (directKey.active) {
            page->directKey.active = true;
            page->directKey.remember = directKey.remember;
            page->directKey.automatic = directKey.automatic;
            page->directKey.user = std::move(directKey.user);
            page->directKey.key = std::move(directKey.key);
            page->directKey.passphrase = std::move(directKey.passphrase);
            directKey.clear();
        }
        if (!page->start(false)) {
            delete page;
            QMessageBox::warning(this, UiText::tr("Cannot connect"),
                                 UiText::tr("Check the host. Enter IPv6 addresses without brackets."));
            return;
        }
        adopt(page);
        if (slot)
            placePageInEmptyPane(page, slot);
        wake();
    }
    void output(Page *page, QString message) {
        page->notice = message;
        if (current() == page)
            statusBar()->showMessage(message, 12000);
    }
    void setFloating(bool value) {
        if (value == floating)
            return;
        if (value)
            mainGeometry = saveGeometry();
        floating = value;
        syncHomeTab();
        desk.changed();
        ui.tools->setVisible(!value);
        menuBar()->setVisible(!value);
        ui.left->setVisible(!value);
        statusBar()->setVisible(!value);
        ui.dock->setVisible(value);
        if (!value) {
            origin.clear();
            restoreGeometry(mainGeometry);
        }
        auto page = current();
        setWindowTitle(value && page ? page->address() + " · Rusty Plumber" : "Rusty Plumber");
    }
    void adopt(Page *p) {
        QScopedValueRollback<bool> guardFocus(switching, true);
        p->term->scheduleFrame = [this] { scheduleFrame(); };
        p->term->activated = [this, p] {
            if (!switching && !ui.tabs->dragging && current() != p && p->isVisible() && p->group() &&
                p->group() == ui.pages->currentWidget())
                ui.tabs->setCurrentIndex(tabIndexForPage(p));
        };
        pages.append(p);
        p->term->setRainbowMode(desk.rainbow);
        ui.pages->addWidget(p);
        ui.files->addWidget(p->files);
        p->term->finishMove();
        p->command = [this, p](int key) {
            if (p != current() || p->term->phase != Phase::Closed || p->saving)
                return;
            if (key == Qt::Key_S)
                p->saveRecord();
            else if (key == Qt::Key_R)
                reconnectTab(p);
            else
                QTimer::singleShot(0, this, [this, page = QPointer<Page>(p), id = p->term->id] {
                    if (page && page == current() && page->term->phase == Phase::Closed &&
                        sameTarget(id, page->core->state().id))
                        closeTab(pages.indexOf(page), true);
                });
        };
        p->term->notice = [this, p](QString msg) { output(p, msg); };
        p->stopAiSharing = [this, p] {
            const auto st = p->core->state();
            if (st.id.session != 0)
                desk.ai->revoke_session(st.id);
            renderStatus();
            sync();
        };
        {
            QSignalBlocker guard(ui.tabs);
            const int tab = ui.tabs->insertTab(homeOffset() + pages.size() - 1, p->address());
            ui.tabs->setCurrentIndex(tab);
            ui.tabs->setTabData(tab, p->tabColor);
        }
        selectPage();
    }
    Page *take(int index) {
        QScopedValueRollback<bool> guardFocus(switching, true);
        auto p = pages.at(index);
        const int tab = tabIndexForPage(index);
        auto neighbor = leaveGroup(p);
        pages.removeAt(index);
        p->core->set_active(false);
        p->term->prepareMove();
        p->term->setInputTarget(false);
        p->term->scheduleFrame = {};
        p->term->activated = {};
        p->command = {};
        p->term->notice = {};
        {
            QSignalBlocker guard(ui.tabs);
            const bool wasCurrent = ui.tabs->currentIndex() == tab;
            ui.tabs->removeTab(tab);
            if (wasCurrent && neighbor && !neighbor->locked)
                ui.tabs->setCurrentIndex(tabIndexForPage(neighbor));
        }
        ui.pages->removeWidget(p);
        ui.files->removeWidget(p->files);
        p->files->setParent(p);
        p->files->hide();
        p->hide();
        selectPage();
        return p;
    }
    void previewTab(int index, bool active) {
        auto p = pages.value(index);
        if (!p || p->locked || p != current())
            return;
        if (p->group() && !collectEmptyPanes(p->group()).isEmpty())
            return;
        QScopedValueRollback<bool> guardFocus(switching, true);
        if (floating) {
            if (active)
                hide();
            else
                QTimer::singleShot(0, this, [this] {
                    if (floating && !isVisible() && current() && !ui.tabs->dragging) {
                        show();
                        current()->focusContent();
                    }
                });
            return;
        }
        p->setVisible(!active);
        p->files->setVisible(!active);
        if (!active) {
            p->term->dirty();
            p->focusContent();
        }
    }
    void returnTab(int index, Window *target) {
        auto p = pages.value(index);
        if (!p || p->locked || p->prompt || p->term->previewDialog)
            return;
        if (!target || target == this) {
            setFloating(false);
            selectPage();
            return;
        }
        if (&target->desk != &desk || !target->isVisible())
            return;
        target->setFloating(false);
        target->adopt(take(index));
        if (target->isMinimized())
            target->showNormal();
        target->raise();
        target->activateWindow();
        if (pages.isEmpty() && ui.tabs->count() <= homeOffset()) {
            desk.opened.removeOne(this);
            for (auto other : desk.opened)
                if (other->origin == this)
                    other->origin = target;
            desk.changed();
            hide();
            deleteLater();
        } else if (desk.outputEnabled() &&
                   std::any_of(pages.cbegin(), pages.cend(), [](Page *page) { return page->locked; })) {
            desk.refreshAccess();
        }
    }
    Window *detach(int index, QPoint point) {
        auto p = pages.value(index);
        if (!p || p->locked || p->prompt || p->term->previewDialog)
            return nullptr;
        auto size = p->size() + QSize(6, ui.tabs->height() + 12);
        auto other = this;
        if (!floating || ui.tabs->count() > homeOffset() + 1) {
            other = new Window(desk);
            other->origin = this;
            other->setAttribute(Qt::WA_DeleteOnClose);
            other->adopt(take(index));
        }
        other->setFloating(true);
        if (other->isMaximized() || other->isFullScreen())
            other->showNormal();
        other->resize(size);
        other->move(point - QPoint(100, 18));
        other->show();
        other->raise();
        other->activateWindow();
        other->selectPage();
        if (auto cur = other->current())
            cur->term->refreshMetrics();
        if (other != this && desk.outputEnabled() &&
            std::any_of(pages.cbegin(), pages.cend(), [](Page *page) { return page->locked; }))
            desk.refreshAccess();
        return other;
    }
    void updateLogTimer() {
        const bool need =
            desk.config["log_enabled"].toBool(false) && desk.config["log_flush_secs"].toInt(10) > 0;
        if (need && !logFlushTimer.isActive())
            logFlushTimer.start(5000);
        else if (!need && logFlushTimer.isActive())
            logFlushTimer.stop();
    }
    void warnLogFlushFailure(const QList<Page *> &targets) {
        QList<Page *> active;
        for (auto p : targets) {
            if (!p || p->locked)
                continue;
            p->core->start_finish_log();
            active.append(p);
        }
        QElapsedTimer budget;
        budget.start();
        QStringList failedSessions;
        for (auto p : active) {
            const qint64 elapsed = budget.elapsed();
            const quint32 waitMs = elapsed < 1500 ? quint32(1500 - elapsed) : 0;
            const bool ok = p->core->wait_finish_log(waitMs);
            const auto after = p->core->log_status();
            if (!ok || after.failed || after.dropped_bytes > 0) {
                auto line = p->address();
                if (after.dropped_bytes > 0)
                    line += " · " + UiText::tr("dropped %1").arg(capacity(after.dropped_bytes));
                if (!after.detail.empty())
                    line += " · " + qs(after.detail);
                failedSessions.append(line);
            }
        }
        if (!failedSessions.isEmpty()) {
            QMessageBox::warning(
                this, UiText::tr("Continuous logging"),
                UiText::tr("Some continuous log data could not be saved and may be lost:") + "\n" +
                    failedSessions.join("\n"));
        }
    }
    static QString closeQuestion(const Page *page) {
        return page->address() + "\n" + UiText::tr("Close the session without saving its log?");
    }
    void closeTab(int index, bool shortcut = false) {
        auto p = pages.value(index);
        if (!p || p->locked)
            return;
        if (p->saving) {
            output(p, UiText::tr("Wait for the log to finish saving before closing."));
            return;
        }
        if (!shortcut) {
            QMessageBox question(QMessageBox::Question, UiText::tr("Close session"), closeQuestion(p),
                                 QMessageBox::Yes | QMessageBox::No, this);
            question.setDefaultButton(QMessageBox::No);
            if (p->files->transferring)
                question.setInformativeText(UiText::tr("File transfers that will stop: %1").arg(1));
            if (question.exec() != QMessageBox::Yes || pages.value(index) != p || p->locked || p->saving)
                return;
        }
        const auto closingId = p->core->state().id;
        if (closingId.session != 0)
            desk.ai->invalidate_session(closingId);
        warnLogFlushFailure({p});
        delete take(index);
        if (desk.outputEnabled() &&
            std::any_of(pages.cbegin(), pages.cend(), [](Page *page) { return page->locked; }))
            desk.refreshAccess();
        if (pages.isEmpty() && floating) {
            if (shortcut && (!origin || !origin->isVisible()))
                setFloating(false);
            else
                close();
        }
    }
    void reconnectTab(Page *page) {
        if (page->locked || page->saving || page->prompt)
            return;
        const auto state = page->core->state();
        if (state.phase != Phase::Closed && state.phase != Phase::Idle) {
            const auto question = page->files->transferring
                                      ? UiText::tr("Stop the file transfer and reconnect?")
                                      : UiText::tr("Disconnect the current session and reconnect?");
            if (QMessageBox::question(this, UiText::tr("Reconnect"), page->address() + "\n" + question,
                                      QMessageBox::Yes | QMessageBox::No,
                                      QMessageBox::No) != QMessageBox::Yes ||
                !pages.contains(page) || page->locked || page->saving ||
                !sameTarget(state.id, page->core->state().id))
                return;
            page->core->stop(state.id);
        }
        if (state.id.session != 0)
            desk.ai->invalidate_session(state.id);
        if (state.phase != Phase::Idle)
            warnLogFlushFailure({page});
        if (!page->start(state.phase != Phase::Idle))
            output(page, UiText::tr("Cannot connect"));
        sync();
    }
    void focusPage(Page *p) {
        if (p == current())
            selectPage();
        else
            ui.tabs->setCurrentIndex(tabIndexForPage(p));
    }
    QSplitter *makePaneSplitter(Qt::Orientation direction) {
        auto group = new QSplitter(direction);
        group->setObjectName("panes");
        connect(group, &QSplitter::splitterMoved, this, [this] { desk.changed(); });
        group->setHandleWidth(1);
        group->setChildrenCollapsible(false);
        return group;
    }
    static QList<Page *> collectSplitPages(QSplitter *root) {
        QList<Page *> list;
        if (!root)
            return list;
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
    }
    static QList<EmptyPane *> collectEmptyPanes(QSplitter *root) {
        QList<EmptyPane *> list;
        if (!root)
            return list;
        auto walk = [&](auto &&self, QSplitter *s) -> void {
            for (int i = 0; i < s->count(); ++i) {
                QWidget *w = s->widget(i);
                if (auto *e = dynamic_cast<EmptyPane *>(w))
                    list.append(e);
                else if (auto *sub = qobject_cast<QSplitter *>(w);
                         sub && sub->objectName() == "panes")
                    self(self, sub);
            }
        };
        walk(walk, root);
        return list;
    }
    static int countSplitLeaves(QSplitter *root) {
        if (!root)
            return 0;
        int total = 0;
        for (int i = 0; i < root->count(); ++i) {
            QWidget *w = root->widget(i);
            if (auto *sub = qobject_cast<QSplitter *>(w); sub && sub->objectName() == "panes")
                total += countSplitLeaves(sub);
            else
                ++total;
        }
        return total;
    }
    static QSplitter *rootSplitGroup(QWidget *w) {
        QSplitter *top = nullptr;
        for (QWidget *cur = w ? w->parentWidget() : nullptr; cur; cur = cur->parentWidget()) {
            if (auto *s = qobject_cast<QSplitter *>(cur); s && s->objectName() == "panes")
                top = s;
            else
                break;
        }
        return top;
    }
    QSplitter *currentSplitGroup() const {
        if (auto p = current(); p && p->group())
            return p->group();
        if (auto *s = qobject_cast<QSplitter *>(ui.pages->currentWidget());
            s && s->objectName() == "panes")
            return s;
        return nullptr;
    }
    static SplitPreset detectSplitPreset(QSplitter *group) {
        if (!group)
            return SplitPreset::Single;
        auto isSub = [](QWidget *w) {
            auto *s = qobject_cast<QSplitter *>(w);
            return s && s->objectName() == "panes" ? s : nullptr;
        };
        if (group->orientation() == Qt::Horizontal && group->count() == 2) {
            if (!isSub(group->widget(0))) {
                if (auto *right = isSub(group->widget(1));
                    right && right->orientation() == Qt::Vertical && right->count() == 2 &&
                    !isSub(right->widget(0)) && !isSub(right->widget(1)))
                    return SplitPreset::LeftMainRight2;
                if (!isSub(group->widget(1)))
                    return SplitPreset::Horizontal2;
            }
        } else if (group->orientation() == Qt::Vertical && group->count() == 2) {
            auto *top = isSub(group->widget(0));
            auto *bot = isSub(group->widget(1));
            if (!top && !bot)
                return SplitPreset::Vertical2;
            if (!top && bot && bot->orientation() == Qt::Horizontal && bot->count() == 2 &&
                !isSub(bot->widget(0)) && !isSub(bot->widget(1)))
                return SplitPreset::TopMainBottom2;
            if (top && bot && top->orientation() == Qt::Horizontal &&
                bot->orientation() == Qt::Horizontal && top->count() == 2 && bot->count() == 2)
                return SplitPreset::Grid2x2;
        } else if (group->orientation() == Qt::Horizontal && group->count() == 3 &&
                   !isSub(group->widget(0)) && !isSub(group->widget(1)) && !isSub(group->widget(2))) {
            return SplitPreset::Horizontal3;
        }
        return group->orientation() == Qt::Vertical ? SplitPreset::Vertical2
                                                    : SplitPreset::Horizontal2;
    }
    EmptyPane *makeEmptyPane() {
        auto *slot = new EmptyPane;
        slot->closeRequested = [this](EmptyPane *s) { removeEmptyPane(s); };
        slot->connectRequested = [this](EmptyPane *s) { begin({}, 22, s); };
        return slot;
    }
    void pruneSplitTree(QSplitter *root) {
        if (!root)
            return;
        auto pruneChildren = [](auto &&self, QSplitter *parent) -> void {
            for (int i = parent->count() - 1; i >= 0; --i) {
                auto *sub = qobject_cast<QSplitter *>(parent->widget(i));
                if (!sub || sub->objectName() != "panes")
                    continue;
                self(self, sub);
                if (sub->count() == 0) {
                    sub->setParent(nullptr);
                    delete sub;
                } else if (sub->count() == 1) {
                    const auto sizes = parent->sizes();
                    QWidget *only = sub->widget(0);
                    only->setParent(nullptr);
                    sub->setParent(nullptr);
                    parent->insertWidget(i, only);
                    only->show();
                    delete sub;
                    parent->setSizes(sizes);
                }
            }
        };
        pruneChildren(pruneChildren, root);
        const auto realPages = collectSplitPages(root);
        const int leaves = countSplitLeaves(root);
        if (leaves <= 1) {
            for (auto *p : realPages) {
                ui.pages->addWidget(p);
                p->showHeading({}, false);
            }
            if (emptySplitGroup == root)
                emptySplitGroup.clear();
            ui.pages->removeWidget(root);
            delete root;
        } else if (realPages.isEmpty()) {
            emptySplitGroup = root;
        }
    }
    void splitPage(Page *page, Page *other, Qt::Orientation direction) {
        if (!pages.contains(page) || !pages.contains(other) || page->locked || other->locked ||
            page == other || other->group() || page->prompt || other->prompt ||
            page->term->previewDialog || other->term->previewDialog)
            return;
        QScopedValueRollback<bool> guardFocus(switching, true);
        auto group = page->group();
        if (!group) {
            group = makePaneSplitter(direction);
            ui.pages->addWidget(group);
            ui.pages->removeWidget(page);
            group->addWidget(page);
            page->show();
        }
        ui.pages->removeWidget(other);
        group->addWidget(other);
        other->show();
        group->setSizes(QList<int>(group->count(), 1000));
        focusPage(page);
    }
    Page *leaveGroup(Page *page) {
        auto root = page->group();
        if (!root)
            return nullptr;
        Page *neighbor = nullptr;
        for (auto *cand : collectSplitPages(root))
            if (cand != page) {
                neighbor = cand;
                break;
            }
        ui.pages->addWidget(page);
        page->showHeading({}, false);
        pruneSplitTree(root);
        return neighbor;
    }
    void placePageInEmptyPane(Page *page, EmptyPane *slot) {
        if (!page || !slot || !pages.contains(page) || page->locked || page->prompt ||
            page->term->previewDialog)
            return;
        auto *parentSplit = qobject_cast<QSplitter *>(slot->parentWidget());
        auto *rootGroup = rootSplitGroup(slot);
        if (!parentSplit || !rootGroup)
            return;
        QScopedValueRollback<bool> guardFocus(switching, true);
        if (auto *oldGroup = page->group()) {
            if (oldGroup == rootGroup) {
                if (auto *oldParent = qobject_cast<QSplitter *>(page->parentWidget())) {
                    const int oldIdx = oldParent->indexOf(page);
                    const auto oldParentSizes = oldParent->sizes();
                    auto *replacement = makeEmptyPane();
                    oldParent->replaceWidget(oldIdx, replacement);
                    replacement->show();
                    oldParent->setSizes(oldParentSizes);
                }
            } else {
                leaveGroup(page);
            }
        }
        const int idx = parentSplit->indexOf(slot);
        if (idx < 0)
            return;
        const auto oldSizes = parentSplit->sizes();
        ui.pages->removeWidget(page);
        parentSplit->replaceWidget(idx, page);
        slot->hide();
        slot->deleteLater();
        page->show();
        parentSplit->setSizes(oldSizes);
        if (emptySplitGroup == rootGroup)
            emptySplitGroup.clear();
        focusPage(page);
        desk.changed();
    }
    void assignTabToEmptyPane(Window *sourceWindow, int sourcePageIndex, EmptyPane *slot) {
        if (!sourceWindow || !slot || &sourceWindow->desk != &desk)
            return;
        auto *p = sourceWindow->pages.value(sourcePageIndex);
        if (!p || p->locked || p->prompt || p->term->previewDialog)
            return;
        if (sourceWindow == this) {
            placePageInEmptyPane(p, slot);
            return;
        }
        QPointer<EmptyPane> slotGuard(slot);
        Page *moved = sourceWindow->take(sourcePageIndex);
        if (sourceWindow->pages.isEmpty() && sourceWindow->ui.tabs->count() <= sourceWindow->homeOffset()) {
            desk.opened.removeOne(sourceWindow);
            for (auto other : desk.opened)
                if (other->origin == sourceWindow)
                    other->origin = this;
            desk.changed();
            sourceWindow->hide();
            sourceWindow->deleteLater();
        } else if (desk.outputEnabled() &&
                   std::any_of(sourceWindow->pages.cbegin(), sourceWindow->pages.cend(),
                               [](Page *page) { return page->locked; })) {
            desk.refreshAccess();
        }
        setFloating(false);
        adopt(moved);
        if (slotGuard)
            placePageInEmptyPane(moved, slotGuard);
        if (isMinimized())
            showNormal();
        raise();
        activateWindow();
    }
    void removeEmptyPane(EmptyPane *slot) {
        auto *root = rootSplitGroup(slot);
        if (!root)
            return;
        QScopedValueRollback<bool> guardFocus(switching, true);
        slot->setParent(nullptr);
        slot->hide();
        slot->deleteLater();
        pruneSplitTree(root);
        selectPage();
    }
    void applySplitPreset(SplitPreset preset) {
        auto *activeGroup = currentSplitGroup();
        QScopedValueRollback<bool> guardFocus(switching, true);
        if (preset == SplitPreset::Single) {
            if (!activeGroup)
                return;
            Page *focusTarget = current();
            const auto existing = collectSplitPages(activeGroup);
            if (!focusTarget && !existing.isEmpty())
                focusTarget = existing.first();
            for (auto *p : existing) {
                ui.pages->addWidget(p);
                p->showHeading({}, false);
            }
            if (emptySplitGroup == activeGroup)
                emptySplitGroup.clear();
            ui.pages->removeWidget(activeGroup);
            delete activeGroup;
            if (focusTarget)
                focusPage(focusTarget);
            else
                selectPage();
            return;
        }
        QList<Page *> existing;
        Page *focusTarget = current();
        if (activeGroup) {
            existing = collectSplitPages(activeGroup);
            for (auto *p : existing) {
                ui.pages->addWidget(p);
                p->showHeading({}, false);
            }
            if (emptySplitGroup == activeGroup)
                emptySplitGroup.clear();
            ui.pages->removeWidget(activeGroup);
            delete activeGroup;
        } else if (focusTarget && !focusTarget->locked && !focusTarget->prompt &&
                   !focusTarget->term->previewDialog) {
            existing.append(focusTarget);
        }
        if (emptySplitGroup) {
            ui.pages->removeWidget(emptySplitGroup);
            delete emptySplitGroup;
            emptySplitGroup.clear();
        }
        int nextIdx = 0;
        auto takeSlot = [&]() -> QWidget * {
            while (nextIdx < existing.size()) {
                Page *p = existing.at(nextIdx++);
                if (!p || p->locked || p->prompt || p->term->previewDialog)
                    continue;
                ui.pages->removeWidget(p);
                p->show();
                return p;
            }
            return makeEmptyPane();
        };
        QSplitter *root = nullptr;
        switch (preset) {
        case SplitPreset::Horizontal2:
            root = makePaneSplitter(Qt::Horizontal);
            root->addWidget(takeSlot());
            root->addWidget(takeSlot());
            root->setSizes({1000, 1000});
            break;
        case SplitPreset::Vertical2:
            root = makePaneSplitter(Qt::Vertical);
            root->addWidget(takeSlot());
            root->addWidget(takeSlot());
            root->setSizes({1000, 1000});
            break;
        case SplitPreset::Horizontal3:
            root = makePaneSplitter(Qt::Horizontal);
            root->addWidget(takeSlot());
            root->addWidget(takeSlot());
            root->addWidget(takeSlot());
            root->setSizes({1000, 1000, 1000});
            break;
        case SplitPreset::LeftMainRight2: {
            root = makePaneSplitter(Qt::Horizontal);
            root->addWidget(takeSlot());
            auto *right = makePaneSplitter(Qt::Vertical);
            right->addWidget(takeSlot());
            right->addWidget(takeSlot());
            right->setSizes({1000, 1000});
            root->addWidget(right);
            root->setSizes({1000, 1000});
            break;
        }
        case SplitPreset::TopMainBottom2: {
            root = makePaneSplitter(Qt::Vertical);
            root->addWidget(takeSlot());
            auto *bottom = makePaneSplitter(Qt::Horizontal);
            bottom->addWidget(takeSlot());
            bottom->addWidget(takeSlot());
            bottom->setSizes({1000, 1000});
            root->addWidget(bottom);
            root->setSizes({1000, 1000});
            break;
        }
        case SplitPreset::Grid2x2: {
            root = makePaneSplitter(Qt::Vertical);
            auto *top = makePaneSplitter(Qt::Horizontal);
            top->addWidget(takeSlot());
            top->addWidget(takeSlot());
            top->setSizes({1000, 1000});
            auto *bot = makePaneSplitter(Qt::Horizontal);
            bot->addWidget(takeSlot());
            bot->addWidget(takeSlot());
            bot->setSizes({1000, 1000});
            root->addWidget(top);
            root->addWidget(bot);
            root->setSizes({1000, 1000});
            break;
        }
        case SplitPreset::Single:
            return;
        }
        ui.pages->addWidget(root);
        const auto placed = collectSplitPages(root);
        if (placed.isEmpty()) {
            emptySplitGroup = root;
            ui.pages->setCurrentWidget(root);
            selectPage();
        } else {
            Page *target = (focusTarget && placed.contains(focusTarget)) ? focusTarget : placed.first();
            focusPage(target);
        }
    }
    void showSplitPicker() {
        if (!splitPicker) {
            splitPicker = new SplitPicker(this);
            splitPicker->chosen = [this](SplitPreset preset) {
                applySplitPreset(preset);
                activateWindow();
                if (auto p = current())
                    p->focusContent();
            };
        }
        if (splitPicker->isVisible()) {
            splitPicker->hide();
            return;
        }
        QWidget *anchor = splitAction ? ui.tools->widgetForAction(splitAction) : nullptr;
        splitPicker->showBelow(anchor, detectSplitPreset(currentSplitGroup()));
    }
    void populateTabMenu(QMenu &menu, Page *page) {
        const auto id = page->core->state().id;
        auto valid = [this, target = QPointer<Page>(page), id] {
            return target && !target->locked && pages.contains(target) &&
                   sameTarget(id, target->core->state().id);
        };
        menu.addAction(UiText::tr("Close session"), this,
                       [this, page, valid] {
                           if (valid())
                               closeTab(pages.indexOf(page));
                       })
            ->setEnabled(!page->saving);
        menu.addAction(UiText::tr("Reconnect"), this,
                       [this, page, valid] {
                           if (valid())
                               reconnectTab(page);
                       })
            ->setEnabled(!page->saving && !page->prompt);
        menu.addAction(UiText::tr("Check connection"), this, [=] {
            if (valid())
                page->inspect(false);
        });
        if (desk.config["log_enabled"].toBool(false)) {
            const auto logSt = page->core->log_status();
            menu.addAction(logSt.paused ? UiText::tr("Resume continuous log")
                                        : UiText::tr("Pause continuous log"),
                           this, [this, page, valid, nextPaused = !logSt.paused] {
                               if (valid()) {
                                   page->core->set_log_paused(nextPaused);
                                   renderStatus();
                               }
                           });
        }
        menu.addSeparator();
        menu.addAction(UiText::tr("Duplicate tab"), this, [this, page, valid] {
            if (valid())
                begin(page->host, page->port, nullptr, page->sftpEnabled);
        });
        auto colors = menu.addMenu(UiText::tr("Tab color"));
        fillTabColors(colors, page->tabColor, [this, page, valid](QColor color) {
            if (!valid())
                return;
            page->tabColor = color;
            desk.changed();
            const int tab = tabIndexForPage(page);
            ui.tabs->setTabData(tab, color);
            ui.tabs->update(ui.tabs->tabRect(tab));
        });
        menu.addSeparator();
        menu.addAction(UiText::tr("Session information"), this, [=] {
            if (valid())
                page->inspect(true);
        });
    }
    void selectPage() {
        desk.changed();
        auto p = current();
        QScopedValueRollback<bool> guardFocus(switching, true);
        for (auto other : pages)
            other->term->setInputTarget(other == p);
        QWidget *view = p ? static_cast<QWidget *>(p)
                          : (emptySplitGroup ? static_cast<QWidget *>(emptySplitGroup.data())
                                             : ui.pages->widget(0));
        if (onLockedGroup())
            view = lockedView;
        if (p && p->group())
            view = p->group();
        ui.pages->setCurrentWidget(view);
        ui.files->setCurrentWidget(p ? static_cast<QWidget *>(p->files) : ui.files->widget(0));
        if (p) {
            p->files->show();
            p->show();
            p->focusContent();
            p->term->dirty();
        }
        statusBar()->clearMessage();
        if (p && !p->notice.isEmpty())
            statusBar()->showMessage(p->notice, 12000);
        sync();
    }
    template <typename Widget>
    static void setStatusWidget(Widget *widget, const QString &text, const QString &tip,
                                bool visible = true) {
        if (widget->text() != text)
            widget->setText(text);
        if (widget->toolTip() != tip)
            widget->setToolTip(tip);
        if (widget->isHidden() == visible)
            widget->setVisible(visible);
    }
    bool hasVaultNow() {
        if (forceVaultCheck || qApp->property("selfTest").toBool() ||
            !vaultCheckTimer.isValid() || vaultCheckTimer.elapsed() >= 2000) {
            cachedHasVault = desk.accounts.vault->initialized();
            vaultCheckTimer.start();
            forceVaultCheck = false;
        }
        return cachedHasVault;
    }
    void renderStatus() {
        auto p = current();
        auto phase = p ? p->term->phase : Phase::Idle;
        bool online = phase == Phase::Online, closed = phase == Phase::Closed;
        for (auto other : pages)
            other->core->set_active(other == p && online && isActiveWindow() && !isMinimized());
        reconnect->setEnabled(p && closed && !p->saving);
        const bool readable = p && (online || closed) && !p->reading &&
                              (!p->recovered || !p->recovered->document()->isEmpty());
        save->setEnabled(readable && !p->saving);
        search->setEnabled(readable);
        previous->setEnabled(p && (online || closed) && p->term->id.attempt > 1);
        stop->setEnabled(phase != Phase::Idle && !closed);
        favorite->setEnabled(online || closed);
        if (splitAction) {
            const bool isSplit = currentSplitGroup() != nullptr;
            splitAction->setText(isSplit ? UiText::tr("Unsplit") : UiText::tr("Split view"));
        }
        setStatusWidget(status,
                        p ? status->fontMetrics().elidedText(p->address(), Qt::ElideMiddle, 175) +
                                " · " + p->label
                          : UiText::tr("Idle"),
                        p ? p->address() + "\n" + p->term->diagnostics() +
                                (p->notice.isEmpty() ? QString() : "\n" + p->notice)
                          : QString());
        QString summary, logLabel, logTip;
        if (online) {
            const auto data = p->core->system();
            const auto users = data.users.empty() ? QString("—") : qs(data.users);
            summary = UiText::tr("CPU %1   Memory %2   Users %3")
                          .arg(data.cpu.empty() ? QString("—") : qs(data.cpu),
                               data.memory.empty() ? QString("—") : qs(data.memory), users);
            if (data.failed)
                summary += UiText::tr("  (unavailable)");
        }
        setStatusWidget(stats, summary, online ? p->address() : QString(), online);
        bool showLog = false;
        if (p) {
            const auto st = p->core->log_status();
            showLog = st.failed || st.paused || st.active;
            if (st.failed) {
                logLabel = UiText::tr("Log failed (dropped %1)").arg(capacity(st.dropped_bytes));
                logTip = QStringList{qs(st.detail), qs(st.path)}.join("\n").trimmed();
            } else if (st.paused) {
                logLabel = UiText::tr("Log paused");
                logTip = qs(st.path);
            } else if (st.active) {
                logLabel = UiText::tr("Logging · RAM %1 / Disk %2")
                               .arg(capacity(st.buffered_bytes), capacity(st.written_bytes));
                if (st.dropped_bytes > 0)
                    logLabel += " · " + UiText::tr("dropped %1").arg(capacity(st.dropped_bytes));
                logTip = st.path.empty() ? UiText::tr("Waiting for first flush") : qs(st.path);
            }
        }
        setStatusWidget(logStatus, logLabel, logTip, showLog);
        const bool hasVault = hasVaultNow();
        const bool vaultLocked = hasVault && !desk.accounts.vault->unlocked();
        const bool border = online && !hasVault;
        if (statsBorder != border) {
            statsBorder = border;
            stats->setStyleSheet(border ? QStringLiteral("border: none; border-right: 1px solid #33475c;")
                                        : QStringLiteral("border: none;"));
        }
        const auto presentation = std::tuple(hasVault, vaultLocked, language);
        if (vaultDisplay != presentation) {
            vaultDisplay = presentation;
            vaultSeparator->setVisible(hasVault);
            vaultStatus->setVisible(hasVault);
            vaultRightSeparator->setVisible(hasVault);
            if (hasVault) {
                const auto label = vaultLocked ? UiText::tr("Locked · Unlock")
                                               : UiText::tr("Unlocked · Lock");
                vaultStatus->setIcon(toolIcon(vaultLocked ? Tool::Lock : Tool::Unlock));
                vaultStatus->setText(label);
                vaultStatus->setAccessibleName(label);
                vaultStatus->setToolTip(vaultLocked
                    ? UiText::tr("Master password is locked. Click to unlock saved accounts, restored output, "
                                 "and AI sharing.")
                    : UiText::tr("Master password is unlocked. Click to lock saved accounts, restored output, "
                                 "and AI sharing immediately."));
            }
        }
        const auto ai = desk.ai->status();
        const bool aiWanted = desk.config["ai_api_enabled"].toBool(false);
        const bool showAi = ai.enabled || (ai.failed && aiWanted);
        QString aiText, aiTip;
        if (showAi) {
            if (ai.failed)
                aiText = UiText::tr("AI API error");
            else if (ai.locked)
                aiText = UiText::tr("AI API locked");
            else if (ai.pending_count > 0)
                aiText = UiText::tr("AI request pending (%1)").arg(ai.pending_count);
            else if (ai.active_grants > 0)
                aiText = UiText::tr("AI sharing active (%1)").arg(ai.active_grants);
            else
                aiText = UiText::tr("AI API ready");
            aiTip = qs(ai.endpoint);
            if (!ai.detail.empty())
                aiTip += QStringLiteral("\n") + qs(ai.detail);
        }
        setStatusWidget(aiStatus, aiText, aiTip.trimmed(), showAi);
        const auto upd = desk.updater->status();
        setStatusWidget(updateStatus, {}, {}, false);
        if (updateAction) {
            const bool showUpdate =
                shouldShowUpdateAction(floating, upd.state, upd.can_self_install);
            updateAction->setVisible(showUpdate);
            if (showUpdate) {
                const QString ver = qs(upd.available_version);
                const QString tip =
                    upd.state == 4 ? UiText::tr("Downloading...")
                    : upd.state == 5
                        ? UiText::tr("Ready to apply on exit: v%1").arg(ver)
                        : UiText::tr("Update available: v%1").arg(ver);
                updateAction->setToolTip(tip);
            }
        }
        updateAiSharingUi();
    }
    void updateAiSharingUi() {
        for (int i = 0; i < pages.size(); ++i) {
            auto p = pages.at(i);
            const quint32 count =
                p->locked ? 0 : desk.ai->active_grants_for_session(p->core->state().id);
            p->setAiSharingCount(count);
        }
        for (int i = 0; i < pages.size(); ++i) {
            auto p = pages.at(i);
            const QString baseTitle = p->address() + " · " + p->label +
                                      (p->files->transferring ? " ↕" : "");
            const QString prefix = p->aiGrantCount > 0 ? QStringLiteral("[AI] ") : QString();
            const QString tabTitle = prefix + baseTitle;
            if (p->group()) {
                const QString paneTitle = QString("#%1  ").arg(i + 1) + prefix + baseTitle;
                p->showHeading(paneTitle, p == current());
            }
            const int tab = tabIndexForPage(i);
            if (tab >= 0 && tab < ui.tabs->count() && tabTitle != ui.tabs->tabText(tab))
                ui.tabs->setTabText(tab, tabTitle);
        }
    }
    void showSites(const Sites &data) {
        ui.history->clear();
        ui.favorites->clear();
        const auto terminal = toolIcon(Tool::Session);
        const auto star = toolIcon(Tool::Star);
        for (const auto &s : data.entries) {
            const auto host = qs(s.host);
            const auto alias = qs(s.alias);
            const auto label = (alias.isEmpty() ? QString() : alias + "\n") + siteAddress(host, s.port);
            auto add = [&](QListWidget *list, const QString &title) {
                auto item = new QListWidgetItem(s.favorite ? star : terminal, title, list);
                item->setToolTip(Qt::convertFromPlainText(title));
                item->setData(Qt::UserRole, host);
                item->setData(Qt::UserRole + 1, s.port);
                item->setData(Qt::UserRole + 2, s.favorite);
                item->setData(Qt::UserRole + 3, alias);
                item->setData(Qt::UserRole + 4, s.sftp);
            };
            if (s.seen)
                add(ui.history, label + QDateTime::fromSecsSinceEpoch(s.seen).toString(" MM-dd HH:mm"));
            if (s.favorite)
                add(ui.favorites, label);
        }
    }
    void updateBook() {
        auto data = desk.book->sites(seen);
        if (!data.version)
            return;
        seen = data.version;
        if (data.failed) {
            statusBar()->showMessage(
                UiText::tr(
                    "Cannot access connection history. Check the database and folder permissions."),
                10000);
            return;
        }
        showSites(data);
    }
    void hostKeys(const QString &host = {}, int port = 22) {
        HostKeyDialog dialog(this, desk.root, *desk.book, host, port);
        dialog.exec();
        wake();
    }
    bool changeSite(BookOp op, const QString &host, int port) {
        if (desk.book->change(op, rs(host), port, {}))
            return true;
        statusBar()->showMessage(UiText::tr("Could not update the list"), 6000);
        return false;
    }
    void editSite(const QString &host = {}, int port = 22, const QString &name = {}) {
        const bool adding = host.isEmpty();
        QDialog d(this);
        d.setWindowTitle(adding ? UiText::tr("New favorite") : UiText::tr("Edit alias"));
        QFormLayout form(&d);
        QLineEdit target(host), alias(name);
        QSpinBox number;
        target.setObjectName("favoriteHost");
        target.setMaxLength(253);
        target.setPlaceholderText("server.example.org");
        number.setRange(1, 65535);
        number.setValue(port);
        alias.setObjectName("siteAlias");
        alias.setMaxLength(64);
        if (adding) {
            form.addRow(UiText::tr("Host"), &target);
            form.addRow(UiText::tr("Port"), &number);
        } else {
            form.addRow(UiText::tr("Destination"), new QLabel(siteAddress(host, port)));
        }
        form.addRow(UiText::tr("Alias"), &alias);
        auto hint =
            new QLabel(UiText::tr("Aliases are stored in plain text. Do not enter credentials."));
        hint->setWordWrap(true);
        form.addRow(hint);
        buttons(d, form);
        while (d.exec()) {
            if (desk.book->change(adding ? BookOp::Favorite : BookOp::SetAlias,
                                  rs(target.text().trimmed()), number.value(), rs(alias.text()))) {
                if (adding)
                    ui.book->setCurrentIndex(1);
                return;
            }
            QMessageBox::warning(this, d.windowTitle(),
                                 UiText::tr("Check the host and alias, then try again."));
        }
    }
    void clearHistory() {
        if (QMessageBox::question(this, UiText::tr("Clear connection history"),
                                  UiText::tr("Clear all connection history? Only favorites will keep "
                                             "their aliases. Saved accounts and host keys will remain."),
                                  QMessageBox::Yes | QMessageBox::No,
                                  QMessageBox::No) == QMessageBox::Yes)
            changeSite(BookOp::ClearHistory, {}, 0);
    }
    void setupList(QListWidget *list) {
        connect(list, &QListWidget::itemActivated, this, [this](QListWidgetItem *item) {
            const QVariant sftpVar = item->data(Qt::UserRole + 4);
            const bool sftp = sftpVar.isValid() ? sftpVar.toBool() : true;
            begin(item->data(Qt::UserRole).toString(), item->data(Qt::UserRole + 1).toInt(),
                  nullptr, sftp);
        });
        connect(list, &QWidget::customContextMenuRequested, this, [this, list](QPoint pos) {
            auto item = list->itemAt(pos);
            QMenu menu;
            if (item) {
                const auto host = item->data(Qt::UserRole).toString();
                const auto port = item->data(Qt::UserRole + 1).toInt();
                const auto fav = item->data(Qt::UserRole + 2).toBool();
                const auto alias = item->data(Qt::UserRole + 3).toString();
                menu.addAction(UiText::tr("Edit alias"), this,
                               [this, host, port, alias] { editSite(host, port, alias); });
                menu.addAction(fav ? UiText::tr("Remove from favorites")
                                   : UiText::tr("Add to favorites"),
                               this, [this, host, port, fav] {
                                   changeSite(fav ? BookOp::Unfavorite : BookOp::Favorite, host, port);
                               });
                if (list == ui.history)
                    menu.addAction(UiText::tr("Remove from history"), this,
                                   [this, host, port] { changeSite(BookOp::Forget, host, port); });
                menu.addAction(UiText::tr("Host keys"), this,
                               [this, host, port] { hostKeys(host, port); });
                menu.addSeparator();
            }
            menu.addAction(UiText::tr("New favorite"), this, [this] { editSite(); });
            if (list == ui.history && list->count())
                menu.addAction(UiText::tr("Clear connection history"), this, &Window::clearHistory);
            menu.exec(list->viewport()->mapToGlobal(pos));
        });
    }
    void sync(bool screenOnlyWake = false) {
        const bool settingsChanged = settings != desk.settings;
        if (!screenOnlyWake || settingsChanged)
            updateBook();
        if (settingsChanged) {
            settings = desk.settings;
            forceVaultCheck = true;
            if (kWelcomeImageEnabled && desk.config["show_image"].toBool())
                artwork->apply({}, desk.config["welcome_image"].toString());
            else
                artwork->apply(desk.config["welcome_art"].toString());
            artwork->setVisible(!artwork->size().isEmpty());
            const bool useGpu = gpuRequested(desk.config);
            if (useGpu && !gpuWindowSurface) {
                gpuWindowSurface = new QOpenGLWidget(this);
                gpuWindowSurface->hide();
            } else if (!useGpu && gpuWindowSurface) {
                delete std::exchange(gpuWindowSurface, nullptr);
            }
            frames.fps = desk.config["fps"].toInt(60);
            const auto selected = desk.config["language"].toString();
            if (language != selected) {
                language = selected;
                captions.refresh();
                if (splitPicker) {
                    delete splitPicker;
                    splitPicker.clear();
                }
                if (tutorial)
                    tutorial->retranslate();
                for (auto *w : ui.pages->findChildren<QWidget *>())
                    if (auto *empty = dynamic_cast<EmptyPane *>(w))
                        empty->retranslate();
                if (hasHomeTab()) {
                    ui.tabs->setTabText(0, UiText::tr("Home"));
                    ui.tabs->setTabToolTip(0, UiText::tr("Double-click Home to toggle RAINBOW MODE"));
                }
                ui.book->setTabText(0, UiText::tr("History"));
                ui.book->setTabText(1, UiText::tr("Favorites"));
                statusBar()->clearMessage();
                for (auto p : pages)
                    p->retranslate();
            }
            QKeySequence key("Ctrl+Shift+F");
            search->setShortcut(key == shortcut(desk.config, "copy") ||
                                        key == shortcut(desk.config, "paste")
                                    ? QKeySequence()
                                    : key);
            for (auto p : pages) {
                p->term->apply(desk.config);
                p->applyLogConfig(desk.config);
                if (p->recovered)
                    p->recovered->setFont(p->term->font());
            }
            updateLogTimer();
            const int checkInterval =
                desk.config.contains("update_check_interval")
                    ? desk.config["update_check_interval"].toInt(1)
                    : (desk.config["update_mode"].toInt(1) == 0 ? 0 : 1);
            desk.updater->set_config(quint8(qBound(0, checkInterval, 2)),
                                     desk.config["last_update_check"].toInteger(0),
                                     desk.config["last_update_attempt"].toInteger(0));
            desk.updater->set_channel(
                rs(desk.config["update_channel"].toString(QStringLiteral("stable"))));
            desk.updater->set_log_dir(rs(desk.config["log_dir"].toString()));
            const bool wantAi = desk.config["ai_api_enabled"].toBool(false);
            const auto aiSt = desk.ai->status();
            if (!wantAi) {
                if (aiSt.enabled || aiSt.failed)
                    desk.ai->set_enabled(false);
            } else if (!aiSt.enabled) {
                desk.ai->set_locked(hasVaultNow() && !desk.accounts.vault->unlocked());
                desk.ai->set_screen_locked(desk.accounts.isScreenLocked() ||
                                           !desk.accounts.screenLockAvailable());
                if (!desk.ai->set_enabled(true)) {
                    const auto st = desk.ai->status();
                    const auto msg = UiText::tr("AI read-only API error: %1")
                                         .arg(st.detail.empty() ? UiText::tr("Could not start local API")
                                                                : qs(st.detail));
                    statusBar()->showMessage(msg, 12000);
                }
            }
        }
        const bool recordHistory = desk.config["record_history"].toBool(true);
        bool otherChanged = settingsChanged, screenChanged = false, visibleScreenChanged = false;
        for (int i = 0; i < pages.size(); ++i) {
            auto p = pages.at(i);
            auto old = p->notice;
            if (p->locked)
                continue;
            const auto prevPhase = p->term->phase;
            const auto prevId = p->term->id;
            const auto result = p->sync(*desk.book, recordHistory);
            if (result.transitioned) {
                if (prevId.session != 0 && !sameTarget(prevId, p->term->id))
                    desk.ai->invalidate_session(prevId);
                else if (p->term->phase == Phase::Closed && prevPhase != Phase::Closed &&
                         prevId.session != 0)
                    desk.ai->revoke_session(prevId);
                if (p->term->phase == Phase::Closed && p->term->id.attempt && desk.outputEnabled())
                    desk.outputDue = true;
                desk.changed();
                if (p == current() && isActiveWindow() && !focusWidget() &&
                    !modalDialogOpen() &&
                    (p->term->phase == Phase::Online || p->term->phase == Phase::Closed))
                    p->focusContent();
            }
            const bool noticeChanged = p->notice != old;
            if (p == current() && noticeChanged)
                statusBar()->showMessage(p->notice, 12000);
            otherChanged |= result.transitioned || result.other || noticeChanged;
            if (result.screen) {
                p->term->dirty(false, false);
                screenChanged = true;
                visibleScreenChanged |= p->term->isVisible();
            }
        }
        if (visibleScreenChanged && !frameTimer.isActive() && !isMinimized()) {
            frames.visible = frames.dirty = true;
            if (frames.waitNs(nowNs()) == 0)
                dispatchFrames();
            else
                scheduleFrame();
        }
        const bool selfTest = qApp->property("selfTest").toBool();
        if (screenOnlyWake && screenChanged && !otherChanged && !selfTest &&
            lastFullSync.isValid() && lastFullSync.elapsed() < statusTimer.interval()) {
            if (!statusTimer.isActive())
                statusTimer.start();
            return;
        }
        statusTimer.stop();
        if (screenOnlyWake && !settingsChanged)
            updateBook();
        for (auto p : pages)
            if (!p->locked)
                p->core->poll_log_flush(false);
        const auto upd = desk.updater->status();
        const qint64 savedCheck = desk.config["last_update_check"].toInteger(0);
        const qint64 savedAttempt = desk.config["last_update_attempt"].toInteger(0);
        if (!selfTest && (upd.last_check != savedCheck || upd.last_attempt != savedAttempt)) {
            desk.config["last_update_check"] = qint64(upd.last_check);
            desk.config["last_update_attempt"] = qint64(upd.last_attempt);
            try {
                store_settings(rs(desk.root),
                               rs(QString::fromUtf8(QJsonDocument(desk.config).toJson())));
            } catch (const std::exception &) {
                desk.updater->mark_settings_readonly();
                statusBar()->showMessage(
                    UiText::tr("Could not save update check timestamp (read-only folder)."), 8000);
            }
        }
        renderStatus();
        if (!modalDialogOpen()) {
            for (auto p : pages) {
                auto s = p->core->state();
                if (!p->prompt && (s.phase == Phase::HostKey || s.phase == Phase::Login)) {
                    QTimer::singleShot(0, p, [p, &accounts = desk.accounts] {
                        if (p->prompt || modalDialogOpen())
                            return;
                        auto s = p->core->state();
                        if (s.phase == Phase::HostKey || s.phase == Phase::Login)
                            p->authenticate(s, accounts);
                    });
                    break;
                }
            }
            if (!desk.aiPromptOpen && (isActiveWindow() || desk.opened.value(0) == this))
                desk.scheduleAiPrompt(this);
            if (!selfTest && !floating && !tutorial && !desk.updatePromptOpen && upd.state == 3 &&
                !upd.available_version.empty() &&
                (isActiveWindow() || desk.opened.value(0) == this)) {
                const QString ver = qs(upd.available_version);
                const QString skipped = desk.config["update_skipped_version"].toString();
                if (shouldAutoPromptUpdate(ver, qint64(upd.last_check), skipped,
                                           desk.promptedUpdateVersion,
                                           desk.promptedUpdateCheck) &&
                    !desk.updatePromptScheduled) {
                    desk.updatePromptScheduled = true;
                    QTimer::singleShot(0, this, [this] {
                        desk.updatePromptScheduled = false;
                        if (!modalDialogOpen() && !tutorial && !desk.updatePromptOpen)
                            openUpdateDialog(false);
                    });
                }
            }
        }
        lastFullSync.start();
    }
    std::pair<int, int> activeUpdateCounts() const {
        ExitSummary summary;
        int openCount = 0;
        for (auto *w : desk.opened) {
            if (!w)
                continue;
            for (auto *p : w->pages) {
                if (!p || p->locked)
                    continue;
                ++openCount;
                summary.count(p->core->state().phase, p->files->transferring);
            }
        }
        return {openCount, summary.transfers};
    }
    bool openUpdateDialog(bool manual, QWidget *dialogParent = nullptr) {
        if (desk.updatePromptOpen)
            return false;
        const auto st = desk.updater->status();
        if (st.state != 3 && st.state != 4 && st.state != 5)
            return false;
        const QString ver = qs(st.available_version);
        if (!manual) {
            const QString skipped = desk.config["update_skipped_version"].toString();
            if (!shouldAutoPromptUpdate(ver, qint64(st.last_check), skipped,
                                        desk.promptedUpdateVersion, desk.promptedUpdateCheck))
                return false;
        }
        desk.updatePromptOpen = true;
        auto guard = qScopeGuard([this] { desk.updatePromptOpen = false; });
        if (!manual) {
            desk.promptedUpdateVersion = ver;
            desk.promptedUpdateCheck = qint64(st.last_check);
        }
        QWidget *owner = dialogParent ? dialogParent : this;
        const auto outcome =
            showUpdateDialog(owner, *desk.updater, st, [this] { return activeUpdateCounts(); });
        if (outcome == UpdateDialogOutcome::Later && !ver.isEmpty()) {
            desk.promptedUpdateVersion = ver;
            desk.promptedUpdateCheck = qint64(st.last_check);
        } else if (outcome == UpdateDialogOutcome::SkipVersion && !st.available_version.empty()) {
            const QString ver = qs(st.available_version);
            if (desk.updater->status().state == 5 && !desk.updater->cancel_staged_update()) {
                statusBar()->showMessage(
                    UiText::tr("Update failed: %1")
                        .arg(translatedMessage(qs(desk.updater->status().detail))),
                    12000);
                renderStatus();
                return false;
            }
            if (!tryCommitSkippedVersion(
                    desk.config, ver, qint64(st.last_check), desk.promptedUpdateVersion,
                    desk.promptedUpdateCheck, [this](const QJsonObject &cfg) {
                        store_settings(rs(desk.root),
                                       rs(QString::fromUtf8(QJsonDocument(cfg).toJson())));
                    })) {
                statusBar()->showMessage(
                    UiText::tr("Could not save settings. Check folder permissions."), 12000);
            }
        } else if (outcome == UpdateDialogOutcome::ApplyAndRelaunch) {
            for (auto *w : desk.opened) {
                if (!w)
                    continue;
                if (w->ui.tabs->dragging)
                    return false;
                for (auto *p : w->pages) {
                    if (p && p->saving) {
                        QMessageBox::warning(
                            owner, UiText::tr("Update", "update"),
                            UiText::tr("Wait for the log to finish saving before updating."));
                        return false;
                    }
                }
            }
            QList<Page *> closingPages;
            for (auto *w : desk.opened) {
                if (!w)
                    continue;
                for (auto *p : w->pages)
                    closingPages.append(p);
            }
            warnLogFlushFailure(closingPages);
            desk.checkpoint(true);
            desk.finishWrite();
            if (!desk.updater->apply_staged_and_relaunch()) {
                desk.quitting = false;
                desk.updateRestarting = false;
                desk.relaunchAfterUpdate = false;
                desk.updateHelperLaunched = false;
                if (desk.config["log_enabled"].toBool(false)) {
                    for (auto *w : desk.opened) {
                        if (!w)
                            continue;
                        for (auto *p : w->pages) {
                            if (p && !p->locked)
                                p->applyLogConfig(desk.config);
                        }
                    }
                }
                desk.checkpoint(false);
                QMessageBox::warning(
                    owner, UiText::tr("Update", "update"),
                    UiText::tr("Failed to start the updater. Rolling back to the previous "
                               "version.\n%1")
                        .arg(translatedMessage(qs(desk.updater->status().detail))));
                renderStatus();
                return false;
            }
            for (auto *w : desk.opened) {
                if (!w)
                    continue;
                for (auto *p : w->pages) {
                    if (!p || p->locked)
                        continue;
                    const auto pst = p->core->state();
                    if (pst.id.session != 0)
                        desk.ai->invalidate_session(pst.id);
                }
            }
            desk.ai->set_enabled(false);
            desk.updateHelperLaunched = true;
            desk.relaunchAfterUpdate = true;
            desk.updateRestarting = true;
            desk.quitting = true;
            for (auto *w : QList<Window *>(desk.opened)) {
                if (w)
                    w->close();
            }
            qApp->quit();
            return true;
        } else if (outcome == UpdateDialogOutcome::ApplyOnExit) {
            desk.relaunchAfterUpdate = false;
        }
        renderStatus();
        return false;
    }

  public:
    void showTutorial(bool markSeen) {
        if (floating)
            return;
        if (splitPicker && splitPicker->isVisible())
            splitPicker->hide();
        if (tutorial) {
            tutorial->raise();
            tutorial->setFocus();
            return;
        }
        QWidget *splitBtn = splitAction ? ui.tools->widgetForAction(splitAction) : nullptr;
        tutorial = new TutorialOverlay(this, securityMenuAction, settingsMenuAction, ui.files,
                                       vaultStatus, status, splitBtn, ui.tabs, ui.tools,
                                       splitAction);
        tutorial->closed = [this, markSeen] {
            tutorial.clear();
            if (markSeen && !desk.config["tutorial_seen"].toBool(false)) {
                desk.config["tutorial_seen"] = true;
                try {
                    store_settings(rs(desk.root),
                                   rs(QString::fromUtf8(QJsonDocument(desk.config).toJson())));
                } catch (const std::exception &) {
                }
            }
            if (auto cur = current())
                cur->focusContent();
        };
    }
    explicit Window(Workspace &workspace) : desk(workspace) {
        setWindowTitle("Rusty Plumber");
        resize(1160, 720);
        frameTimer.setSingleShot(true);
        frameTimer.setTimerType(Qt::PreciseTimer);
        connect(&frameTimer, &QTimer::timeout, this, &Window::dispatchFrames);
        statusTimer.setSingleShot(true);
        statusTimer.setInterval(200);
        connect(&statusTimer, &QTimer::timeout, this, [this] { sync(); });
        auto add = action(QT_TRANSLATE_NOOP("UiText", "Connect"), Tool::Connect, [this] { begin(); });
        reconnect = action(QT_TRANSLATE_NOOP("UiText", "Reconnect"), Tool::Reconnect, [this] {
            if (auto page = current())
                reconnectTab(page);
        });
        stop = action(QT_TRANSLATE_NOOP("UiText", "Disconnect"), Tool::Disconnect, [this] {
            auto p = current();
            if (!p)
                return;
            if (p->files->transferring &&
                QMessageBox::question(this, UiText::tr("Transfer in progress"),
                                      UiText::tr("Stop the transfer and disconnect?"),
                                      QMessageBox::Yes | QMessageBox::No,
                                      QMessageBox::No) != QMessageBox::Yes)
                return;
            p->core->stop(p->term->id);
        });
        save = action(QT_TRANSLATE_NOOP("UiText", "Save log"), Tool::Save, [this] {
            if (auto page = current())
                page->saveRecord();
        });
        search = action(QT_TRANSLATE_NOOP("UiText", "Search session"), Tool::Search, [this] {
            auto page = current();
            if (!page)
                return;
            SearchDialog dialog(page, *page->core, page->address(), page->term->font());
            dialog.setProperty("accountDialog", page->restored);
            dialog.exec();
            wake();
        });
        previous = action(QT_TRANSLATE_NOOP("UiText", "Previous output"), Tool::History, [this] {
            if (auto page = current())
                page->showPrevious();
        });
        favorite = action(QT_TRANSLATE_NOOP("UiText", "Add to favorites"), Tool::Favorite, [this] {
            auto p = current();
            if (p && changeSite(BookOp::Favorite, p->host, p->port))
                ui.book->setCurrentIndex(1);
        });
        splitAction = new QAction(toolIcon(Tool::Split), UiText::tr("Split view"), this);
        splitAction->setObjectName("splitViewAction");
        connect(splitAction, &QAction::triggered, this, [this] {
            if (currentSplitGroup())
                applySplitPreset(SplitPreset::Single);
            else
                showSplitPicker();
        });
        auto prefs = action(QT_TRANSLATE_NOOP("UiText", "Settings"), Tool::Settings, [this] {
            const bool wasEnabled = desk.enabled(), hadOutput = desk.outputEnabled();
            if (configure(this, desk.root, desk.config,
                          current() ? current()->term->renderer : QString(),
                          current() ? current()->term->gpuDevice() : QString(),
                          [this](QWidget *parent) { return desk.accounts.prepareOutput(parent); },
                          &*desk.updater,
                          {[this] { return desk.accounts.vault->initialized(); },
                           [this](QWidget *p) { desk.accounts.changeMasterPassword(p); },
                           [this](QWidget *p) { desk.accounts.deleteMasterPassword(p); }},
                          [this](QWidget *p) { return openUpdateDialog(true, p); })) {
                desk.languages.select(desk.config["language"].toString());
                desk.accounts.setMinutes(desk.config["lock_minutes"].toInt());
                ++desk.settings;
                desk.reconfigure(wasEnabled, hadOutput);
                wake();
            }
        });
        prefs->setObjectName("preferences");
        updateAction =
            action(QT_TRANSLATE_NOOP("UiText", "Update now"), Tool::Update,
                   [this] { openUpdateDialog(true); });
        updateAction->setObjectName("updateNowAction");
        updateAction->setVisible(false);
        ui = buildLayout(*this, captions,
                         {add, reconnect, stop, save, search, previous, favorite, splitAction, prefs});
        auto *toolbarSpacer = new QWidget(ui.tools);
        toolbarSpacer->setSizePolicy(QSizePolicy::Expanding, QSizePolicy::Preferred);
        ui.tools->addWidget(toolbarSpacer);
        ui.tools->addAction(updateAction);
        if (auto *updBtn = ui.tools->widgetForAction(updateAction))
            updBtn->setObjectName("updateNowButton");
        auto security = captions.bind(menuBar()->addMenu(QString()),
                                      QT_TRANSLATE_NOOP("UiText", "Security"), "title");
        security->setObjectName("securityMenu");
        securityMenuAction = security->menuAction();
        auto keys =
            captions.bind(security->addAction(QString()), QT_TRANSLATE_NOOP("UiText", "Host keys"));
        keys->setObjectName("hostKeys");
        connect(keys, &QAction::triggered, this, [this] {
            auto page = current();
            hostKeys(page ? page->host : QString(), page ? page->port : 22);
        });
        security->addSeparator();
        auto manage =
            captions.bind(security->addAction(QString()), QT_TRANSLATE_NOOP("UiText", "SSH accounts"));
        connect(manage, &QAction::triggered, this, [this] {
            desk.accounts.manage(this);
            wake();
        });
        auto settingsMenu = captions.bind(menuBar()->addMenu(QString()),
                                          QT_TRANSLATE_NOOP("UiText", "Settings"), "title");
        settingsMenu->setObjectName("settingsMenu");
        settingsMenuAction = settingsMenu->menuAction();
        settingsMenu->addAction(prefs);
        settingsMenu->addSeparator();
        auto aiSharing = captions.bind(settingsMenu->addAction(QString()),
                                       QT_TRANSLATE_NOOP("UiText", "AI sharing"));
        aiSharing->setObjectName("aiSharingMenu");
        connect(aiSharing, &QAction::triggered, this, [this] { openAiSharing(); });
        auto mcpSetupMenu = captions.bind(settingsMenu->addAction(QString()),
                                          QT_TRANSLATE_NOOP("UiText", "MCP JSON setup…"));
        mcpSetupMenu->setObjectName("aiMcpMenu");
        connect(mcpSetupMenu, &QAction::triggered, this, [this] { openMcpSetup(); });
        auto welcome = new QWidget;
        auto intro = new QVBoxLayout(welcome);
        prompt = new QPushButton(">_");
        prompt->setFont(Theme::monoFont(25, QFont::Bold));
        prompt->setFlat(true);
        prompt->setAutoDefault(false);
        prompt->setCursor(Qt::PointingHandCursor);
        prompt->setObjectName("prompt");
        captions.bind(prompt, QT_TRANSLATE_NOOP("UiText", "New SSH connection"), "toolTip");
        connect(prompt, &QPushButton::clicked, this, [this] { begin(); });
        auto hint = captions.bind(
            new QLabel, QT_TRANSLATE_NOOP(
                            "UiText", "Select Connect or double-click an item in connection history."));
        auto home = captions.bind(
            new QLabel, QT_TRANSLATE_NOOP("UiText", "File list will appear when SFTP is connected."));
        for (auto label : {hint, home}) {
            label->setObjectName("emptyHint");
            label->setWordWrap(true);
            label->setAlignment(Qt::AlignCenter);
        }
        artwork = new WelcomeArt;
        artwork->setTextFormat(Qt::PlainText);
        artView = new QScrollArea;
        artView->setFrameShape(QFrame::NoFrame);
        artView->setAlignment(Qt::AlignCenter);
        artView->setWidget(artwork);
        artView->setSizePolicy(QSizePolicy::Ignored, QSizePolicy::Ignored);
        intro->addWidget(artView, 1);
        intro->addWidget(prompt, 0, Qt::AlignHCenter);
        intro->addWidget(hint);
        intro->addStretch(1);
        ui.pages->addWidget(welcome);
        lockedView = new QWidget;
        auto lockLayout = new QVBoxLayout(lockedView);
        auto unlockGroup =
            captions.bind(new QPushButton, QT_TRANSLATE_NOOP("UiText", "Unlock restored tabs"));
        unlockGroup->setObjectName("unlockRestored");
        lockLayout->addWidget(unlockGroup, 0, Qt::AlignCenter);
        connect(unlockGroup, &QPushButton::clicked, this, [this] {
            if (desk.accounts.vault->initialized()) {
                if (desk.accounts.unlock(this) && desk.accounts.vault->unlocked()) {
                    activateWindow();
                    if (auto cur = current())
                        cur->focusContent();
                }
            } else
                QMessageBox::warning(this, UiText::tr("Workspace recovery"),
                                     UiText::tr("The master password was reset. Turn off output "
                                                "recovery to reopen the layout without output."));
        });
        ui.pages->addWidget(lockedView);
        auto *emptyFiles = new QWidget;
        emptyFiles->setObjectName("emptyFilesPane");
        auto *emptyFilesCol = new QVBoxLayout(emptyFiles);
        emptyFilesCol->setContentsMargins(0, 0, 0, 4);
        emptyFilesCol->setSpacing(0);
        auto *emptySftpTitle = captions.bind(
            new QLabel, QT_TRANSLATE_NOOP("UiText", "SFTP · Waiting for connection"));
        emptySftpTitle->setObjectName("location");
        emptySftpTitle->setTextFormat(Qt::PlainText);
        emptySftpTitle->setWordWrap(false);
        emptySftpTitle->setSizePolicy(QSizePolicy::Ignored, QSizePolicy::Preferred);
        emptyFilesCol->addWidget(emptySftpTitle);
        emptyFilesCol->addWidget(home, 1);
        ui.files->addWidget(emptyFiles);
        syncHomeTab();
        connect(ui.tabs, &QTabBar::currentChanged, this, [this] { selectPage(); });
        connect(ui.tabs, &QTabBar::tabBarDoubleClicked, this, [this](int index) {
            if (index != 0 || !hasHomeTab())
                return;
            desk.rainbow = !desk.rainbow;
            for (auto window : desk.opened) {
                window->rainbowStatus->setVisible(desk.rainbow);
                for (auto page : window->pages)
                    page->term->setRainbowMode(desk.rainbow);
            }
        });
        connect(ui.tabs, &QTabBar::tabCloseRequested, this, [this](int i) {
            if (const int page = pageIndexForTab(i); page >= 0)
                closeTab(page);
        });
        connect(ui.tabs, &QWidget::customContextMenuRequested, this, [this](QPoint pos) {
            auto page = pageAtTab(ui.tabs->tabAt(pos));
            if (!page || page->locked || ui.tabs->dragging)
                return;
            QMenu menu;
            populateTabMenu(menu, page);
            menu.exec(ui.tabs->mapToGlobal(pos));
        });
        setAcceptDrops(true);
        ui.tabs->tabTarget = [this](int i) -> QPointer<QWidget> {
            auto *p = pageAtTab(i);
            return p && !p->locked ? QPointer<QWidget>(p) : QPointer<QWidget>();
        };
        ui.tabs->tabIndexOf = [this](QWidget *w) -> int {
            auto *p = dynamic_cast<Page *>(w);
            return p && !p->locked ? tabIndexForPage(p) : -1;
        };
        ui.tabs->shouldDeferSwitch = [this](int tab) {
            auto *group = currentSplitGroup();
            if (!group || collectEmptyPanes(group).isEmpty())
                return false;
            auto *p = pageAtTab(tab);
            return p && !p->locked;
        };
        ui.tabs->preview = [this](int i, bool active) {
            if (const int page = pageIndexForTab(i); page >= 0)
                previewTab(page, active);
        };
        ui.tabs->moveTabTo = [this](int i, SessionTabs *target, QPoint point) {
            const int page = pageIndexForTab(i);
            if (page < 0)
                return;
            if (!target) {
                detach(page, point);
            } else if (auto dest = dynamic_cast<Window *>(target->window()); dest && dest != this)
                returnTab(page, dest);
        };
        ui.tabs->moveTabToSlot = [this](int i, QWidget *slotWidget) {
            const int page = pageIndexForTab(i);
            auto *slot = dynamic_cast<EmptyPane *>(slotWidget);
            if (page < 0 || !slot)
                return;
            if (auto *dest = dynamic_cast<Window *>(slot->window()))
                dest->assignTabToEmptyPane(this, page, slot);
        };
        connect(ui.dock, &QToolButton::clicked, this, [this] {
            if (const int page = pageIndexForTab(ui.tabs->currentIndex()); page >= 0)
                returnTab(page, origin);
        });
        addAction(search);
        setupList(ui.history);
        setupList(ui.favorites);
        status = new QLabel;
        status->setObjectName("endpoint");
        stats = new QLabel;
        stats->setObjectName("systemStats");
        recoveryStatus = new QLabel;
        recoveryStatus->setTextFormat(Qt::PlainText);
        recoveryStatus->hide();
        logStatus = new QLabel;
        logStatus->setObjectName("logStatus");
        logStatus->setTextFormat(Qt::PlainText);
        logStatus->hide();
        connect(&logFlushTimer, &QTimer::timeout, this, [this] {
            for (auto p : pages)
                if (!p->locked)
                    p->core->poll_log_flush(false);
            renderStatus();
        });
        updateLogTimer();
        vaultSeparator = new QFrame;
        vaultSeparator->setObjectName("vaultSeparator");
        vaultSeparator->setFrameShape(QFrame::VLine);
        vaultSeparator->setFrameShadow(QFrame::Plain);
        vaultSeparator->hide();
        vaultRightSeparator = new QFrame;
        vaultRightSeparator->setObjectName("vaultRightSeparator");
        vaultRightSeparator->setFrameShape(QFrame::VLine);
        vaultRightSeparator->setFrameShadow(QFrame::Plain);
        vaultRightSeparator->hide();
        vaultStatus = new QToolButton;
        vaultStatus->setObjectName("vaultStatus");
        vaultStatus->setAutoRaise(true);
        vaultStatus->setToolButtonStyle(Qt::ToolButtonIconOnly);
        vaultStatus->setIcon(toolIcon(Tool::Lock));
        vaultStatus->setIconSize(QSize(16, 16));
        vaultStatus->hide();
        connect(vaultStatus, &QToolButton::clicked, this, [this] {
            if (!desk.accounts.vault->initialized())
                return;
            if (desk.accounts.vault->unlocked()) {
                desk.accounts.lock();
            } else if (desk.accounts.unlock(this) && desk.accounts.vault->unlocked()) {
                activateWindow();
                if (auto cur = current())
                    cur->focusContent();
            }
            wake();
            renderStatus();
        });
        aiStatus = new QToolButton;
        aiStatus->setObjectName("aiStatus");
        aiStatus->setAutoRaise(true);
        aiStatus->setToolButtonStyle(Qt::ToolButtonTextOnly);
        aiStatus->hide();
        connect(aiStatus, &QToolButton::clicked, this, [this] { openAiSharing(); });
        updateStatus = new QToolButton;
        updateStatus->setObjectName("updateStatusBar");
        updateStatus->setAutoRaise(true);
        updateStatus->setToolButtonStyle(Qt::ToolButtonTextOnly);
        updateStatus->hide();
        connect(updateStatus, &QToolButton::clicked, this, [this, prefs] { prefs->trigger(); });
        statusBar()->addPermanentWidget(recoveryStatus);
        statusBar()->addPermanentWidget(logStatus);
        statusBar()->addPermanentWidget(aiStatus);
        statusBar()->addPermanentWidget(updateStatus);
        statusBar()->addPermanentWidget(stats);
        for (auto split : {ui.outer, ui.left})
            connect(split, &QSplitter::splitterMoved, this, [this] { desk.changed(); });
        connect(ui.book, &QTabWidget::currentChanged, this, [this] { desk.changed(); });
        rainbowStatus = new QLabel;
        rainbowStatus->setObjectName("rainbowStatus");
        rainbowStatus->setTextFormat(Qt::RichText);
        rainbowStatus->setText(Theme::rainbowTextHtml(QStringLiteral("RAINBOW MODE")));
        rainbowStatus->setAccessibleName(QStringLiteral("RAINBOW MODE"));
        statusBar()->addPermanentWidget(rainbowStatus);
        rainbowStatus->setVisible(desk.rainbow);
        statusBar()->addPermanentWidget(vaultSeparator);
        statusBar()->addPermanentWidget(vaultStatus);
        statusBar()->addPermanentWidget(vaultRightSeparator);
        statusBar()->addPermanentWidget(status);
        auto help =
            captions.bind(menuBar()->addMenu(QString()), QT_TRANSLATE_NOOP("UiText", "Help"), "title");
        auto tutorialAction = captions.bind(help->addAction(QString()),
                                            QT_TRANSLATE_NOOP("UiText", "Quick guide"));
        tutorialAction->setObjectName("helpTutorial");
        connect(tutorialAction, &QAction::triggered, this, [this] { showTutorial(false); });
        help->addSeparator();
        auto about = help->addAction(QString(), this, [this] {
            QDialog d(this);
            d.setWindowTitle(UiText::tr("About Rusty Plumber"));
            auto root = new QHBoxLayout(&d);
            root->setContentsMargins(18, 18, 18, 18);
            root->setSpacing(16);

            auto summary = new QWidget(&d);
            summary->setFixedWidth(300);
            auto left = new QVBoxLayout(summary);
            left->setContentsMargins(0, 6, 0, 0);
            left->setSpacing(6);

            auto iconLabel = new QLabel(summary);
            iconLabel->setObjectName("aboutIcon");
            iconLabel->setAlignment(Qt::AlignCenter);
            const int iconLogical = 96;
            const qreal dpr = qMax<qreal>(1.0, devicePixelRatioF());
            QPixmap rawIcon(QStringLiteral(":/rusty-plumber.png"));
            if (!rawIcon.isNull()) {
                QPixmap hi = rawIcon.scaled(qRound(iconLogical * dpr), qRound(iconLogical * dpr),
                                            Qt::KeepAspectRatio, Qt::SmoothTransformation);
                hi.setDevicePixelRatio(dpr);
                iconLabel->setPixmap(hi);
            }
            left->addWidget(iconLabel);
            left->addSpacing(8);

            auto title = new QLabel(
                QStringLiteral("Rusty Plumber v") + qApp->applicationVersion(), summary);
            title->setObjectName("aboutTitle");
            title->setAlignment(Qt::AlignCenter);
            auto titleFont = title->font();
            titleFont.setBold(true);
            titleFont.setPointSize(qMax(13, titleFont.pointSize() + 3));
            title->setFont(titleFont);
            left->addWidget(title);

            auto subtitle = new QLabel(
                UiText::tr("A practical SSH client built with Rust and russh"), summary);
            subtitle->setObjectName("aboutSummary");
            subtitle->setAlignment(Qt::AlignCenter);
            subtitle->setWordWrap(true);
            left->addWidget(subtitle);

            auto licenseTag = new QLabel(QStringLiteral("GPL-3.0-only"), summary);
            licenseTag->setObjectName("aboutLicense");
            licenseTag->setAlignment(Qt::AlignCenter);
            licenseTag->setStyleSheet(QStringLiteral("color: #9dafc2;"));
            left->addWidget(licenseTag);

            left->addSpacing(16);

            auto licenseBtn = new QPushButton(UiText::tr("Licenses"), summary);
            licenseBtn->setObjectName("aboutLicenses");
            licenseBtn->setCheckable(true);
            licenseBtn->setAutoDefault(false);
            left->addWidget(licenseBtn, 0, Qt::AlignCenter);

            left->addStretch(1);

            auto closeBtn = new QPushButton(UiText::tr("Close"), summary);
            closeBtn->setDefault(true);
            connect(closeBtn, &QPushButton::clicked, &d, &QDialog::accept);
            left->addWidget(closeBtn, 0, Qt::AlignCenter);

            root->addWidget(summary);

            auto divider = new QFrame(&d);
            divider->setFrameShape(QFrame::VLine);
            divider->setFrameShadow(QFrame::Sunken);
            divider->hide();
            root->addWidget(divider);

            auto licensePane = new QWidget(&d);
            licensePane->setObjectName("aboutLicensePane");
            auto right = new QVBoxLayout(licensePane);
            right->setContentsMargins(0, 0, 0, 0);
            right->setSpacing(8);
            right->addWidget(new QLabel(
                QStringLiteral("Rusty Plumber ") + qApp->applicationVersion() +
                    QStringLiteral("    ·    GPL-3.0-only    ·    Qt ") + qVersion(),
                licensePane));
            right->addWidget(new QLabel(
                UiText::tr("You may modify and redistribute this program under "
                           "GNU GPL version 3. There is no warranty."),
                licensePane));
            auto tabs = new TabPanel;
            right->addWidget(tabs, 1);
            auto read = [](const QString &file) {
                QFile source(":/licenses/" + file);
                if (!source.open(QIODevice::ReadOnly))
                    return UiText::tr("License text unavailable");
                return QString::fromUtf8(source.readAll());
            };
            auto addText = [tabs](QString title, QString body) {
                auto text = new QPlainTextEdit(body);
                text->setReadOnly(true);
                tabs->addTab(text, title);
            };
            addText("GPL-3.0-only", read("GPL-3.0-only.txt"));
            addText(UiText::tr("Rust dependencies"), read("rust-notices.txt"));
#ifdef QT_STATIC
            addText("Qt 6", "Qt Core, Gui, Widgets, OpenGL, OpenGLWidgets, Windows/offscreen "
                            "platform plugins, JPEG plugin\n"
                            "The Qt Company Ltd. and contributors\n"
                            "https://doc.qt.io/qt-6/licensing.html\n\n" +
                                read("Qt-static.txt") + "\n\n" +
                                read("Qt-static-thirdparty.txt") + "\n\n" +
                                read("GPL-3.0-only.txt"));
#else
            addText("Qt 6", "Qt Core, Gui, Widgets, OpenGL, OpenGLWidgets\n"
                            "The Qt Company Ltd. and contributors\n"
                            "https://doc.qt.io/qt-6/licensing.html\n\n" +
                                read("LGPL-3.0-only.txt"));
#endif
            addText("Yeomil Mono 1.1.2 · OFL 1.1", read("YeomilMono-OFL.txt"));
            addText("RP Sans (Pretendard 1.3.9) · OFL 1.1", read("Pretendard-OFL.txt"));
            addText("Nerd Fonts Symbols Only 3.5.1", read("NerdFontsSymbolsOnly.txt"));
            auto find = new QLineEdit(licensePane);
            find->setPlaceholderText(UiText::tr("Find in this tab · Enter for next match"));
            right->addWidget(find);
            connect(find, &QLineEdit::returnPressed, &d, [find, tabs] {
                auto text = static_cast<QPlainTextEdit *>(tabs->currentWidget());
                if (!text->find(find->text())) {
                    text->moveCursor(QTextCursor::Start);
                    text->find(find->text());
                }
            });
            licensePane->hide();
            root->addWidget(licensePane, 1);

            const QSize compactSize(340, 340);
            const QSize expandedSize(980, 560);
            connect(licenseBtn, &QPushButton::toggled, &d,
                    [&d, root, divider, licensePane, compactSize, expandedSize](bool expanded) {
                        if (expanded) {
                            d.setMinimumSize(640, 420);
                            d.setMaximumSize(QWIDGETSIZE_MAX, QWIDGETSIZE_MAX);
                            divider->setVisible(true);
                            licensePane->setVisible(true);
                            root->activate();
                            d.resize(expandedSize);
                        } else {
                            divider->setVisible(false);
                            licensePane->setVisible(false);
                            root->activate();
                            d.setFixedSize(compactSize);
                        }
                    });
            d.setFixedSize(compactSize);
            d.exec();
        });
        about->setObjectName("about");
        captions.bind(about, QT_TRANSLATE_NOOP("UiText", "About Rusty Plumber"));
        sync();
        std::lock_guard guard(wakeLock);
        windows.insert(this);
        desk.opened.append(this);
    }
    ~Window() override {
        desk.opened.removeOne(this);
        {
            std::lock_guard guard(wakeLock);
            windows.remove(this);
            queued.remove(this);
        }
        switching = true;
        frameTimer.stop();
        statusTimer.stop();
        delete takeCentralWidget();
    }
    void customEvent(QEvent *e) override {
        if (e->type() != activity)
            return;
        bool screenOnly;
        {
            std::lock_guard guard(wakeLock);
            screenOnly = queued.take(this);
        }
        sync(screenOnly);
    }
    void refreshStatus() {
        forceVaultCheck = true;
        renderStatus();
    }
    bool persistConfig() {
        try {
            store_settings(rs(desk.root),
                           rs(QString::fromUtf8(QJsonDocument(desk.config).toJson(QJsonDocument::Compact))));
            return true;
        } catch (const std::exception &) {
            return false;
        }
    }
    bool setAiApiEnabled(bool enabled) {
        const bool prev = desk.config["ai_api_enabled"].toBool(false);
        desk.config["ai_api_enabled"] = enabled;
        if (!persistConfig()) {
            desk.config["ai_api_enabled"] = prev;
            QMessageBox::warning(
                this, UiText::tr("AI sharing"),
                UiText::tr("Could not save settings. Check folder permissions."));
            return false;
        }
        if (!enabled) {
            const auto aiSt = desk.ai->status();
            if (aiSt.enabled || aiSt.failed)
                desk.ai->set_enabled(false);
        } else {
            desk.ai->set_locked(desk.accounts.vault->initialized() &&
                                !desk.accounts.vault->unlocked());
            desk.ai->set_screen_locked(desk.accounts.isScreenLocked() ||
                                       !desk.accounts.screenLockAvailable());
            if (!desk.ai->set_enabled(true)) {
                const auto st = desk.ai->status();
                const auto msg = UiText::tr("AI read-only API error: %1")
                                     .arg(st.detail.empty() ? UiText::tr("Could not start local API")
                                                            : qs(st.detail));
                statusBar()->showMessage(msg, 12000);
            }
        }
        ++desk.settings;
        for (auto w : desk.opened)
            w->refreshStatus();
        wake();
        return true;
    }
    void openAiSharing() {
        manageAiSharing(
            this, *desk.ai, desk.config["ai_api_enabled"].toBool(false),
            [this](QWidget *p) { return desk.accounts.unlock(p); }, desk.root, custom_data_dir(),
            [this](bool on) { return setAiApiEnabled(on); }, &desk.config,
            [this] { return persistConfig(); });
        wake();
        renderStatus();
    }
    void openMcpSetup() {
        configureMcpJson(this, *desk.ai, desk.root, custom_data_dir(), &desk.config,
                         [this] { return persistConfig(); });
        wake();
        renderStatus();
    }
    void changeEvent(QEvent *e) override {
        QMainWindow::changeEvent(e);
        if (e->type() == QEvent::ActivationChange || e->type() == QEvent::WindowStateChange) {
            if (!pages.isEmpty()) {
                renderStatus();
                refreshVisible();
            }
            wake();
        }
    }
    void dragEnterEvent(QDragEnterEvent *event) override {
        if (auto from = SessionTabs::source(event); from && from != ui.tabs)
            event->acceptProposedAction();
    }
    void dropEvent(QDropEvent *event) override {
        if (SessionTabs::source(event) != ui.tabs)
            ui.tabs->receive(event);
    }
    bool allowClose(const QList<Window *> &targets, bool all) {
        ExitSummary summary;
        int count = 0;
        Page *only = nullptr;
        for (auto window : targets) {
            if (window->ui.tabs->dragging)
                return false;
            for (auto p : window->pages) {
                if (p->saving) {
                    statusBar()->showMessage(
                        UiText::tr("Wait for the log to finish saving before closing."), 12000);
                    return false;
                }
                if (p->locked)
                    continue;
                only = p;
                ++count;
                summary.count(p->core->state().phase, p->files->transferring);
            }
        }
        if (!count)
            return true;
        QMessageBox dialog(
            QMessageBox::Question, all ? UiText::tr("Exit all windows") : UiText::tr("Close window"),
            all ? UiText::tr("Close all windows and discard unsaved output? Sessions: %1").arg(count)
            : count == 1 ? closeQuestion(only)
                         : summary.question(),
            QMessageBox::Yes | QMessageBox::No, this);
        dialog.setDefaultButton(QMessageBox::No);
        if (summary.transfers)
            dialog.setInformativeText(
                UiText::tr("File transfers that will stop: %1").arg(summary.transfers));
        return dialog.exec() == QMessageBox::Yes;
    }
    void closeEvent(QCloseEvent *e) override {
        if (desk.quitting || desk.updateRestarting) {
            e->accept();
            return;
        }
        if (nativeModalDepth() > 0) {
            e->ignore();
            return;
        }
        const bool all = !floating && desk.opened.size() > 1;
        const auto targets = all ? desk.opened : QList<Window *>{this};
        if (!allowClose(targets, all)) {
            e->ignore();
            return;
        }
        if (floating)
            desk.opened.removeOne(this);
        desk.quitting = !floating || desk.opened.isEmpty();
        if (!desk.quitting) {
            desk.changed();
            if (desk.outputEnabled())
                desk.refreshAccess();
        }
        QList<Page *> closingPages;
        for (auto target : targets)
            for (auto p : target->pages)
                closingPages.append(p);
        for (auto p : closingPages) {
            if (!p || p->locked)
                continue;
            const auto st = p->core->state();
            if (st.id.session != 0)
                desk.ai->invalidate_session(st.id);
        }
        warnLogFlushFailure(closingPages);
        if (desk.quitting)
            desk.ai->set_enabled(false);
        desk.checkpoint(desk.quitting);
        for (auto other : targets)
            if (other != this)
                other->close();
        e->accept();
    }
    void startFinishLogs() {
        for (auto p : pages)
            if (!p->locked)
                p->core->start_finish_log();
    }
    void waitFinishLogs(QElapsedTimer &budget, qint64 limitMs, QStringList &failed) {
        for (auto p : pages) {
            if (p->locked)
                continue;
            const qint64 elapsed = budget.elapsed();
            const quint32 waitMs = elapsed < limitMs ? quint32(limitMs - elapsed) : 0;
            const bool ok = p->core->wait_finish_log(waitMs);
            const auto after = p->core->log_status();
            if (!ok || after.failed || after.dropped_bytes > 0)
                failed.append(p->address());
        }
    }
#ifdef RP_SELF_TEST
    bool check();
#endif
};
inline void Workspace::scheduleAiPrompt(Window *preferred) {
    if (aiPromptOpen || quitting || modalDialogOpen() || ai->status().locked)
        return;
    const auto req = ai->next_pending();
    if (req.request_id.empty())
        return;
    QPointer<Window> targetWin =
        preferred ? preferred : dynamic_cast<Window *>(QApplication::activeWindow());
    if (!targetWin && !opened.isEmpty())
        targetWin = opened.first();
    if (!targetWin)
        return;
    aiPromptOpen = true;
    QTimer::singleShot(0, &accounts, [this, targetWin, req] {
        if (quitting || !targetWin || modalDialogOpen() || ai->status().locked ||
            !ai->has_pending(req.request_id)) {
            aiPromptOpen = false;
            return;
        }
        QPointer<Window> activeWin = dynamic_cast<Window *>(QApplication::activeWindow());
        if (!activeWin || !opened.contains(activeWin.data()))
            activeWin = targetWin;
        QList<Window *> orderedWins;
        if (activeWin)
            orderedWins.append(activeWin);
        for (auto w : opened)
            if (w && w != activeWin)
                orderedWins.append(w);
        QList<Page *> allPages;
        QStringList labels;
        int winNum = 0;
        for (auto w : orderedWins) {
            ++winNum;
            for (int i = 0; i < w->pages.size(); ++i) {
                auto *p = w->pages.at(i);
                if (!p)
                    continue;
                const auto st = p->core->state();
                allPages.append(p);
                labels.append(QStringLiteral("[W%1 · T%2] %3 (#%4)")
                                  .arg(winNum)
                                  .arg(i + 1)
                                  .arg(p->address())
                                  .arg(st.id.session));
            }
        }
        reviewAiRequest(activeWin, *ai, req, allPages, activeWin ? activeWin->current() : nullptr,
                        labels);
        aiPromptOpen = false;
        if (!quitting && activeWin)
            activeWin->sync();
    });
}
inline bool dispatchCopyChord(QWidget *focus, bool repeat) {
    if (auto term = dynamic_cast<Terminal *>(focus))
        return term->handleCopyChord(repeat);
    auto editor = qobject_cast<QKeySequenceEdit *>(focus);
    if (!editor)
        editor = qobject_cast<QKeySequenceEdit *>(focus->parentWidget());
    if (!editor)
        return false;
    if (!repeat)
        editor->setKeySequence(QKeySequence("Ctrl+Shift+C"));
    return true;
}
static bool isVersionAtMost012(const QString &raw) {
    const QString trimmed = raw.trimmed();
    if (trimmed.isEmpty())
        return true;
    QString core = trimmed.startsWith('v') || trimmed.startsWith('V') ? trimmed.mid(1) : trimmed;
    const int dash = core.indexOf('-');
    if (dash >= 0)
        core = core.left(dash);
    const int plus = core.indexOf('+');
    if (plus >= 0)
        core = core.left(plus);
    const auto parts = core.split('.');
    if (parts.size() != 3)
        return false;
    bool ok0 = false, ok1 = false, ok2 = false;
    const int maj = parts[0].toInt(&ok0);
    const int min = parts[1].toInt(&ok1);
    const int pat = parts[2].toInt(&ok2);
    if (!ok0 || !ok1 || !ok2 || maj < 0 || min < 0 || pat < 0)
        return false;
    return std::tuple<int, int, int>(maj, min, pat) <= std::tuple<int, int, int>(0, 1, 2);
}

static bool migrateLegacyFontSettings(const QString &root, QJsonObject &cfg) {
    if (!cfg["complete"].toBool() || !isVersionAtMost012(cfg["app_version"].toString()))
        return false;
    cfg["font"] = Theme::initialMonoFamily();
    cfg["fallback_font"] = QString();
    cfg["size"] = 10;
    const auto ver = app_version();
    cfg["app_version"] = QString::fromUtf8(ver.data(), ver.size());
    try {
        store_settings(rs(root),
                       rs(QString::fromUtf8(QJsonDocument(cfg).toJson(QJsonDocument::Compact))));
    } catch (const std::exception &) {
        return false;
    }
    return true;
}

#include "recovery.h"
#ifdef RP_SELF_TEST
#include "checks.h"
#endif
#ifdef Q_OS_WIN
class WindowsCopyInput final : public QAbstractNativeEventFilter {
    bool nativeEventFilter(const QByteArray &type, void *message, qintptr *result) override {
        if (type != "windows_generic_MSG")
            return false;
        auto msg = static_cast<MSG *>(message);
        if (msg->message != WM_KEYDOWN || msg->wParam != 'C' || !(GetKeyState(VK_CONTROL) & 0x8000) ||
            !(GetKeyState(VK_SHIFT) & 0x8000) || (GetKeyState(VK_MENU) & 0x8000) ||
            (GetKeyState(VK_LWIN) & 0x8000) || (GetKeyState(VK_RWIN) & 0x8000) ||
            QApplication::activePopupWidget())
            return false;
        auto focus = QApplication::focusWidget();
        if (!focus || !focus->isActiveWindow() || !focus->isEnabled())
            return false;
        auto *editor = qobject_cast<QKeySequenceEdit *>(focus);
        if (!editor)
            editor = qobject_cast<QKeySequenceEdit *>(focus->parentWidget());
        auto *term = dynamic_cast<Terminal *>(focus);
        if (term && (modalDialogOpen() || !term->wantsCopyChord()))
            return false;
        if (!term && !editor)
            return false;
        const bool repeat = (msg->lParam & (1L << 30)) != 0;
        QPointer<QWidget> target(focus);
        // Defer clipboard/shortcut handling out of the native Win32 message filter.
        QTimer::singleShot(0, focus, [target, repeat] {
            if (target && target->isActiveWindow() && target->isEnabled())
                dispatchCopyChord(target, repeat);
        });
        if (result)
            *result = 0;
        return true;
    }
};
#endif
static std::atomic<QtMessageHandler> gPrevQtHandler{nullptr};
static void rpQtCrashMessageHandler(QtMsgType type, const QMessageLogContext &ctx,
                                    const QString &msg) {
    if (type == QtFatalMsg) {
        QString detail = msg;
        if (ctx.file && *ctx.file) {
            detail += QStringLiteral(" (%1:%2)")
                          .arg(QString::fromUtf8(ctx.file))
                          .arg(ctx.line);
        }
        record_crash(rs(QStringLiteral("qt-fatal")), rs(detail));
    }
    if (const auto previous = gPrevQtHandler.load())
        previous(type, ctx, msg);
}

static void rpCppTerminateHandler() {
    QString detail = QStringLiteral("std::terminate called");
    if (auto ep = std::current_exception()) {
        try {
            std::rethrow_exception(ep);
        } catch (const std::exception &ex) {
            detail = QString::fromUtf8(ex.what());
        } catch (...) {
            detail = QStringLiteral("unknown C++ exception");
        }
    }
    record_crash(rs(QStringLiteral("cpp-terminate")), rs(detail));
    std::abort();
}

int32_t run_ui(bool test, bool safe) {
#ifndef RP_SELF_TEST
    if (test) {
        std::fputs("Rusty Plumber: --self-test is not available in this build\n", stderr);
        return 2;
    }
#endif
    if (!test) {
        gPrevQtHandler.store(qInstallMessageHandler(rpQtCrashMessageHandler));
        std::set_terminate(rpCppTerminateHandler);
    }
    int argc = 1;
    char name[] = "rusty-plumber";
    char *argv[] = {name, nullptr};
    QGuiApplication::setHighDpiScaleFactorRoundingPolicy(
        Qt::HighDpiScaleFactorRoundingPolicy::PassThrough);
    QApplication app(argc, argv);
    const auto clearToolIcons = qScopeGuard([] { toolIcons().clear(); });
    Languages languages;
    languages.select("ko");
    const auto startupError = startup_error();
    if (!startupError.empty()) {
        QMessageBox::critical(nullptr, UiText::tr("Cannot load settings"), qs(startupError));
        return 2;
    }
#ifdef Q_OS_WIN
    WindowsCopyInput copyInput;
    app.installNativeEventFilter(&copyInput);
#endif
    app.setProperty("selfTest", test);
    app.setProperty("forceCpu", safe);
    app.setApplicationName("RustyPlumber");
    const auto version = app_version();
    app.setApplicationVersion(QString::fromUtf8(version.data(), version.size()));
    app.setDesktopFileName("rusty-plumber");
    app.setWindowIcon(QIcon(":/rusty-plumber.png"));
    const int uiRegularId = QFontDatabase::addApplicationFont(":/RPSans/RPSans-Regular.ttf");
    const int uiBoldId = QFontDatabase::addApplicationFont(":/RPSans/RPSans-Bold.ttf");
    const auto uiRegularFamilies = QFontDatabase::applicationFontFamilies(uiRegularId);
    const auto uiBoldFamilies = QFontDatabase::applicationFontFamilies(uiBoldId);
    if ((!uiRegularFamilies.contains("RP Sans") || !uiBoldFamilies.contains("RP Sans")) && test)
        return 3;
    const int monoRegularId =
        QFontDatabase::addApplicationFont(":/YeomilMono/YeomilMono-Regular.ttf");
    const int monoBoldId = QFontDatabase::addApplicationFont(":/YeomilMono/YeomilMono-Bold.ttf");
    const auto monoRegularFamilies = QFontDatabase::applicationFontFamilies(monoRegularId);
    const auto monoBoldFamilies = QFontDatabase::applicationFontFamilies(monoBoldId);
    if ((!monoRegularFamilies.contains("Yeomil Mono") ||
         !monoBoldFamilies.contains("Yeomil Mono")) &&
        test)
        return 3;
    const int symbolsId =
        QFontDatabase::addApplicationFont(":/NerdFonts/SymbolsNerdFontMono-Regular.ttf");
    const auto symbolFamilies = QFontDatabase::applicationFontFamilies(symbolsId);
    if (!symbolFamilies.contains(Theme::symbolFallbackFamily()) && test)
        return 3;
    auto uiFont = app.font();
    if (uiRegularFamilies.contains("RP Sans"))
        uiFont.setFamily("RP Sans");
    uiFont.setPointSize(11);
    Theme::smooth(uiFont);
    app.setFont(uiFont);
    applyWorkspaceTheme(app);
    QObject::connect(&app, &QGuiApplication::focusWindowChanged, &app, [] { wake(); });
#ifdef RP_SELF_TEST
    std::unique_ptr<QTemporaryDir> dir;
    if (test) {
        dir = std::make_unique<QTemporaryDir>();
        if (!dir->isValid())
            return 2;
    }
    const QString root = test ? dir->path() : qs(resolved_root());
#else
    const QString root = qs(resolved_root());
#endif
    if (root.isEmpty())
        return 2;
    QJsonObject cfg;
    try {
        cfg = QJsonDocument::fromJson(qs(load_settings(rs(root))).toUtf8()).object();
    } catch (const std::exception &) {
        QMessageBox::critical(
            nullptr, UiText::tr("Cannot load settings"),
            QDir::toNativeSeparators(qs(settings_file_path(rs(root)))) +
                UiText::tr(" · Check the version, format and permissions."));
        return 2;
    }
    languages.select(cfg["language"].toString());
    if (!test && migrateLegacyFontSettings(root, cfg)) {
        QMessageBox::information(nullptr, QStringLiteral("Rusty Plumber"),
                                 UiText::tr("Some previous settings will be reset."));
    }
    Accounts accounts(root, cfg["lock_minutes"].toInt());
#ifdef RP_SELF_TEST
    if (test) {
        if (cfg["font"].toString().isEmpty())
            cfg["font"] = Theme::initialMonoFamily();
    } else
#endif
    if (!cfg["complete"].toBool() &&
               !configure(nullptr, root, cfg, {}, {},
                          [&accounts](QWidget *parent) { return accounts.prepareOutput(parent); },
                          nullptr,
                          {[&accounts] { return accounts.vault->initialized(); },
                           [&accounts](QWidget *p) { accounts.changeMasterPassword(p); },
                           [&accounts](QWidget *p) { accounts.deleteMasterPassword(p); }}))
        return 0;
    languages.select(cfg["language"].toString());
    accounts.setMinutes(cfg["lock_minutes"].toInt());
    Workspace desk{root, cfg, open_book(rs(root)), languages, accounts, new_ai_hub(rs(root)),
#ifdef RP_SELF_TEST
                   test ? new_test_update_hub(rs(root)) :
#endif
                   new_update_hub(rs(root), rs(cfg["update_channel"].toString()))};
#ifdef RP_SELF_TEST
    if (test) {
        Window window(desk);
        window.show();
        app.processEvents();
        return window.check() ? 0 : 1;
    }
#endif
    const int initialCheckInterval =
        cfg.contains("update_check_interval")
            ? cfg["update_check_interval"].toInt(1)
            : (cfg["update_mode"].toInt(1) == 0 ? 0 : 1);
    desk.updater->set_config(quint8(qBound(0, initialCheckInterval, 2)),
                             cfg["last_update_check"].toInteger(0),
                             cfg["last_update_attempt"].toInteger(0));
    desk.updater->set_log_dir(rs(cfg["log_dir"].toString()));
    auto syncAiLocks = [&desk] {
        desk.ai->set_locked(desk.accounts.vault->initialized() && !desk.accounts.vault->unlocked());
        desk.ai->set_screen_locked(desk.accounts.isScreenLocked() ||
                                   !desk.accounts.screenLockAvailable());
    };
    accounts.lockedHook = [&desk] {
        desk.ai->revoke_all();
        if (desk.accounts.vault->initialized())
            desk.ai->set_locked(true);
    };
    accounts.accessChanged = [&desk, syncAiLocks] {
        syncAiLocks();
        if (desk.outputEnabled())
            desk.refreshAccess();
        for (auto w : desk.opened)
            w->refreshStatus();
    };
    accounts.screenLockChanged = [&desk, syncAiLocks](bool) {
        syncAiLocks();
        for (auto w : desk.opened)
            w->refreshStatus();
    };
    syncAiLocks();
    if (cfg["ai_api_enabled"].toBool(false)) {
        if (!desk.ai->set_enabled(true)) {
            const auto st = desk.ai->status();
            qWarning("AI read-only API failed to start: %s",
                     st.detail.empty() ? "unknown error" : qPrintable(qs(st.detail)));
        }
    }
    auto window = new Window(desk);
    window->setAttribute(Qt::WA_DeleteOnClose);
    desk.initialize();
    window->show();
    if (cfg["complete"].toBool() && !cfg["tutorial_seen"].toBool(false))
        QTimer::singleShot(0, window, [window] { window->showTutorial(true); });
    desk.updater->confirm_healthy_startup();
    if (cfg["complete"].toBool())
        desk.updater->check_updates(false, true);
    QTimer updateCheckTimer;
    updateCheckTimer.setInterval(3600 * 1000);
    QObject::connect(&updateCheckTimer, &QTimer::timeout, &app, [&desk] {
        if (desk.config["complete"].toBool())
            desk.updater->check_updates(false, true);
    });
    updateCheckTimer.start();
    QObject::connect(&app, &QCoreApplication::aboutToQuit, &app, [&] {
        if (!desk.quitting) {
            desk.quitting = true;
            for (auto w : desk.opened)
                w->startFinishLogs();
            QElapsedTimer budget;
            budget.start();
            QStringList failed;
            for (auto w : desk.opened)
                w->waitFinishLogs(budget, 1000, failed);
            if (!failed.isEmpty())
                qWarning("Continuous log flush incomplete on quit for %lld session(s).",
                         static_cast<long long>(failed.size()));
            desk.ai->set_enabled(false);
            desk.checkpoint(true);
        }
        desk.finishWrite();
        if (!desk.updateHelperLaunched) {
            if (desk.relaunchAfterUpdate)
                desk.updater->apply_staged_and_relaunch();
            else
                desk.updater->apply_staged_on_exit();
        }
    });
    auto code = app.exec();
    QList<Window *> remaining;
    for (auto w : QApplication::topLevelWidgets())
        if (auto main = dynamic_cast<Window *>(w))
            remaining << main;
    qDeleteAll(remaining);
    return code;
}
