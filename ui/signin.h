#pragma once
#include "accounts.h"

class SignIn final : public QDialog {
    QLineEdit *user;
    SecretEdit *secret;
    QPushButton *submit;
    QCheckBox *remember, *automatic;
    QComboBox *saved;
    QPushButton *unlock;
    QLabel *limitWarning;

    void validate() {
        const bool tooLong = secret->isTooLong();
        limitWarning->setVisible(tooLong && saved->currentIndex() == 0);
        submit->setEnabled(
            saved->currentIndex() > 0 ||
            (!tooLong && !user->text().trimmed().isEmpty() &&
             (!remember->isChecked() || !secret->text().isEmpty())));
    }

  public:
    explicit SignIn(QWidget *parent, const QString &address) : QDialog(parent) {
        setWindowTitle(UiText::tr("SSH sign-in"));
        setMinimumWidth(420);
        auto form = new QFormLayout(this);
        form->setVerticalSizeConstraint(QLayout::SetFixedSize);
        auto destination = new QLabel(address);
        destination->setTextFormat(Qt::PlainText);
        form->addRow(UiText::tr("Destination"), destination);
        saved = new QComboBox;
        saved->setObjectName("savedAccounts");
        saved->addItem(UiText::tr("Enter credentials manually"));
        saved->setSizeAdjustPolicy(QComboBox::AdjustToMinimumContentsLengthWithIcon);
        saved->hide();
        unlock = new QPushButton(UiText::tr("Unlock saved accounts"));
        unlock->setObjectName("unlockAccounts");
        unlock->setAutoDefault(false);
        unlock->hide();
        user = new QLineEdit;
        user->setObjectName("username");
        user->setMaxLength(256);
        form->addRow(UiText::tr("Username"), user);
        secret = new SecretEdit;
        secret->setObjectName("secret");
        auto label = new QLabel(UiText::tr("Password"), this);
        secret->setAccessibleName(label->text());
        form->addRow(label, secret);
        limitWarning = new QLabel(UiText::tr("Password or passphrase exceeds the 4,096-character limit."), this);
        limitWarning->setWordWrap(true);
        limitWarning->hide();
        form->addRow(QString(), limitWarning);

        auto savedRow = new QHBoxLayout;
        savedRow->addWidget(saved, 1);
        savedRow->addWidget(unlock);
        savedRow->addStretch();
        form->addRow(savedRow);

        remember = new QCheckBox(UiText::tr("Save username and password"));
        remember->setObjectName("rememberLogin");
        automatic = new QCheckBox(UiText::tr("Sign in automatically when this is the only account"));
        automatic->setObjectName("autoLogin");
        automatic->setEnabled(false);
        form->addRow(remember);
        form->addRow(automatic);

        connect(remember, &QCheckBox::toggled, this, [this](bool enabled) {
            automatic->setEnabled(enabled);
            if (!enabled)
                automatic->setChecked(false);
            validate();
        });
        connect(user, &QLineEdit::textChanged, this, &SignIn::validate);
        connect(secret, &QLineEdit::textChanged, this, &SignIn::validate);
        connect(saved, &QComboBox::currentIndexChanged, this, [this](int index) {
            const bool useSaved = index > 0;
            remember->setChecked(false);
            secret->setText({});
            user->clear();
            user->setEnabled(!useSaved);
            secret->setEnabled(!useSaved);
            remember->setEnabled(!useSaved);
            if (useSaved)
                user->setText(saved->currentData(Qt::UserRole + 1).toString());
            validate();
        });
        auto box = buttons(*this, *form);
        submit = box->button(QDialogButtonBox::Ok);
        submit->setText(UiText::tr("Sign in"));
        submit->setDefault(true);
        validate();
    }
    ~SignIn() override {
        disconnect(secret, nullptr, this, nullptr);
        secret->setText({});
    }
    bool authenticate(Accounts &access, Core &core, Token id) {
        auto &vault = *access.vault;
        if (vault.use_account(core, id, 0))
            return true;
        auto refresh = [&] {
            setProperty("accountDialog", vault.unlocked());
            while (saved->count() > 1)
                saved->removeItem(1);
            for (const auto &profile : vault.choices(core, id)) {
                const QString name = qs(profile.user);
                const QString label =
                    profile.is_key ? name + QStringLiteral(" (SSH Key)") : name;
                saved->addItem(label, QVariant::fromValue<qulonglong>(profile.id));
                saved->setItemData(saved->count() - 1, name, Qt::UserRole + 1);
            }
            saved->setVisible(saved->count() > 1);
            bool locked = vault.initialized() && !vault.unlocked();
            unlock->setProperty("available", locked);
            unlock->setVisible(locked);
            adjustSize();
        };
        refresh();
        connect(unlock, &QPushButton::clicked, this, [&] {
            if (!access.unlock(this) || !isVisible())
                return;
            if (vault.use_account(core, id, 0)) {
                done(2);
                return;
            }
            refresh();
            if (saved->count() == 1)
                QMessageBox::information(
                    this, UiText::tr("Saved accounts"),
                    UiText::tr("No matching account for this server key. Sign in manually."));
            else
                saved->setFocus();
        });
        for (;;) {
            auto result = exec();
            if (result == 2)
                return true;
            if (result != QDialog::Accepted)
                return false;
            if (saved->currentIndex() > 0)
                return vault.use_account(core, id, saved->currentData().toULongLong());
            if (!remember->isChecked())
                return sendLogin(core, id);
            if (!access.unlock(parentWidget())) {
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
