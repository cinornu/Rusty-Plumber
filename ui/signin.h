#pragma once
#include "dialogs.h"

class KeyBody final : public QPlainTextEdit {
    bool revealed = false;
    int mask = 0;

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

  public:
    KeyBody() {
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
    KeyBody *body;
    KeyEye *eye;
    QString file;

    void validate() {
        const bool hasKey = !file.isEmpty() || !body->document()->isEmpty();
        submit->setEnabled(!user->text().trimmed().isEmpty() && (!toggle->isChecked() || hasKey));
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
        auto destination = new QLabel(address);
        destination->setTextFormat(Qt::PlainText);
        form->addRow(UiText::tr("Destination"), destination);
        user = new QLineEdit;
        user->setObjectName("username");
        user->setMaxLength(256);
        form->addRow(UiText::tr("Username"), user);
        secret = new SecretEdit;
        secret->setObjectName("secret");
        secret->setMaxLength(4096);
        auto label = new QLabel;
        const auto metrics = label->fontMetrics();
        label->setMinimumWidth(qMax(metrics.horizontalAdvance(UiText::tr("Password")),
                                    metrics.horizontalAdvance(UiText::tr("Key passphrase"))));
        form->addRow(label, secret);

        toggle = new QPushButton(UiText::tr("SSH key"));
        toggle->setObjectName("keyMode");
        toggle->setCheckable(true);
        toggle->setAutoDefault(false);
        auto left = new QHBoxLayout;
        left->addWidget(toggle);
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
            label->setText(useKey ? UiText::tr("Key passphrase") : UiText::tr("Password"));
            secret->setAccessibleName(label->text());
            secret->setPlaceholderText(useKey ? UiText::tr("Optional") : QString());
            toggle->setIcon(
                style()->standardIcon(useKey ? QStyle::SP_ArrowDown : QStyle::SP_ArrowRight));
            validate();
            if (isVisible()) {
                adjustSize();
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
            const auto path = QFileDialog::getOpenFileName(this, UiText::tr("Choose a private key"));
            if (!path.isEmpty() && isVisible())
                chooseFile(path);
        });
        connect(paste, &QPushButton::clicked, this, [this] {
            const auto text = QApplication::clipboard()->text();
            if (text.isEmpty())
                return;
            if (!body->document()->isEmpty())
                secret->setText({});
            eye->setChecked(false);
            body->setPlainText(text);
        });
        switchMode(false);
    }
    ~SignIn() override { clearKey(); }
    void chooseFile(const QString &path) {
        if (!toggle->isChecked())
            return;
        if (!file.isEmpty() || !body->document()->isEmpty())
            clearKey();
        file = path;
        body->setPlaceholderText(UiText::tr("File: %1").arg(QFileInfo(path).fileName()));
        validate();
    }
    bool sendLogin(Core &core, Token id) {
        if (!submit->isEnabled())
            return false;
        auto bytes = secret->text().toUtf8();
        rust::String pass(bytes.constData(), bytes.size());
        bytes.fill(0);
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
