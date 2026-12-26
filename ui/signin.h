#pragma once
#include "accounts.h"
#include <QAccessibleWidget>

class KeyBody final : public QPlainTextEdit {
    bool revealed = false;
    int mask = 0;

    static QAccessibleInterface *accessibleKeyBody(const QString &, QObject *object) {
        auto *body = dynamic_cast<KeyBody *>(object);
        // Expose the label, but never a text interface (including AT-SPI text events).
        return body ? new QAccessibleWidget(body, QAccessible::EditableText) : nullptr;
    }

  protected:
    void paintEvent(QPaintEvent *event) override {
        if (revealed || document()->isEmpty()) {
            QPlainTextEdit::paintEvent(event);
            return;
        }
        QPainter painter(viewport());
        painter.fillRect(viewport()->rect(), palette().base());
        painter.setPen(palette().text().color());
        painter.drawText(viewport()->rect().adjusted(5, 4, -5, -4), Qt::AlignTop | Qt::AlignLeft,
                         QString(mask, QChar(0x2022)));
    }
    QMimeData *createMimeDataFromSelection() const override {
        return revealed ? QPlainTextEdit::createMimeDataFromSelection() : new QMimeData;
    }

    void insertFromMimeData(const QMimeData *source) override {
        if (!source || !source->hasText())
            return;
        const auto inserted = source->text();
        if (!fitsPaste(inserted))
            return;
        const auto cursor = textCursor();
        auto remaining = toPlainText();
        remaining.remove(cursor.selectionStart(), cursor.selectionEnd() - cursor.selectionStart());
        if (remaining.toUtf8().size() + inserted.toUtf8().size() <= maxPasteBytes)
            insertPlainText(inserted);
    }

  public:
    static constexpr int maxPasteBytes = 1024 * 1024;
    static bool fitsPaste(const QString &text) {
        return text.size() <= maxPasteBytes && text.toUtf8().size() <= maxPasteBytes;
    }

    KeyBody() {
        static const bool factoryInstalled = [] {
            QAccessible::installFactory(accessibleKeyBody);
            return true;
        }();
        Q_UNUSED(factoryInstalled);
        // The base constructor may have cached Qt's default editable interface.
        if (auto *iface = QAccessible::queryAccessibleInterface(this);
            iface && iface->textInterface())
            QAccessible::deleteAccessibleInterface(QAccessible::uniqueId(iface));
        setObjectName("keyBody");
        setUndoRedoEnabled(false);
        setAcceptDrops(false);
        setTabChangesFocus(true);
        setFixedHeight(fontMetrics().height() * 5 + 12);
        setAccessibleName(UiText::tr("Private key"));
        showBody(false);
        connect(this, &QPlainTextEdit::textChanged, this, [this] {
            const int previous = mask;
            do {
                mask = QRandomGenerator::global()->bounded(8, 17);
            } while (mask == previous);
            viewport()->update();
        });
    }
    void showBody(bool show) {
        revealed = show;
        setContextMenuPolicy(show ? Qt::DefaultContextMenu : Qt::NoContextMenu);
        setVerticalScrollBarPolicy(show ? Qt::ScrollBarAsNeeded : Qt::ScrollBarAlwaysOff);
        setInputMethodHints(show ? Qt::ImhNone
                                 : Qt::ImhHiddenText | Qt::ImhSensitiveData | Qt::ImhNoPredictiveText);
        ensureCursorVisible();
        viewport()->update();
    }
};

class KeyEye final : public QToolButton {
    void paintEvent(QPaintEvent *event) override {
        QToolButton::paintEvent(event);
        QPainter p(this);
        p.setRenderHint(QPainter::Antialiasing);
        p.translate(rect().center());
        p.setPen(QPen(palette().color(QPalette::ButtonText), 1.6, Qt::SolidLine, Qt::RoundCap));
        QPainterPath eye;
        eye.moveTo(-9, 0);
        eye.quadTo(0, -11, 9, 0);
        eye.quadTo(0, 11, -9, 0);
        p.drawPath(eye);
        p.drawEllipse(QPointF(), 2.5, 2.5);
        if (isChecked())
            p.drawLine(-8, -8, 8, 8);
    }

  public:
    KeyEye() {
        setObjectName("showKey");
        setCheckable(true);
        setFixedSize(30, 28);
    }
};

class SignIn final : public QDialog {
    QLineEdit *user;
    SecretEdit *secret;
    QPushButton *toggle, *submit;
    QCheckBox *remember, *automatic;
    QComboBox *saved;
    QPushButton *unlock;
    KeyBody *body;
    KeyEye *eye;
    QLabel *limitWarning;
    QString file;

