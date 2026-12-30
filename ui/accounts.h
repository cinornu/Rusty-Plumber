#pragma once
#include "async.h"
#include "keyedit.h"
#ifdef Q_OS_WIN
#include <wtsapi32.h>
#endif

inline rust::String takeSecret(SecretEdit &edit) {
    auto bytes = edit.text().toUtf8();
    rust::String result(bytes.constData(), bytes.size());
    bytes.fill(0);
    edit.setText({});
    return result;
}

class Accounts final : public QObject, public QAbstractNativeEventFilter {
    QTimer idle{this};
    bool available = true;
    bool screenLockMonitor = true;
    bool screenLocked = false;
#ifdef Q_OS_WIN
    QWidget receiver;
#endif
    bool eventFilter(QObject *, QEvent *e) override {
        if (idle.isActive() && e->spontaneous() &&
            (e->type() == QEvent::KeyPress || e->type() == QEvent::MouseButtonPress ||
             e->type() == QEvent::Wheel || e->type() == QEvent::MouseMove ||
             e->type() == QEvent::TouchBegin))
            idle.start();
        return false;
    }
    bool nativeEventFilter(const QByteArray &, void *message, qintptr *) override {
#ifdef Q_OS_WIN
        auto msg = static_cast<MSG *>(message);
        if (msg->message == WM_WTSSESSION_CHANGE) {
            if (msg->wParam == WTS_SESSION_LOCK)
                setScreenLocked(true);
            else if (msg->wParam == WTS_SESSION_UNLOCK)
                setScreenLocked(false);
        }
#else
        Q_UNUSED(message)
#endif
        return false;
    }
    void failure(QWidget *parent) {
        if (!vault->unlocked())
            lock();
        QMessageBox::warning(parent ? parent->window() : nullptr, UiText::tr("SSH accounts"),
                             UiText::tr("Could not confirm account changes. Check the saved accounts, "
                                        "other running copies and folder permissions."));
    }
    bool master(QWidget *parent, bool change) {
        if (!available) {
            QMessageBox::warning(
                parent, UiText::tr("SSH accounts"),
                UiText::tr("Windows lock notifications are unavailable. Use manual sign-in."));
            return false;
        }
        QDialog d(parent);
        d.setProperty("accountDialog", true);
        QStackedLayout pages(&d);
        QWidget input, confirmation;
        pages.addWidget(&input);
        pages.addWidget(&confirmation);
        QFormLayout form(&input);
        const bool exists = vault->initialized();
        const bool unlocking = exists && !change;
        auto title = change   ? UiText::tr("Change master password")
                     : exists ? UiText::tr("Unlock")
                              : UiText::tr("Create master password");
        d.setWindowTitle(title);
        auto promptLabel = new QLabel(
            unlocking ? UiText::tr("Enter your master password to unlock.") : title);
        promptLabel->setObjectName("masterPrompt");
        promptLabel->setWordWrap(true);
        form.addRow(promptLabel);
        SecretEdit current, next, repeat;
        current.setObjectName("currentMaster");
        next.setObjectName("newMaster");
        repeat.setObjectName("repeatMaster");
        auto field = [&](const QString &name, SecretEdit &edit) {
            edit.setAccessibleName(name);
            form.addRow(name, &edit);
        };
        if (exists)
            field(change ? UiText::tr("Current password") : UiText::tr("Password"), current);
        if (!exists || change) {
            field(change ? UiText::tr("New password") : UiText::tr("New master password"), next);
            field(UiText::tr("Confirm password"), repeat);
            auto hint = new QLabel(
                UiText::tr("Resetting will delete all saved accounts.\n"
                           "Passwords can be up to 4,096 characters long."));
            hint->setWordWrap(true);
            form.addRow(hint);
        }
        QLabel status;
        status.setObjectName("masterStatus");
        status.setWordWrap(true);
        form.addRow(&status);
        QDialogButtonBox box(QDialogButtonBox::Ok | QDialogButtonBox::Cancel);
        auto controls = new QHBoxLayout;
        QPushButton reset(UiText::tr("Reset"));
        reset.setObjectName("resetMaster");
        reset.setAutoDefault(false);
        controls->addWidget(&reset);
        controls->addStretch();
        controls->addWidget(&box);
        form.addRow(controls);
        reset.setVisible(exists);
        if (unlocking)
            current.setFocus();
        QVBoxLayout confirmLayout(&confirmation);
        auto question = new QLabel(UiText::tr("Are you sure you want to reset?"));
        question->setObjectName("resetQuestion");
        auto warning = new QLabel(
            UiText::tr("All saved accounts and passwords will be permanently deleted upon reset."));
        warning->setWordWrap(true);
        confirmLayout.addWidget(question);
        confirmLayout.addWidget(warning);
        auto choices = new QHBoxLayout;
        choices->addStretch();
        auto yes = new QPushButton("YES");
        auto no = new QPushButton("NO");
        yes->setObjectName("resetYes");
        no->setObjectName("resetNo");
        yes->setAutoDefault(false);
        choices->addWidget(yes);
        choices->addWidget(no);
        confirmLayout.addLayout(choices);
        connect(&reset, &QPushButton::clicked, &d, [&] {
            current.setText({});
            next.setText({});
            repeat.setText({});
            status.clear();
            pages.setCurrentWidget(&confirmation);
            no->setDefault(true);
            no->setFocus();
        });
        connect(no, &QPushButton::clicked, &d, [&] {
            pages.setCurrentWidget(&input);
            box.button(QDialogButtonBox::Ok)->setDefault(true);
            current.setFocus();
        });
        connect(yes, &QPushButton::clicked, &d, [&] {
            if (!exists || pages.currentWidget() != &confirmation)
                return;
            lock();
            if (!vault->reset_accounts())
                failure(parent);
            else if (accessChanged)
                accessChanged();
        });
        connect(&box, &QDialogButtonBox::rejected, &d, &QDialog::reject);
        connect(&box, &QDialogButtonBox::accepted, &d, [&] {
            if (pages.currentWidget() != &input)
                return;
            if ((exists && current.isTooLong()) ||
                ((!exists || change) && (next.isTooLong() || repeat.isTooLong()))) {
                status.setText(UiText::tr("Password or passphrase exceeds the 4,096-character limit."));
                return;
            }
            if (unlocking && current.text().isEmpty()) {
                status.setText(UiText::tr("Please check your password again."));
                return;
            }
            if ((exists && current.text().isEmpty()) ||
                ((!exists || change) && (next.text().isEmpty() || next.text() != repeat.text()))) {
                status.setText(UiText::tr("Fill in all fields and confirm the same password."));
                return;
            }
            repeat.setText({});
            try {
                auto job = std::make_shared<rust::Box<MasterJob>>(
                    vault->prepare_master(takeSecret(current), takeSecret(next)));
                auto watcher = new QFutureWatcher<bool>(&d);
                status.setText(UiText::tr("Checking master password…"));
                for (auto edit : {&current, &next, &repeat})
                    edit->setEnabled(false);
                box.button(QDialogButtonBox::Ok)->setEnabled(false);
                reset.setEnabled(false);
                connect(watcher, &QFutureWatcher<bool>::finished, &d, [&, watcher, job] {
                    watcher->deleteLater();
                    if (!d.isVisible())
                        return;
                    if (!watcher->result())
                        status.setText(UiText::tr("Please check your password again."));
                    else if (vault->apply_master(std::move(*job))) {
                        const bool warnMigration = vault->take_migration_warning();
                        if (idle.interval())
                            idle.start();
                        if (accessChanged)
                            accessChanged();
                        d.accept();
                        if (warnMigration) {
                            QMessageBox::warning(
                                parent ? parent->window() : nullptr, UiText::tr("SSH accounts"),
                                UiText::tr("Unlocked successfully, but could not save the upgraded vault format. Check folder permissions and try again later."));
                        }
                        return;
                    } else {
                        const bool lockedNow = !vault->unlocked();
                        if (lockedNow) {
                            lock();
                            QMessageBox::warning(
                                parent ? parent->window() : nullptr, UiText::tr("SSH accounts"),
                                UiText::tr("Account changes could not be confirmed. Reopen saved accounts to check."));
                            return;
                        }
                        status.setText(UiText::tr(
                            "Account changes could not be confirmed. Reopen saved accounts to check."));
                    }
                    for (auto edit : {&current, &next, &repeat})
                        edit->setEnabled(true);
                    box.button(QDialogButtonBox::Ok)->setEnabled(true);
                    reset.setEnabled(true);
                    (exists ? current : next).setFocus();
                });
                watcher->setFuture(runAsync([job] { return (*job)->derive_master(); }));
            } catch (const std::exception &) {
                status.setText(UiText::tr(
                    "Cannot open the account file. Close other copies and check folder permissions."));
            }
        });
        d.setMinimumWidth(415);
        return d.exec() == QDialog::Accepted && vault->unlocked();
    }
    void edit(QWidget *parent, quint64 id, const QString &name, bool automatic) {
        QDialog d(parent);
        d.setProperty("accountDialog", true);
        QFormLayout form(&d);
        form.addRow(new QLabel(UiText::tr("Edit saved account")));
        QLineEdit user(name);
        user.setMaxLength(256);
        form.addRow(UiText::tr("Username"), &user);
        SecretEdit password;
        form.addRow(UiText::tr("New password"), &password);
        auto limitWarning = new QLabel(UiText::tr("Password or passphrase exceeds the 4,096-character limit."));
        limitWarning->setWordWrap(true);
        limitWarning->hide();
        form.addRow(QString(), limitWarning);
        auto hint = new QLabel(UiText::tr(
            "Leave blank to keep the password. Changing the username requires a new password."));
        hint->setWordWrap(true);
        form.addRow(hint);
        QCheckBox automaticBox(UiText::tr("Sign in automatically when this is the only account"));
        automaticBox.setChecked(automatic);
        form.addRow(&automaticBox);
        auto ok = buttons(d, form)->button(QDialogButtonBox::Ok);
        auto validate = [&] {
            const bool tooLong = password.isTooLong();
            limitWarning->setVisible(tooLong);
            ok->setEnabled(!tooLong && !user.text().trimmed().isEmpty() &&
                           (user.text() == name || !password.text().isEmpty()));
        };
        connect(&user, &QLineEdit::textChanged, &d, validate);
        connect(&password, &QLineEdit::textChanged, &d, validate);
        if (d.exec() == QDialog::Accepted && vault->unlocked() &&
            !vault->edit_account(id, rs(user.text()), takeSecret(password), automaticBox.isChecked()))
            failure(parent);
    }
    void editKey(QWidget *parent, quint64 id, const QString &name, bool automatic) {
        QDialog d(parent);
        d.setProperty("accountDialog", true);
        d.setWindowTitle(UiText::tr("Edit saved account"));
        d.setMinimumWidth(460);
        QVBoxLayout layout(&d);
        layout.addWidget(new QLabel(UiText::tr("Edit saved SSH key account")));
        QFormLayout form;
        QLineEdit user(name);
        user.setObjectName("editKeyUser");
        user.setMaxLength(256);
        form.addRow(UiText::tr("Username"), &user);
        layout.addLayout(&form);

        auto keyHeader = new QHBoxLayout;
        auto keyLabel = new QLabel(UiText::tr("New SSH private key (PEM / OpenSSH)"), &d);
        auto browse = new QPushButton(UiText::tr("Load key file..."), &d);
        browse->setObjectName("editKeyBrowse");
        browse->setAutoDefault(false);
        keyHeader->addWidget(keyLabel);
        keyHeader->addStretch(1);
        keyHeader->addWidget(browse);
        layout.addLayout(keyHeader);

        auto keyRow = new QHBoxLayout;
        auto body = new KeyBody;
        body->setParent(&d);
        body->setObjectName("editKeyBody");
        body->setPlaceholderText(UiText::tr("Input is hidden."));
        auto eye = new KeyEye;
        eye->setParent(&d);
        eye->setObjectName("editKeyEye");
        keyRow->addWidget(body, 1);
        keyRow->addWidget(eye, 0, Qt::AlignTop);
        layout.addLayout(keyRow);

        auto hint = new QLabel(
            UiText::tr("Leave the private key blank to keep the existing key."), &d);
        hint->setWordWrap(true);
        layout.addWidget(hint);

        QFormLayout passForm;
        SecretEdit passphrase;
        passphrase.setObjectName("editKeyPassphrase");
        passphrase.setPlaceholderText(QString());
        passForm.addRow(UiText::tr("New key passphrase (optional)"), &passphrase);
        auto limitWarning =
            new QLabel(UiText::tr("Password or passphrase exceeds the 4,096-character limit."), &d);
        limitWarning->setWordWrap(true);
        limitWarning->hide();
        passForm.addRow(QString(), limitWarning);
        layout.addLayout(&passForm);

        QCheckBox clearPass(UiText::tr("Remove saved passphrase"), &d);
        clearPass.setObjectName("clearPassphrase");
        layout.addWidget(&clearPass);

        QCheckBox automaticBox(
            UiText::tr("Sign in automatically when this is the only account"), &d);
        automaticBox.setChecked(automatic);
        layout.addWidget(&automaticBox);

        QDialogButtonBox actions(QDialogButtonBox::Ok | QDialogButtonBox::Cancel, &d);
        auto ok = actions.button(QDialogButtonBox::Ok);
        ok->setText(UiText::tr("OK"));
        actions.button(QDialogButtonBox::Cancel)->setText(UiText::tr("Cancel"));
        connect(&actions, &QDialogButtonBox::accepted, &d, &QDialog::accept);
        connect(&actions, &QDialogButtonBox::rejected, &d, &QDialog::reject);
        layout.addWidget(&actions);

        auto reveal = [body, eye](bool show) {
            body->showBody(show);
            eye->setToolTip(show ? UiText::tr("Hide private key") : UiText::tr("Show private key"));
            eye->setAccessibleName(eye->toolTip());
        };
        connect(eye, &QToolButton::toggled, &d, reveal);
        reveal(false);

        auto validate = [&] {
            const bool tooLong = passphrase.isTooLong();
            const bool hasNewKey = !body->document()->isEmpty();
            const bool hasNewPass = !passphrase.text().isEmpty();
            limitWarning->setVisible(tooLong);
            eye->setEnabled(hasNewKey);
            clearPass.setEnabled(!hasNewKey && !hasNewPass);
            if (hasNewKey || hasNewPass)
                clearPass.setChecked(false);
            ok->setEnabled(!tooLong && !user.text().trimmed().isEmpty());
        };
        connect(&user, &QLineEdit::textChanged, &d, validate);
        connect(body, &QPlainTextEdit::textChanged, &d, [&] {
            if (body->document()->isEmpty())
                eye->setChecked(false);
            validate();
        });
        connect(&passphrase, &QLineEdit::textChanged, &d, validate);
        connect(browse, &QPushButton::clicked, &d, [&] {
            if (loadKeyFileIntoBody(&d, body, eye))
                validate();
        });
        validate();

        if (d.exec() == QDialog::Accepted && vault->unlocked()) {
            QByteArray rawKey = body->toPlainText().toUtf8();
            const bool okEdit = vault->edit_key_account(
                id, rs(user.text()), rust::String(rawKey.constData(), rawKey.size()),
                takeSecret(passphrase), clearPass.isChecked(), automaticBox.isChecked());
            rawKey.fill(0);
            body->clear();
            if (!okEdit)
                failure(parent);
        } else {
            body->clear();
            passphrase.setText({});
        }
    }

