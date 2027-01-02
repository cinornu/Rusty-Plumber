#pragma once
#include "accounts.h"
#include <QScopeGuard>

inline QString cleanSignInAddress(QString address) {
    if (address.size() > 2 && address.startsWith('[') && address.endsWith(']'))
        return address.mid(1, address.size() - 2);
    return address;
}

class SignIn final : public QDialog {
    struct AccountChoice {
        quint64 id = 0;
        QString user;
        bool isKey = false;
    };

    QString displayAddress;
    QLineEdit *user;
    SecretEdit *secret;
    QPushButton *submit;
    QCheckBox *remember, *automatic;
    QToolButton *unlock;
    QToolButton *toggleBtn;
    QFrame *savedPanel;
    QLabel *savedCountLabel;
    QWidget *cardsHost;
    QVBoxLayout *cardsLayout;
    QPushButton *addAccountBtn;
    QPushButton *savedSignInBtn;
    QLabel *limitWarning, *accountWarning;

    QVector<AccountChoice> accountChoices;
    quint64 selectedAccountId = 0;
    bool expanded = false;
    bool hasToggle = false;
    std::function<void()> onAddAccount;

    void refreshSavedPanel(bool locked) {
        unlock->setVisible(locked);
        hasToggle = !locked && !accountChoices.isEmpty();
        toggleBtn->setVisible(hasToggle);
        rebuildCards();
        if (!hasToggle && expanded)
            toggleBtn->setChecked(false);
        setExpanded(expanded && hasToggle);
    }

    void validate() {
        const bool tooLong = secret->isTooLong();
        limitWarning->setVisible(tooLong);
        submit->setEnabled(!tooLong && !user->text().trimmed().isEmpty() &&
                           (!remember->isChecked() || !secret->text().isEmpty()));
        savedSignInBtn->setEnabled(selectedAccountId != 0);
    }

    void updateCardStyles() {
        const QColor cardBg = palette().color(QPalette::Window).lighter(108);
        const QColor selBg = QColor("#1d3740");
        const QColor borderCol = palette().color(QPalette::Mid);
        for (int i = 0; i < cardsLayout->count(); ++i) {
            auto *card = qobject_cast<QFrame *>(cardsLayout->itemAt(i)->widget());
            if (!card)
                continue;
            const quint64 cid = card->property("accountId").toULongLong();
            const bool selected = (cid == selectedAccountId);
            card->setStyleSheet(
                QStringLiteral("QFrame#accountCard { background: %1; border: %2px solid %3; "
                               "border-radius: 7px; }")
                    .arg(selected ? selBg.name() : cardBg.name())
                    .arg(selected ? 2 : 1)
                    .arg(selected ? Theme::accent.name() : borderCol.name()));
            if (auto *radio = card->findChild<QRadioButton *>()) {
                QSignalBlocker guard(radio);
                radio->setChecked(selected);
            }
        }
        validate();
    }

    void setExpanded(bool on) {
        if (!hasToggle)
            on = false;
        expanded = on;
        savedPanel->setVisible(on);
        toggleBtn->setText(on ? QStringLiteral("<") : QStringLiteral(">"));
        toggleBtn->setToolTip(on ? UiText::tr("Close saved accounts panel")
                                 : UiText::tr("Open saved accounts panel"));
        toggleBtn->setAccessibleName(toggleBtn->toolTip());
        toggleBtn->setProperty("expanded", on);
        toggleBtn->style()->unpolish(toggleBtn);
        toggleBtn->style()->polish(toggleBtn);
        if (layout())
            layout()->activate();
        const QSize targetSize = on ? QSize(760, qMax(276, sizeHint().height()))
                                    : QSize(hasToggle ? 446 : 420, qMax(256, sizeHint().height()));
        setMinimumSize(on ? QSize(720, 260) : QSize(hasToggle ? 430 : 405, 240));
        resize(targetSize);
    }