    void validate() {
        const bool hasKey = !file.isEmpty() || !body->document()->isEmpty();
        const bool tooLong = secret->isTooLong();
        limitWarning->setVisible(tooLong && saved->currentIndex() == 0);
        submit->setEnabled(
            saved->currentIndex() > 0 ||
            (!tooLong && !user->text().trimmed().isEmpty() &&
             (toggle->isChecked() ? hasKey : !remember->isChecked() || !secret->text().isEmpty())));
        eye->setEnabled(!body->document()->isEmpty());
    }
    void clearKey() {
        eye->setChecked(false);
        file.clear();
        body->clear();
        body->setPlaceholderText(UiText::tr("Type or paste a private key"));
        secret->setText({});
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
        form->addRow(label, secret);
        limitWarning = new QLabel(UiText::tr("Password or passphrase exceeds the 4,096-character limit."), this);
        limitWarning->setWordWrap(true);
        limitWarning->hide();
        form->addRow(QString(), limitWarning);
        const int passwordWidth = label->sizeHint().width();
        label->setText(UiText::tr("Key passphrase"));
        label->setMinimumWidth(qMax(passwordWidth, label->sizeHint().width()));

        toggle = new QPushButton(UiText::tr("SSH key"));
        toggle->setObjectName("keyMode");
        toggle->setCheckable(true);
        toggle->setAutoDefault(false);
        auto left = new QHBoxLayout;
        left->addWidget(toggle);
        left->addWidget(saved, 1);
        left->addWidget(unlock);
        left->addStretch();
        form->addRow(left);
        auto keys = new QVBoxLayout;
        auto editor = new QHBoxLayout;
        body = new KeyBody;
        eye = new KeyEye;
        editor->addWidget(body, 1);
        editor->addWidget(eye, 0, Qt::AlignTop);
        keys->addLayout(editor);
        auto row = new QHBoxLayout;
        auto browse = new QPushButton(UiText::tr("Choose key file…"));
        auto paste = new QPushButton(UiText::tr("Paste private key"));
        paste->setObjectName("pasteKey");
        for (auto button : {browse, paste}) {
            button->setAutoDefault(false);
            row->addWidget(button);
        }
        keys->addLayout(row);
        form->addRow(keys);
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
        connect(secret, &QLineEdit::textChanged, this, [this] { validate(); });
        connect(saved, &QComboBox::currentIndexChanged, this, [this](int index) {
            const bool useSaved = index > 0;
            remember->setChecked(false);
            secret->setText({});
            user->clear();
            user->setEnabled(!useSaved);
            secret->setEnabled(!useSaved);
            toggle->setEnabled(!useSaved);
            remember->setEnabled(!useSaved);
            if (useSaved)
                user->setText(saved->currentText());
            validate();
        });
        auto box = buttons(*this, *form);
        submit = box->button(QDialogButtonBox::Ok);
        submit->setText(UiText::tr("Sign in"));
        submit->setDefault(true);

        auto reveal = [this](bool show) {
            body->showBody(show);
            eye->setToolTip(show ? UiText::tr("Hide private key") : UiText::tr("Show private key"));
            eye->setAccessibleName(eye->toolTip());
        };
        connect(eye, &QToolButton::toggled, this, reveal);
        reveal(false);
        auto switchMode = [this, form, keys, label](bool useKey) {
            clearKey();
            form->setRowVisible(keys, useKey);
            remember->setChecked(false);
            remember->setVisible(!useKey);
            automatic->setVisible(!useKey);
            saved->setVisible(!useKey && saved->count() > 1);
            unlock->setVisible(!useKey && unlock->property("available").toBool());
            label->setText(useKey ? UiText::tr("Key passphrase") : UiText::tr("Password"));
            secret->setAccessibleName(label->text());
            secret->setPlaceholderText(useKey ? UiText::tr("Optional") : QString());
            toggle->setIcon(
                style()->standardIcon(useKey ? QStyle::SP_ArrowDown : QStyle::SP_ArrowRight));
            validate();
            if (isVisible()) {
                form->activate();
                if (useKey)
                    body->setFocus();
                else
                    secret->setFocus();
            }
        };
        connect(toggle, &QPushButton::toggled, this, switchMode);
        connect(user, &QLineEdit::textChanged, this, &SignIn::validate);
        connect(body, &QPlainTextEdit::textChanged, this, [this] {
            if (body->document()->isEmpty())
                eye->setChecked(false);
            else if (!file.isEmpty()) {
                file.clear();
                secret->setText({});
                body->setPlaceholderText(UiText::tr("Type or paste a private key"));
            }
            validate();
        });
        connect(browse, &QPushButton::clicked, this, [this] {
            const auto path = chooseLocalPath(this, UiText::tr("Choose a private key"));
            if (!path.isEmpty() && isVisible())
                chooseFile(path);
        });
        connect(paste, &QPushButton::clicked, this, [this] {
            QString text;
            if (!readClipboardText(this, text, KeyBody::maxPasteBytes) || text.isEmpty() ||
                !KeyBody::fitsPaste(text))
                return;
            if (!body->document()->isEmpty())
                secret->setText({});
            eye->setChecked(false);
            body->setPlainText(text);
        });
        switchMode(false);
    }
    ~SignIn() override {
        disconnect(secret, nullptr, this, nullptr);
        clearKey();
    }
    void chooseFile(const QString &path) {
        if (!toggle->isChecked())
            return;
        if (!file.isEmpty() || !body->document()->isEmpty())
            clearKey();
        file = path;
        body->setPlaceholderText(UiText::tr("File: %1").arg(QFileInfo(path).fileName()));
        validate();
    }
    bool authenticate(Accounts &access, Core &core, Token id) {
        auto &vault = *access.vault;
        if (vault.use_account(core, id, 0))
            return true;
        auto refresh = [&] {
            setProperty("accountDialog", vault.unlocked());
            while (saved->count() > 1)
                saved->removeItem(1);
            for (const auto &profile : vault.choices(core, id))
                saved->addItem(qs(profile.user), QVariant::fromValue<qulonglong>(profile.id));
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
            if (!remember->isChecked() || toggle->isChecked())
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
        bool sent;
        if (toggle->isChecked()) {
            auto key = (file.isEmpty() ? body->toPlainText() : file).toUtf8();
            sent = core.login_key(id, rs(user->text()), rust::String(key.constData(), key.size()),
                                  !file.isEmpty(), std::move(pass));
            key.fill(0);
        } else {
            sent = core.login(id, rs(user->text()), std::move(pass));
        }
        clearKey();
        return sent;
    }
};
