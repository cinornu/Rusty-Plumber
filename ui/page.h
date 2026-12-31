#pragma once
#include "async.h"
#include "terminal.h"
#include "files.h"
#include "inspection.h"
#include "newsession.h"
#include "signin.h"

inline QString logPath(QString path) {
    if (!path.isEmpty() && !path.endsWith(".log", Qt::CaseInsensitive))
        path += ".log";
    return path;
}
class Page final : public QWidget {
    bool highlighted = false;
    void paintEvent(QPaintEvent *) override {
        if (group()) {
            QPainter painter(this);
            painter.setPen(QPen(highlighted ? Theme::accent : QColor("#405162"), 2));
            painter.drawRect(rect().adjusted(1, 1, -1, -1));
        }
    }
    void resizeEvent(QResizeEvent *) override { fitHeading(); }
    void fitHeading() {
        if (group())
            heading->setText(heading->fontMetrics().elidedText(heading->toolTip(), Qt::ElideMiddle,
                                                               qMax(0, width() - 24)));
    }

  public:
    rust::Box<Core> core;
    Terminal *term;
    FilePanel *files;
    QLabel *heading, *failure;
    QWidget *aiBanner;
    QLabel *aiBannerLabel;
    QPushButton *aiStopButton;
    quint32 aiGrantCount = 0;
    QWidget *footer;
    QPointer<QDialog> prompt;
    Accounts *accounts = nullptr;
    QPointer<SessionInspection> inspection;
    QColor tabColor;
    QString host, label = UiText::tr("Idle"), notice;
    int port;
    bool sftpEnabled = true;
    bool authAttempted = false;
    DirectKeyAuth directKey;
    struct DeferredKeySave {
        bool active = false;
        bool automatic = false;
        uint64_t sequence = 0;
        Token id{};
        QString user;
        QByteArray key;
        QByteArray passphrase;
        void clear() {
            active = automatic = false;
            id = Token{};
            if (!user.isEmpty())
                user.fill(QChar(0));
            user.clear();
            key.fill(0);
            key.clear();
            passphrase.fill(0);
            passphrase.clear();
        }
        ~DeferredKeySave() { clear(); }
    } deferredKeySave;
    bool saving = false;
    bool recoverable;
    QString outputId = QUuid::createUuid().toString(QUuid::Id128);
    bool restored = false, locked = false;
    QPlainTextEdit *recovered = nullptr;
    QFutureWatcher<QString> *reading = nullptr;
    Accounts *restoreOwner = nullptr;
    void focusContent() {
        (recovered ? static_cast<QWidget *>(recovered) : static_cast<QWidget *>(term))->setFocus();
    }
    void clearRecovered() {
        if (reading) {
            reading->deleteLater();
            reading = nullptr;
        }
        if (recovered) {
            recovered->clear();
            recovered->hide();
            recovered->deleteLater();
            recovered = nullptr;
            core->set_restored_output(core->state().id, {});
            term->show();
        }
    }
    void loadRecovered() {
        if (!restored || locked || recovered || !isVisible() || !restoreOwner ||
            !restoreOwner->vault->unlocked())
            return;
        const bool hadFocus = term->hasFocus();
        recovered = new QPlainTextEdit;
        recovered->setObjectName("recoveredOutput");
        recovered->setReadOnly(true);
        recovered->installEventFilter(this);
        recovered->setUndoRedoEnabled(false);
        recovered->setLineWrapMode(QPlainTextEdit::NoWrap);
        recovered->setFont(term->font());
        recovered->setPlaceholderText(UiText::tr("Reading encrypted output…"));
        static_cast<QVBoxLayout *>(layout())->insertWidget(layout()->indexOf(term), recovered, 1);
        recovered->show();
        term->hide();
        if (hadFocus)
            recovered->setFocus();
        auto watcher = new QFutureWatcher<QString>(this);
        reading = watcher;
        const auto target = core->state().id;
        connect(watcher, &QFutureWatcherBase::finished, this, [this, watcher, target] {
            if (reading != watcher)
                return;
            reading = nullptr;
            watcher->deleteLater();
            if (locked || !restored || !restoreOwner || !recovered || !restoreOwner->vault->unlocked() ||
                !sameTarget(target, core->state().id))
                return;
            const auto text = watcher->result();
            recovered->setPlaceholderText(text.isNull()
                                              ? UiText::tr("Unable to decrypt the saved output. Check "
                                                           "the master password and recovery files.")
                                              : UiText::tr("No recent output was saved for this tab."));
            recovered->setPlainText(text);
            recovered->verticalScrollBar()->setValue(recovered->verticalScrollBar()->maximum());
            core->set_restored_output(target, rs(text));
            wake();
        });
        watcher->setFuture(runAsync(
            [job = restoreOwner->vault->output_job(), id = outputId, h = host, p = port] {
                try {
                    auto data = job->read_output(rs(id), rs(h), p);
                    return data.empty() ? QStringLiteral("") : qs(data);
                } catch (const std::exception &) {
                    return QString();
                }
            }));
    }
    bool eventFilter(QObject *obj, QEvent *e) override {
        if (obj == recovered && !locked) {
            if (e->type() == QEvent::FocusIn && term->activated)
                term->activated();
            if (e->type() == QEvent::KeyPress &&
                term->recoveredKey(static_cast<QKeyEvent *>(e), recovered))
                return true;
        }
        return QWidget::eventFilter(obj, e);
    }
    void showEvent(QShowEvent *event) override {
        QWidget::showEvent(event);
        loadRecovered();
    }
    void hideEvent(QHideEvent *event) override {
        QWidget::hideEvent(event);
        if (restored && !saving)
            clearRecovered();
    }
    Token recorded{};
    Captions captions;
    QString closedTime;
    std::function<void(int)> command;
    std::function<void()> stopAiSharing;
    bool setAiSharingCount(quint32 count) {
        const bool changed = (aiGrantCount != count);
        aiGrantCount = count;
        if (count > 0) {
            aiBannerLabel->setText(UiText::tr("AI sharing active for this tab (%1)").arg(count));
            aiStopButton->setText(UiText::tr("Stop sharing"));
            aiBanner->show();
        } else {
            aiBanner->hide();
        }
        return changed;
    }
    QString address() const { return siteAddress(host, port); }
    QSplitter *group() const {
        QSplitter *top = nullptr;
        for (QWidget *w = parentWidget(); w; w = w->parentWidget()) {
            if (auto *s = qobject_cast<QSplitter *>(w); s && s->objectName() == "panes")
                top = s;
            else
                break;
        }
        return top;
    }
    void showHeading(const QString &title, bool active) {
        if (!group()) {
            if (!heading->isHidden()) {
                heading->hide();
                layout()->setContentsMargins(0, 0, 0, 0);
                update();
            }
            return;
        }
        if (heading->isHidden() || highlighted != active) {
            highlighted = active;
            layout()->setContentsMargins(2, 2, 2, 2);
            heading->setStyleSheet(active ? "background: #1e3943; color: #69dfbf;"
                                          : "background: #1b2634; color: #bccbd9;");
            heading->show();
            update();
        }
        if (heading->toolTip() != title) {
            heading->setToolTip(title);
            fitHeading();
        }
    }
    QString fileAddress() const { return endpointText(host, port); }
    Page(const QString &root, QString h, int p, const QJsonObject &cfg, bool sftp = true)
        : core(new_core(rs(root))), host(h), port(p), sftpEnabled(sftp),
          recoverable(cfg["record_history"].toBool(true)) {
        core->set_sftp(sftpEnabled);
        auto layout = new QVBoxLayout(this);
        layout->setContentsMargins(0, 0, 0, 0);
        term = new Terminal(*core);
        heading = new QLabel;
        heading->setTextFormat(Qt::PlainText);
        heading->setContentsMargins(8, 4, 8, 4);
        heading->setSizePolicy(QSizePolicy::Ignored, QSizePolicy::Fixed);
        heading->setFocusPolicy(Qt::ClickFocus);
        heading->hide();
        layout->addWidget(heading);
        files = new FilePanel(*core);
        files->setParent(this);
        files->hide();
        failure = new QLabel;
        failure->setObjectName("connectionFailure");
        failure->setTextFormat(Qt::PlainText);
        failure->setTextInteractionFlags(Qt::TextSelectableByMouse | Qt::TextSelectableByKeyboard);
        failure->setWordWrap(true);
        failure->hide();
        layout->addWidget(failure);
        aiBanner = new QWidget;
        aiBanner->setObjectName("aiTabBanner");
        aiBanner->setStyleSheet(
            "QWidget#aiTabBanner { background: #1e3943; border-bottom: 1px solid #2d5a68; }");
        auto aiRow = new QHBoxLayout(aiBanner);
        aiRow->setContentsMargins(8, 3, 8, 3);
        aiRow->setSpacing(8);
        aiBannerLabel = new QLabel;
        aiBannerLabel->setObjectName("aiTabBannerLabel");
        aiBannerLabel->setTextFormat(Qt::PlainText);
        aiBannerLabel->setStyleSheet("color: #69dfbf;");
        aiStopButton = new QPushButton;
        aiStopButton->setObjectName("aiTabStopButton");
        aiStopButton->setFocusPolicy(Qt::NoFocus);
        connect(aiStopButton, &QPushButton::clicked, this, [this] {
            if (stopAiSharing)
                stopAiSharing();
        });
        aiRow->addWidget(aiBannerLabel, 1);
        aiRow->addWidget(aiStopButton);
        aiBanner->hide();
        layout->addWidget(aiBanner);
        layout->addWidget(term, 1);
        heading->setFocusProxy(term);
        term->endpoint = address();
        footer = new QWidget;
        auto row = new QHBoxLayout(footer);
        row->setContentsMargins(5, 3, 5, 3);
        row->addWidget(captions.bind(new QLabel, QT_TRANSLATE_NOOP("UiText", "Disconnected.")));
        row->addStretch();
        auto button = [&](const char *text, int key) {
            auto b = captions.bind(new QPushButton, text);
            b->setFocusPolicy(Qt::NoFocus);
            connect(b, &QPushButton::clicked, this, [this, key] {
                term->setFocus();
                if (command)
                    command(key);
            });
            row->addWidget(b);
        };
        button(QT_TRANSLATE_NOOP("UiText", "Reconnect  R"), Qt::Key_R);
        button(QT_TRANSLATE_NOOP("UiText", "Close tab  Enter"), Qt::Key_Return);
        button(QT_TRANSLATE_NOOP("UiText", "Save session log  S"), Qt::Key_S);
        layout->addWidget(footer);
        footer->hide();
        term->closedAction = [this](int key) {
            if (command)
                command(key);
        };
        term->apply(cfg);
        applyLogConfig(cfg);
    }
    void applyLogConfig(const QJsonObject &cfg) {
        core->set_log_config(cfg["log_enabled"].toBool(false), rs(cfg["log_dir"].toString()),
                             uint32_t(qBound(1, cfg["log_buffer_mib"].toInt(1), 32)),
                             uint32_t(cfg["log_flush_secs"].toInt(10)));
    }
    ~Page() override {
        directKey.clear();
        deferredKeySave.clear();
        if (accounts)
            accounts->vault->cancel_remember(core->state().id);
        delete term;
    }
    void inspect(bool information) {
        if (inspection)
            inspection->close();
        inspection = new SessionInspection(this, host, port, information);
        inspection->updateSession(label, qs(core->peer_ip()), qs(core->account()));
        inspection->show();
    }
    bool start(bool again) {
        authAttempted = false;
        if (again) {
            directKey.clear();
            deferredKeySave.clear();
        }
        core->set_sftp(sftpEnabled);
        if (locked || saving || !core->start(rs(host), port, again, rs(stamp())))
            return false;
        restored = false;
        clearRecovered();
        if (inspection)
            inspection->close();
        notice.clear();
        return true;
    }
    QString chooseLogFile() {
        if (nativeModalDepth() > 0)
            return {};
        const auto title = UiText::tr("Save session log · ") + address();
        const auto label = UiText::tr("File name");
        const auto type = UiText::tr("UTF-8 log (*.log)");
        const auto warning = UiText::tr("Output logs may contain sensitive information.");
        const auto name = "session-" + QDateTime::currentDateTime().toString("yyyyMMdd-HHmmss") + ".log";
#ifdef Q_OS_WIN
        if (!qApp->property("selfTest").toBool() && QGuiApplication::platformName() == "windows") {
            std::wstring path;
            NativeModalGuard guard;
            if (windowsPath(reinterpret_cast<HWND>(window()->winId()), FileChoice::SaveLog,
                            title.toStdWString(), path, name.toStdWString(), label.toStdWString(),
                            type.toStdWString(), warning.toStdWString()))
                return QString::fromStdWString(path);
        }
#endif
        QFileDialog dialog(this, title);
        dialog.setOption(QFileDialog::DontUseNativeDialog);
        dialog.setOption(QFileDialog::DontConfirmOverwrite);
        dialog.setAcceptMode(QFileDialog::AcceptSave);
        dialog.setDefaultSuffix("log");
        dialog.setNameFilter(type);
        dialog.setLabelText(QFileDialog::FileName, label);
        dialog.setLabelText(QFileDialog::FileType, UiText::tr("File type"));
        dialog.setLabelText(QFileDialog::LookIn, UiText::tr("Save in"));
        dialog.setLabelText(QFileDialog::Accept, UiText::tr("Save"));
        dialog.setLabelText(QFileDialog::Reject, UiText::tr("Cancel"));
        addLocalPlaces(dialog);
        auto note = new QLabel(warning, &dialog);
        note->setObjectName("logWarning");
        note->setWordWrap(true);
        note->setTextInteractionFlags(Qt::TextSelectableByMouse);
        if (auto grid = qobject_cast<QGridLayout *>(dialog.layout()))
            grid->addWidget(note, grid->rowCount(), 0, 1, grid->columnCount());
        else
            dialog.layout()->addWidget(note);
        dialog.selectFile(name);
        return dialog.exec() == QDialog::Accepted ? dialog.selectedFiles().value(0) : QString();
    }
    void saveRecord() {
        auto state = core->state();
        if (locked || reading || (recovered && recovered->document()->isEmpty()) || saving ||
            (state.phase != Phase::Online && state.phase != Phase::Closed))
            return;
        for (;;) {
            const auto path = logPath(chooseLogFile());
            if (locked || reading || path.isEmpty() || !sameTarget(state.id, core->state().id))
                break;
            if (QFileInfo::exists(path)) {
                QMessageBox::warning(this, UiText::tr("File already exists"),
                                     UiText::tr("Choose another file name."));
                continue;
            }
            saving = core->save(rs(path));
            notice = saving ? UiText::tr("Saving log") : UiText::tr("Could not start saving");
            wake();
            break;
        }
        term->setFocus();
    }
    void showPrevious() {
        QDialog dialog(this);
        dialog.setWindowTitle(address() + UiText::tr(" · Previous output"));
        QVBoxLayout layout(&dialog);
        QPlainTextEdit view;
        view.setReadOnly(true);
        auto first = core->previous(0);
        view.setPlainText(first.text.empty()
                              ? UiText::tr("Preparing the previous output. Try again shortly.")
                              : qs(first.text));
        layout.addWidget(new QLabel(address()));
        QSpinBox page;
        if (first.pages > 1) {
            page.setPrefix(UiText::tr("Page "));
            page.setSuffix(QString(" / %1").arg(first.pages));
            page.setRange(1, int(first.pages));
            page.setKeyboardTracking(false);
            layout.addWidget(&page);
            const auto token = term->id;
            connect(&page, &QSpinBox::valueChanged, &view, [&, token](int index) {
                if (!sameTarget(token, core->state().id)) {
                    dialog.reject();
                    return;
                }
                view.setPlainText(qs(core->previous(index - 1).text));
            });
        }
        layout.addWidget(&view);
        addCloseButton(dialog, layout);
        dialog.resize(800, 540);
        dialog.exec();
    }
    void authenticate(const State &s, Accounts &access) {
        const QPointer<Page> self(this);
        accounts = &access;
        if (s.phase == Phase::HostKey) {
            const QString detail = qs(s.detail);
            auto *d = new QDialog(this);
            if (detail.startsWith(QStringLiteral("HOST KEY CHANGED\nStored: "))) {
                const auto parts = detail.split('\n');
                const QString storedFp = parts.size() >= 2 ? parts[1].mid(8) : QString();
                const QString serverFp = parts.size() >= 3 ? parts[2].mid(10) : QString();
                d->setObjectName("hostKeyMismatchDialog");
                d->setWindowTitle(UiText::tr("Warning!"));
                d->setMinimumWidth(460);
                auto *layout = new QVBoxLayout(d);
                layout->setContentsMargins(20, 16, 20, 18);
                layout->setSpacing(10);

                auto *title = new QLabel(UiText::tr("Warning!"), d);
                title->setStyleSheet(
                    QStringLiteral("color: #ff8182; font-weight: 700; font-size: 15px;"));
                layout->addWidget(title);

                auto *addr = new QLabel(address(), d);
                addr->setTextFormat(Qt::PlainText);
                addr->setTextInteractionFlags(Qt::TextSelectableByMouse);
                addr->setStyleSheet(QStringLiteral("font-weight: 600;"));
                layout->addWidget(addr);

                auto *storedLbl = new QLabel(UiText::tr("Stored fingerprint: %1").arg(storedFp), d);
                storedLbl->setTextFormat(Qt::PlainText);
                storedLbl->setTextInteractionFlags(Qt::TextSelectableByMouse);
                storedLbl->setWordWrap(true);
                layout->addWidget(storedLbl);

                auto *serverLbl = new QLabel(UiText::tr("Server fingerprint: %1").arg(serverFp), d);
                serverLbl->setTextFormat(Qt::PlainText);
                serverLbl->setTextInteractionFlags(Qt::TextSelectableByMouse);
                serverLbl->setWordWrap(true);
                layout->addWidget(serverLbl);

                layout->addSpacing(8);

                auto *line1 = new QLabel(UiText::tr("The server's host key does not match."), d);
                line1->setWordWrap(true);
                layout->addWidget(line1);

                auto *line2 = new QLabel(
                    UiText::tr("This server is very likely not the one you previously connected to."),
                    d);
                line2->setObjectName("hostKeyMismatchBoldWarning");
                line2->setWordWrap(true);
                line2->setStyleSheet(QStringLiteral("font-weight: 700;"));
                layout->addWidget(line2);

                auto *line3 = new QLabel(UiText::tr("Do you still want to try connecting?"), d);
                line3->setWordWrap(true);
                layout->addWidget(line3);
                auto *replacement = new QLabel(
                    UiText::tr("Choosing Connect anyway will replace the saved host key with the new key."),
                    d);
                replacement->setWordWrap(true);
                replacement->setObjectName("hostKeyReplacementWarning");
                layout->addWidget(replacement);

                layout->addSpacing(8);

                auto *box = new QDialogButtonBox(d);
                auto *connectBtn =
                    box->addButton(UiText::tr("Connect anyway"), QDialogButtonBox::AcceptRole);
                auto *disconnectBtn =
                    box->addButton(UiText::tr("Disconnect now"), QDialogButtonBox::RejectRole);
                connectBtn->setObjectName("hostKeyConnectBtn");
                disconnectBtn->setObjectName("hostKeyDisconnectBtn");
                connectBtn->setAutoDefault(false);
                disconnectBtn->setDefault(true);
                disconnectBtn->setFocus();
                connect(box, &QDialogButtonBox::accepted, d, &QDialog::accept);
                connect(box, &QDialogButtonBox::rejected, d, &QDialog::reject);
                layout->addWidget(box);
            } else {
                d->setWindowTitle(UiText::tr("Verify host key"));
                auto *form = new QFormLayout(d);
                form->addRow(UiText::tr("Destination"), new QLabel(address()));
                auto fingerprint = new QLabel(detail);
                fingerprint->setTextFormat(Qt::PlainText);
                fingerprint->setTextInteractionFlags(Qt::TextSelectableByMouse);
                form->addRow(fingerprint);
                form->addRow(new QLabel(
                    UiText::tr("Verify the fingerprint through a separate channel before accepting.")));
                form->addRow(new QLabel(
                    UiText::tr("The host and port are stored with this key, separately from history.")));
                auto box = buttons(*d, *form);
                box->button(QDialogButtonBox::Ok)->setText(UiText::tr("Save key and connect"));
                box->button(QDialogButtonBox::Cancel)->setDefault(true);
            }
            prompt = d;
            const int result = d->exec();
            if (!self)
                return;
            delete prompt.data();
            if (result == QDialog::Accepted)
                core->approve(s.id);
            else
                core->reject(s.id);
        } else if (directKey.active) {
            const bool remember = directKey.remember;
            const bool automatic = directKey.automatic;
            auto user = std::move(directKey.user);
            auto key = std::move(directKey.key);
            auto pass = std::move(directKey.passphrase);
            directKey.clear();

            bool sent = false;
            if (remember && access.vault->unlocked()) {
                sent = access.vault->remember_key_login(
                    *core, s.id, rs(user), rust::String(key.constData(), key.size()), false,
                    rust::String(pass.constData(), pass.size()), automatic);
            } else {
                const auto sequence = core->auth_sequence();
                sent = core->login_key(s.id, rs(user), rust::String(key.constData(), key.size()),
                                       false, rust::String(pass.constData(), pass.size()));
                if (sent && remember) {
                    deferredKeySave.clear();
                    deferredKeySave.active = true;
                    deferredKeySave.automatic = automatic;
                    deferredKeySave.id = s.id;
                    deferredKeySave.sequence = sequence;
                    deferredKeySave.user = std::move(user);
                    deferredKeySave.key = std::move(key);
                    deferredKeySave.passphrase = std::move(pass);
                }
            }
            user.fill(QChar(0));
            key.fill(0);
            pass.fill(0);
            if (sent)
                authAttempted = true;
            else
                core->stop(s.id);
        } else {
            auto *d = new SignIn(this, address());
            prompt = d;
            const bool signedIn = d->authenticate(access, *core, s.id, s.detail.empty());
            if (!self)
                return;
            delete prompt.data();
            if (signedIn)
                authAttempted = true;
            else
                core->stop(s.id);
        }
        wake();
    }
    void finishDeferredKeySave() {
        if (!deferredKeySave.active || !accounts) {
            deferredKeySave.clear();
            return;
        }
        const Token id = deferredKeySave.id;
        const auto sequence = deferredKeySave.sequence;
        const bool automatic = deferredKeySave.automatic;
        QString user = deferredKeySave.user;
        QByteArray key = deferredKeySave.key;
        QByteArray pass = deferredKeySave.passphrase;
        deferredKeySave.clear();

        const auto st = core->state();
        if (sameTarget(id, st.id) && st.reached_shell && accounts->unlock(this)) {
            const bool saved = accounts->vault->save_key_account(
                *core, id, sequence, rs(user), rust::String(key.constData(), key.size()),
                rust::String(pass.constData(), pass.size()), automatic);
            if (!saved) {
                if (!accounts->vault->unlocked())
                    accounts->lock();
                auto warning = new QMessageBox(
                    QMessageBox::Warning, UiText::tr("Saved accounts"),
                    address() + "\n" + UiText::tr("Signed in, but the account could not be saved."),
                    QMessageBox::Ok, this);
                warning->setAttribute(Qt::WA_DeleteOnClose);
                warning->open();
            }
        }
        user.fill(QChar(0));
        key.fill(0);
        pass.fill(0);
    }
    void showFailure(const State &s) {
        failure->setVisible(s.failed);
        if (s.failed)
            failure->setText(UiText::tr("%1  %2  ·  Connection failed\n%3")
                                 .arg(closedTime, address(), translatedMessage(qs(s.detail))));
        else
            failure->clear();
    }
    void retranslate() {
        captions.refresh();
        setAiSharingCount(aiGrantCount);
        updateLabel();
        if (inspection)
            inspection->retranslate();
        files->retranslate(core->state(), fileAddress());
        if (term->phase == Phase::Closed) {
            auto s = core->state();
            showFailure(s);
            notice = translatedMessage(qs(s.detail));
            footer->setToolTip(notice);
        } else if (!saving) {
            notice.clear();
        }
    }
    void updateLabel() {
        switch (term->phase) {
        case Phase::Idle:
            label = UiText::tr("Idle");
            break;
        case Phase::Connecting:
            label = UiText::tr("Connecting");
            break;
        case Phase::HostKey:
            label = UiText::tr("Verify key");
            break;
        case Phase::Login:
            label = UiText::tr("Awaiting sign-in");
            break;
        case Phase::Online:
            label = UiText::tr("Connected");

            break;
        case Phase::Closed:
            label = term->id.session && !term->id.attempt ? UiText::tr("Disconnected (restored)")
                                                          : UiText::tr("Disconnected ") + closedTime;
            break;
        }
        if (inspection)
            inspection->updateSession(label, qs(core->peer_ip()), qs(core->account()));
    }
    bool shouldRecord(const State &s, bool enabled) {
        if (!s.reached_shell || sameTarget(recorded, s.id))
            return false;
        recorded = s.id;
        return enabled;
    }
    struct SyncResult {
        bool transitioned, other, screen;
    };
    SyncResult sync(Book &book, bool recordHistory) {
        auto result = qs(core->save_result());
        if (!result.isEmpty()) {
            saving = false;
            notice = translatedMessage(result);
        }
        auto s = core->state();
        const bool saveFailed = accounts && !accounts->vault->finish_login(*core);
        const bool changed = s.phase != term->phase || !sameTarget(s.id, term->id);
        const bool recorded = shouldRecord(s, recordHistory);
        if (recorded && !book.visit(rs(host), port, sftpEnabled))
            notice = UiText::tr("Could not record this connection");
        const bool deferred = deferredKeySave.active;
        if (deferred) {
            if (s.phase == Phase::Closed || !sameTarget(deferredKeySave.id, s.id)) {
                deferredKeySave.clear();
            } else if (s.phase == Phase::Online && s.reached_shell && accounts) {
                QTimer::singleShot(0, this, &Page::finishDeferredKeySave);
            }
        }
        if (changed) {
            if (s.phase == Phase::Login && !s.detail.empty()) {
                if (accounts)
                    accounts->vault->cancel_remember(s.id);
                deferredKeySave.clear();
                const QString failMsg =
                    UiText::tr("Sign-in failed. (%1)").arg(translatedMessage(qs(s.detail)));
                core->append_notice(s.id, rs(failMsg + QStringLiteral("\r\n")));
            }
            if (s.phase == Phase::Online)
                authAttempted = false;
            if (s.phase == Phase::Closed) {
                directKey.clear();
                if (s.failed && authAttempted && !s.detail.empty()) {
                    const QString reason = translatedMessage(qs(s.detail));
                    const QString failMsg = core->account().empty()
                                                ? UiText::tr("Sign-in failed. (%1)").arg(reason)
                                                : UiText::tr("Could not start the shell. (%1)").arg(reason);
                    core->append_notice(s.id, rs(failMsg + QStringLiteral("\r\n")));
                }
                authAttempted = false;
            }
            if (prompt)
                prompt->reject();
            term->transition(s);
            files->bind(s, fileAddress());
            footer->setVisible(s.phase == Phase::Closed);
            if (s.phase == Phase::Closed)
                closedTime = QTime::currentTime().toString();
            updateLabel();
            showFailure(s);
            if (s.phase == Phase::Closed) {
                notice = translatedMessage(qs(s.detail));
                footer->setToolTip(notice);
            }
        }
        if (!changed && inspection && s.phase == Phase::Connecting)
            inspection->updateSession(label, qs(core->peer_ip()), qs(core->account()));
        const bool panelChanged = core->panel_changed();
        if (s.phase == Phase::Online && (changed || panelChanged))
            files->refresh();
        if (saveFailed) {
            if (accounts && !accounts->vault->unlocked())
                accounts->lock();
            auto warning = new QMessageBox(
                QMessageBox::Warning, UiText::tr("Saved accounts"),
                address() + "\n" + UiText::tr("Signed in, but the account could not be saved."),
                QMessageBox::Ok, this);
            warning->setAttribute(Qt::WA_DeleteOnClose);
            warning->open();
        }
        const bool authPending = !prompt && (s.phase == Phase::HostKey || s.phase == Phase::Login);
        return {changed, recorded || deferred || panelChanged || !result.isEmpty() || saveFailed ||
                             authPending,
                core->screen_changed()};
    }
};