    void rebuildCards() {
        while (auto *item = cardsLayout->takeAt(0)) {
            if (auto *w = item->widget())
                w->deleteLater();
            delete item;
        }
        bool stillPresent = false;
        for (const auto &c : accountChoices) {
            if (c.id == selectedAccountId)
                stillPresent = true;
        }
        if (!stillPresent)
            selectedAccountId = accountChoices.isEmpty() ? 0 : accountChoices.first().id;

        savedCountLabel->setText(UiText::tr("%1 account(s)").arg(accountChoices.size()));
        const QColor borderCol = palette().color(QPalette::Mid);
        const QColor textSub = palette().color(QPalette::PlaceholderText);

        for (const auto &c : accountChoices) {
            auto *card = new QFrame(cardsHost);
            card->setObjectName("accountCard");
            card->setProperty("accountId", QVariant::fromValue<qulonglong>(c.id));
            card->setCursor(Qt::PointingHandCursor);
            card->setMinimumHeight(44);
            auto *row = new QHBoxLayout(card);
            row->setContentsMargins(12, 8, 12, 8);
            row->setSpacing(10);

            auto *radio = new QRadioButton(card);
            radio->setFocusPolicy(Qt::NoFocus);
            radio->setChecked(c.id == selectedAccountId);
            connect(radio, &QRadioButton::clicked, this, [this, id = c.id] {
                selectedAccountId = id;
                updateCardStyles();
            });
            row->addWidget(radio, 0, Qt::AlignVCenter);

            auto *nameLabel = new QLabel(c.user, card);
            nameLabel->setTextFormat(Qt::PlainText);
            nameLabel->setStyleSheet(
                QStringLiteral("font-weight: 600; background: transparent; border: none;"));
            row->addWidget(nameLabel, 1, Qt::AlignVCenter);

            auto *badge = new QLabel(c.isKey ? UiText::tr("SSH Key") : UiText::tr("Password"), card);
            badge->setAlignment(Qt::AlignCenter);
            badge->setMinimumWidth(62);
            badge->setStyleSheet(
                c.isKey
                    ? QStringLiteral(
                          "QLabel { background: #1c3d3a; color: %1; border: 1px solid %1; "
                          "border-radius: 5px; padding: 2px 8px; font-size: 11px; font-weight: 600; }")
                          .arg(Theme::accent.name())
                    : QStringLiteral(
                          "QLabel { background: #223144; color: %1; border: 1px solid %2; "
                          "border-radius: 5px; padding: 2px 8px; font-size: 11px; font-weight: 600; }")
                          .arg(textSub.name(), borderCol.name()));
            row->addWidget(badge, 0, Qt::AlignVCenter);

            card->installEventFilter(this);
            cardsLayout->addWidget(card);
        }
        cardsLayout->addStretch(1);
        updateCardStyles();
    }

  protected:
    bool eventFilter(QObject *obj, QEvent *event) override {
        if (auto *card = qobject_cast<QFrame *>(obj);
            card && card->objectName() == QLatin1String("accountCard")) {
            if (event->type() == QEvent::MouseButtonPress) {
                selectedAccountId = card->property("accountId").toULongLong();
                updateCardStyles();
                return true;
            }
            if (event->type() == QEvent::MouseButtonDblClick) {
                selectedAccountId = card->property("accountId").toULongLong();
                updateCardStyles();
                if (selectedAccountId != 0)
                    done(3);
                return true;
            }
        }
        return QDialog::eventFilter(obj, event);
    }