  public:
    rust::Box<Vault> vault;
    std::function<void()> accessChanged;
    std::function<void()> lockedHook;
    std::function<void(bool)> screenLockChanged;
    bool screenLockAvailable() const { return screenLockMonitor; }
    bool isScreenLocked() const { return screenLocked; }
    void setScreenLocked(bool locked) {
        if (screenLocked == locked)
            return;
        screenLocked = locked;
        if (locked)
            lock();
        if (screenLockChanged)
            screenLockChanged(locked);
    }
    bool prepareOutput(QWidget *parent) {
        if (!unlock(parent))
            return false;
        if (vault->enable_output_key())
            return true;
        failure(parent);
        return false;
    }
    Accounts(const QString &root, int minutes) : vault(new_vault(rs(root))) {
        idle.setObjectName("accountIdle");
        idle.setSingleShot(true);
        idle.setTimerType(Qt::PreciseTimer);
        connect(&idle, &QTimer::timeout, this, &Accounts::lock);
        setMinutes(minutes);
        qApp->installEventFilter(this);
#ifdef Q_OS_WIN
        if (QGuiApplication::platformName() == "windows") {
            available = WTSRegisterSessionNotification(reinterpret_cast<HWND>(receiver.winId()),
                                                       NOTIFY_FOR_THIS_SESSION);
            if (available) {
                LPWSTR buf = nullptr;
                DWORD bytes = 0;
                if (WTSQuerySessionInformationW(WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION,
                                                WTSSessionInfoEx, &buf, &bytes) &&
                    buf && bytes >= sizeof(WTSINFOEXW)) {
                    const auto *info = reinterpret_cast<const WTSINFOEXW *>(buf);
                    if (info->Level == 1) {
#ifdef WTS_SESSIONSTATE_LOCK
                        const LONG lockedFlag = WTS_SESSIONSTATE_LOCK;
#else
                        const LONG lockedFlag = 0;
#endif
#ifdef WTS_SESSIONSTATE_UNLOCK
                        const LONG unlockedFlag = WTS_SESSIONSTATE_UNLOCK;
#else
                        const LONG unlockedFlag = 1;
#endif
                        const LONG flags = info->Data.WTSInfoExLevel1.SessionFlags;
                        if (flags == lockedFlag)
                            screenLocked = true;
                        else if (flags == unlockedFlag)
                            screenLocked = false;
                        else
                            available = false;
                    } else {
                        available = false;
                    }
                } else {
                    available = false;
                }
                if (buf)
                    WTSFreeMemory(buf);
                if (!available && receiver.internalWinId())
                    WTSUnRegisterSessionNotification(
                        reinterpret_cast<HWND>(receiver.internalWinId()));
            }
            if (available)
                qApp->installNativeEventFilter(this);
            screenLockMonitor = available;
        }
#else
        if (QGuiApplication::platformName() != "offscreen")
            screenLockMonitor = false;
#endif
    }
    ~Accounts() override {
#ifdef Q_OS_WIN
        qApp->removeNativeEventFilter(this);
        if (available && receiver.internalWinId())
            WTSUnRegisterSessionNotification(reinterpret_cast<HWND>(receiver.internalWinId()));
#endif
    }
    void setMinutes(int minutes) {
        idle.stop();
        idle.setInterval(minutes * 60000);
        if (minutes && vault->unlocked())
            idle.start();
    }
    void lock() {
        idle.stop();
        vault->lock_accounts();
        if (lockedHook)
            lockedHook();
        if (accessChanged)
            accessChanged();
        for (auto widget : QApplication::topLevelWidgets()) {
            auto *dialog = qobject_cast<QDialog *>(widget);
            if (!dialog)
                continue;
            if (dialog->property("accountDialog").toBool() ||
                dialog->property("aiApprovalDialog").toBool()) {
                dialog->reject();
                continue;
            }
            // QFileDialog can create its own modal overwrite confirmation.
            for (QWidget *owner = dialog; owner; owner = owner->parentWidget()) {
                if (owner->property("aiDialog").toBool()) {
                    dialog->reject();
                    break;
                }
            }
        }
    }
    bool unlock(QWidget *parent) { return vault->unlocked() || master(parent, false); }
    void changeMasterPassword(QWidget *parent) {
        if (!vault->initialized())
            return;
        if (!unlock(parent))
            return;
        master(parent, true);
    }
    void deleteMasterPassword(QWidget *parent) {
        if (!vault->initialized())
            return;
        QDialog d(parent);
        d.setProperty("accountDialog", true);
        d.setWindowTitle(UiText::tr("Delete master password"));
        QVBoxLayout layout(&d);
        auto question = new QLabel(UiText::tr("Are you sure you want to reset?"));
        question->setObjectName("resetQuestion");
        auto warning = new QLabel(
            UiText::tr("All saved accounts and passwords will be permanently deleted upon reset."));
        warning->setWordWrap(true);
        layout.addWidget(question);
        layout.addWidget(warning);
        auto choices = new QHBoxLayout;
        choices->addStretch();
        auto yes = new QPushButton("YES");
        auto no = new QPushButton("NO");
        yes->setObjectName("resetYes");
        no->setObjectName("resetNo");
        yes->setAutoDefault(false);
        no->setDefault(true);
        choices->addWidget(yes);
        choices->addWidget(no);
        layout.addLayout(choices);
        connect(no, &QPushButton::clicked, &d, &QDialog::reject);
        connect(yes, &QPushButton::clicked, &d, [&] {
            d.accept();
            lock();
            if (!vault->reset_accounts())
                failure(parent);
            else if (accessChanged)
                accessChanged();
        });
        d.setMinimumWidth(415);
        no->setFocus();
        d.exec();
    }
    void manage(QWidget *parent) {
        if (!unlock(parent))
            return;
        QDialog d(parent);
        d.setProperty("accountDialog", true);
        d.setWindowTitle(UiText::tr("SSH accounts"));
        QVBoxLayout layout(&d);
        layout.addWidget(new QLabel(d.windowTitle()));
        QTreeWidget list;
        list.setObjectName("savedAccountsList");
        list.setRootIsDecorated(false);
        list.setHeaderLabels({UiText::tr("Destination"), UiText::tr("Username"),
                              UiText::tr("Authentication"), UiText::tr("Automatic sign-in")});
        list.header()->setSectionResizeMode(QHeaderView::ResizeToContents);
        layout.addWidget(&list);
        QHBoxLayout controls;
        layout.addLayout(&controls);
        auto action = [&](QString text, auto fn) {
            auto button = new QPushButton(text);
            button->setAutoDefault(false);
            controls.addWidget(button);
            connect(button, &QPushButton::clicked, &d, fn);
            return button;
        };
        auto refresh = [&] {
            list.clear();
            for (const auto &p : vault->profiles()) {
                auto item = new QTreeWidgetItem(
                    &list,
                    {siteAddress(qs(p.host), p.port), qs(p.user),
                     p.is_key ? UiText::tr("SSH Key") : UiText::tr("Password"),
                     p.automatic ? UiText::tr("Only if sole account") : UiText::tr("Off")});
                item->setData(0, Qt::UserRole, QVariant::fromValue<qulonglong>(p.id));
                item->setData(1, Qt::UserRole, p.automatic);
                item->setData(2, Qt::UserRole, p.is_key);
            }
        };
        auto modify = action(UiText::tr("Edit"), [&] {
            if (auto item = list.currentItem()) {
                const auto id = item->data(0, Qt::UserRole).toULongLong();
                const bool automatic = item->data(1, Qt::UserRole).toBool();
                if (item->data(2, Qt::UserRole).toBool())
                    editKey(&d, id, item->text(1), automatic);
                else
                    edit(&d, id, item->text(1), automatic);
                refresh();
            }
        });
        auto remove = action(UiText::tr("Delete"), [&] {
            auto item = list.currentItem();
            if (!item)
                return;
            auto id = item->data(0, Qt::UserRole).toULongLong();
            QMessageBox confirm(QMessageBox::Warning, UiText::tr("Delete"),
                                item->text(0) + "\n" + item->text(1) + "\n" +
                                    UiText::tr("Delete this saved account?"),
                                QMessageBox::Yes | QMessageBox::No, &d);
            confirm.setProperty("accountDialog", true);
            confirm.setTextFormat(Qt::PlainText);
            confirm.setDefaultButton(QMessageBox::No);
            if (confirm.exec() == QMessageBox::Yes && vault->unlocked() && !vault->delete_account(id))
                failure(&d);
            refresh();
        });
        auto selected = [&] {
            modify->setEnabled(list.currentItem());
            remove->setEnabled(list.currentItem());
        };
        connect(&list, &QTreeWidget::currentItemChanged, &d, selected);
        refresh();
        selected();
        controls.addStretch();
        action(UiText::tr("Change master password"), [&] { master(&d, true); });
        action(UiText::tr("Lock now"), [&] { lock(); });
        action(UiText::tr("Close"), [&] { d.accept(); });
        d.resize(680, 360);
        d.exec();
    }
};