  public:
    explicit SignIn(QWidget *parent, const QString &address)
        : QDialog(parent), displayAddress(cleanSignInAddress(address)) {
        setWindowTitle(UiText::tr("SSH sign-in"));
        const QColor winCol = palette().color(QPalette::Window);
        const QColor baseCol = palette().color(QPalette::Base);
        const QColor borderCol = palette().color(QPalette::Mid);
        const QColor mutedCol = palette().color(QPalette::PlaceholderText);

        auto *root = new QHBoxLayout(this);
        root->setContentsMargins(0, 0, 0, 0);
        root->setSpacing(0);

        // Left pane: ID/PW login form
        auto *leftPane = new QWidget(this);
        leftPane->setObjectName("signInLeft");
        leftPane->setMinimumWidth(405);
        auto *leftLayout = new QVBoxLayout(leftPane);
        leftLayout->setContentsMargins(20, 16, 20, 18);
        leftLayout->setSpacing(8);

        auto *leftTitle = new QLabel(UiText::tr("SSH sign-in"), leftPane);
        leftTitle->setStyleSheet(QStringLiteral("font-weight: 700; font-size: 14px;"));
        leftLayout->addWidget(leftTitle);

        auto *form = new QFormLayout;
        form->setObjectName("signInForm");
        form->setHorizontalSpacing(5);
        form->setVerticalSpacing(5);
        form->setFieldGrowthPolicy(QFormLayout::ExpandingFieldsGrow);

        auto *destination = new QLabel(displayAddress, leftPane);
        destination->setObjectName("signInDestination");
        destination->setTextFormat(Qt::PlainText);
        destination->setStyleSheet(QStringLiteral("font-weight: 600;"));
        form->addRow(UiText::tr("Destination"), destination);

        user = new QLineEdit(leftPane);
        user->setObjectName("username");
        user->setMaxLength(256);
        user->setMinimumHeight(30);
        form->addRow(UiText::tr("User"), user);

        secret = new SecretEdit;
        secret->setParent(leftPane);
        secret->setObjectName("secret");
        secret->setMinimumHeight(30);
        auto *label = new QLabel(UiText::tr("Password"), leftPane);
        secret->setAccessibleName(label->text());
        form->addRow(label, secret);
        leftLayout->addLayout(form);

        limitWarning = new QLabel(
            UiText::tr("Password or passphrase exceeds the 4,096-character limit."), leftPane);
        limitWarning->setWordWrap(true);
        limitWarning->hide();
        leftLayout->addWidget(limitWarning);

        // Checkboxes below Password: match User/Password vertical gap (5px) between the two checkboxes
        auto *checksLayout = new QVBoxLayout;
        checksLayout->setObjectName("signInChecks");
        checksLayout->setContentsMargins(0, 0, 0, 0);
        checksLayout->setSpacing(5);

        auto *saveRow = new QHBoxLayout;
        saveRow->setSpacing(8);
        remember = new QCheckBox(UiText::tr("Save username and password"), leftPane);
        remember->setObjectName("rememberLogin");
        saveRow->addWidget(remember, 0, Qt::AlignVCenter);
        saveRow->addStretch(1);

        unlock = new QToolButton(leftPane);
        unlock->setObjectName("unlockAccounts");
        unlock->setAutoRaise(false);
        unlock->setIcon(toolIcon(Tool::Lock));
        unlock->setIconSize(QSize(16, 16));
        unlock->setFixedSize(30, 28);
        unlock->setCursor(Qt::PointingHandCursor);
        unlock->setToolTip(UiText::tr("Unlock saved accounts"));
        unlock->setAccessibleName(UiText::tr("Unlock saved accounts"));
        unlock->setStyleSheet(
            QStringLiteral(
                "QToolButton#unlockAccounts { background: %1; border: 1px solid %2; "
                "border-radius: 5px; padding: 3px; }"
                "QToolButton#unlockAccounts:hover { background: %3; }")
                .arg(winCol.darker(106).name(), Theme::accent.name(),
                     winCol.lighter(115).name()));
        unlock->hide();
        saveRow->addWidget(unlock, 0, Qt::AlignVCenter);
        checksLayout->addLayout(saveRow);

        automatic =
            new QCheckBox(UiText::tr("Sign in automatically when this is the only account"), leftPane);
        automatic->setObjectName("autoLogin");
        automatic->setEnabled(false);
        checksLayout->addWidget(automatic);
        leftLayout->addLayout(checksLayout);

        accountWarning = new QLabel(
            UiText::tr("The saved account is no longer available. Select another account or enter your credentials."),
            leftPane);
        accountWarning->setWordWrap(true);
        accountWarning->hide();
        leftLayout->addWidget(accountWarning);
        leftLayout->addStretch(1);

        auto *box = new QDialogButtonBox(QDialogButtonBox::Ok | QDialogButtonBox::Cancel, leftPane);
        submit = box->button(QDialogButtonBox::Ok);
        submit->setText(UiText::tr("Sign in"));
        submit->setDefault(true);
        box->button(QDialogButtonBox::Cancel)->setText(UiText::tr("Cancel"));
        connect(box, &QDialogButtonBox::accepted, this, &QDialog::accept);
        connect(box, &QDialogButtonBox::rejected, this, &QDialog::reject);
        leftLayout->addWidget(box);

        root->addWidget(leftPane, 0);

        // Right vertical toggle strip (> / <), visible when unlocked with saved accounts
        toggleBtn = new QToolButton(this);
        toggleBtn->setObjectName("savedAccountsToggle");
        toggleBtn->setCheckable(true);
        toggleBtn->setAutoRaise(false);
        toggleBtn->setFixedWidth(30);
        toggleBtn->setSizePolicy(QSizePolicy::Fixed, QSizePolicy::Expanding);
        toggleBtn->setCursor(Qt::PointingHandCursor);
        toggleBtn->setStyleSheet(
            QStringLiteral(
                "QToolButton#savedAccountsToggle { background: %1; color: %2; font-weight: 700; "
                "font-size: 14px; border: none; border-left: 1px solid %3; border-radius: 0px; }"
                "QToolButton#savedAccountsToggle[expanded=\"true\"] { border-right: 1px solid %2; }"
                "QToolButton#savedAccountsToggle:hover { background: %4; }")
                .arg(winCol.darker(108).name(), Theme::accent.name(), borderCol.name(),
                     winCol.lighter(115).name()));
        toggleBtn->hide();
        root->addWidget(toggleBtn, 0);

        // Right expandable Saved Accounts panel
        savedPanel = new QFrame(this);
        savedPanel->setObjectName("savedAccountsPanel");
        savedPanel->setMinimumWidth(340);
        savedPanel->setStyleSheet(
            QStringLiteral("QFrame#savedAccountsPanel { background: %1; }").arg(baseCol.name()));
        auto *rightLayout = new QVBoxLayout(savedPanel);
        rightLayout->setContentsMargins(18, 16, 18, 18);
        rightLayout->setSpacing(10);

        auto *panelHeader = new QHBoxLayout;
        auto *panelTitle = new QLabel(UiText::tr("Saved accounts"), savedPanel);
        panelTitle->setStyleSheet(
            QStringLiteral("color: %1; font-weight: 700; font-size: 14px;").arg(Theme::accent.name()));
        savedCountLabel = new QLabel(savedPanel);
        savedCountLabel->setStyleSheet(
            QStringLiteral("color: %1; font-size: 12px; font-weight: 600;").arg(mutedCol.name()));
        panelHeader->addWidget(panelTitle);
        panelHeader->addStretch(1);
        panelHeader->addWidget(savedCountLabel);
        rightLayout->addLayout(panelHeader);

        auto *pickPrompt = new QLabel(UiText::tr("Select an account to sign in."), savedPanel);
        pickPrompt->setObjectName("savedAccountsPrompt");
        pickPrompt->setStyleSheet(QStringLiteral("color: %1;").arg(mutedCol.name()));
        rightLayout->addWidget(pickPrompt);

        auto *scroll = new QScrollArea(savedPanel);
        scroll->setObjectName("savedAccountsScroll");
        scroll->setWidgetResizable(true);
        scroll->setFrameShape(QFrame::NoFrame);
        scroll->setHorizontalScrollBarPolicy(Qt::ScrollBarAlwaysOff);
        scroll->setStyleSheet(QStringLiteral("QScrollArea { background: transparent; }"));
        cardsHost = new QWidget(scroll);
        cardsHost->setStyleSheet(QStringLiteral("background: transparent;"));
        cardsLayout = new QVBoxLayout(cardsHost);
        cardsLayout->setContentsMargins(0, 2, 2, 2);
        cardsLayout->setSpacing(8);
        scroll->setWidget(cardsHost);
        rightLayout->addWidget(scroll, 1);

        auto *rightActions = new QHBoxLayout;
        rightActions->setSpacing(10);
        addAccountBtn = new QPushButton(UiText::tr("Add account"), savedPanel);
        addAccountBtn->setObjectName("addSavedAccount");
        addAccountBtn->setAutoDefault(false);
        addAccountBtn->setMinimumHeight(32);
        savedSignInBtn = new QPushButton(UiText::tr("Sign in"), savedPanel);
        savedSignInBtn->setObjectName("savedAccountSignIn");
        savedSignInBtn->setAutoDefault(false);
        savedSignInBtn->setMinimumHeight(32);
        rightActions->addWidget(addAccountBtn, 1);
        rightActions->addWidget(savedSignInBtn, 1);
        rightLayout->addLayout(rightActions);

        savedPanel->hide();
        root->addWidget(savedPanel, 1);

        connect(remember, &QCheckBox::toggled, this, [this](bool enabled) {
            automatic->setEnabled(enabled);
            if (!enabled)
                automatic->setChecked(false);
            validate();
        });
        connect(user, &QLineEdit::textChanged, this, &SignIn::validate);
        connect(secret, &QLineEdit::textChanged, this, &SignIn::validate);
        connect(toggleBtn, &QToolButton::toggled, this, &SignIn::setExpanded);
        connect(savedSignInBtn, &QPushButton::clicked, this, [this] {
            if (selectedAccountId != 0)
                done(3);
        });
        connect(addAccountBtn, &QPushButton::clicked, this, [this] {
            const auto add = onAddAccount;
            if (add)
                add();
        });

        setExpanded(false);
        validate();
        user->setFocus();
    }
    ~SignIn() override {
        disconnect(secret, nullptr, this, nullptr);
        secret->setText({});
    }
    void setSavedAccountsForTest(const QVector<QPair<QString, bool>> &entries, bool locked) {
        accountChoices.clear();
        quint64 nextId = 1;
        for (const auto &entry : entries)
            accountChoices.push_back({nextId++, entry.first, entry.second});
        toggleBtn->setChecked(false);
        refreshSavedPanel(locked);
    }
    bool openAddAccountDialog(Vault &vault, Core &core, Token id, quint64 &addedId) {
        addedId = 0;
        const QPointer<QDialog> dialog(new QDialog(this));
        auto cleanup = qScopeGuard([dialog] { delete dialog.data(); });
        auto &d = *dialog;
        d.setProperty("accountDialog", true);
        d.setObjectName("addAccountDialog");
        d.setWindowTitle(UiText::tr("Add account · %1").arg(displayAddress));
        d.setMinimumWidth(390);
        auto *layout = new QVBoxLayout(&d);
        layout->setContentsMargins(18, 16, 18, 16);
        layout->setSpacing(10);

        auto *title = new QLabel(d.windowTitle(), &d);
        title->setStyleSheet(
            QStringLiteral("color: %1; font-weight: 700; font-size: 13px;").arg(Theme::accent.name()));
        layout->addWidget(title);

        auto *form = new QFormLayout;
        form->setSpacing(10);
        auto *addUser = new QLineEdit(&d);
        addUser->setObjectName("addAccountUser");
        addUser->setMaxLength(256);
        addUser->setMinimumHeight(30);
        auto *addPass = new SecretEdit;
        addPass->setParent(&d);
        addPass->setObjectName("addAccountPassword");
        addPass->setMinimumHeight(30);
        form->addRow(UiText::tr("User"), addUser);
        form->addRow(UiText::tr("Password"), addPass);
        auto *warn = new QLabel(
            UiText::tr("Password or passphrase exceeds the 4,096-character limit."), &d);
        warn->setWordWrap(true);
        warn->hide();
        form->addRow(QString(), warn);
        layout->addLayout(form);

        // Generous 2x gap between Password input and Save/Cancel buttons
        layout->addSpacing(22);

        auto *actions = new QDialogButtonBox(QDialogButtonBox::Save | QDialogButtonBox::Cancel, &d);
        auto *saveBtn = actions->button(QDialogButtonBox::Save);
        saveBtn->setText(UiText::tr("Save"));
        saveBtn->setDefault(true);
        saveBtn->setEnabled(false);
        actions->button(QDialogButtonBox::Cancel)->setText(UiText::tr("Cancel"));
        connect(actions, &QDialogButtonBox::accepted, &d, &QDialog::accept);
        connect(actions, &QDialogButtonBox::rejected, &d, &QDialog::reject);
        layout->addWidget(actions);

        auto check = [&] {
            const bool tooLong = addPass->isTooLong();
            warn->setVisible(tooLong);
            saveBtn->setEnabled(!tooLong && !addUser->text().trimmed().isEmpty() &&
                                !addPass->text().isEmpty());
        };
        connect(addUser, &QLineEdit::textChanged, &d, check);
        connect(addPass, &QLineEdit::textChanged, &d, check);

        addUser->setFocus();
        const int result = d.exec();
        if (!dialog)
            return false;
        if (result != QDialog::Accepted) {
            addPass->setText({});
            return false;
        }
        if (!vault.unlocked()) {
            addPass->setText({});
            return false;
        }
        addedId = vault.add_password_account(core, id, rs(addUser->text()), takeSecret(*addPass));
        if (addedId == 0) {
            QMessageBox::warning(
                this, UiText::tr("Add account"),
                UiText::tr("Could not add the account. Check if the username already exists."));
            return false;
        }
        return true;
    }
    bool authenticate(Accounts &access, Core &core, Token id, bool allowAutoLogin = true) {
        auto &vault = *access.vault;
        if (allowAutoLogin && vault.use_account(core, id, 0))
            return true;
        auto refresh = [this, vault = &vault, core = &core, id] {
            setProperty("accountDialog", vault->unlocked());
            accountChoices.clear();
            if (vault->unlocked()) {
                for (const auto &profile : vault->choices(*core, id))
                    accountChoices.push_back({profile.id, qs(profile.user), profile.is_key});
            }
            refreshSavedPanel(vault->initialized() && !vault->unlocked());
        };
        const QPointer<SignIn> self(this);
        onAddAccount = [self, vault = &vault, core = &core, id, refresh] {
            if (!self || !vault->unlocked())
                return;
            quint64 addedId = 0;
            if (self->openAddAccountDialog(*vault, *core, id, addedId) && self && addedId != 0) {
                self->selectedAccountId = addedId;
                refresh();
            }
        };
        refresh();
        const auto unlockConnection = connect(
            unlock, &QToolButton::clicked, this,
            [self, access = &access, vault = &vault, core = &core, id, allowAutoLogin, refresh] {
                if (!access->unlock(self) || !self || !self->isVisible())
                    return;
                if (allowAutoLogin && vault->use_account(*core, id, 0)) {
                    self->done(2);
                    return;
                }
                refresh();
                if (self->hasToggle)
                    self->toggleBtn->setChecked(true);
            });
        auto clearCallbacks = qScopeGuard([self, unlockConnection] {
            QObject::disconnect(unlockConnection);
            if (self)
                self->onAddAccount = {};
        });
        for (;;) {
            const auto result = exec();
            if (!self)
                return false;
            if (result == 2)
                return true;
            if (result == 3) {
                if (selectedAccountId != 0 && vault.use_account(core, id, selectedAccountId))
                    return true;
                refresh();
                accountWarning->show();
                continue;
            }
            if (result != QDialog::Accepted)
                return false;
            if (!remember->isChecked())
                return sendLogin(core, id);
            const bool unlocked = access.unlock(parentWidget());
            if (!self)
                return false;
            if (!unlocked) {
                if (core.state().phase != Phase::Login)
                    return false;
                secret->setText({});
                remember->setChecked(false);
                refresh();
                continue;
            }
            return vault.remember_login(core, id, rs(user->text()), takeSecret(*secret),
                                        automatic->isChecked());
        }
    }
    bool sendLogin(Core &core, Token id) {
        if (!submit->isEnabled())
            return false;
        auto pass = takeSecret(*secret);
        return core.login(id, rs(user->text()), std::move(pass));
    }
};
