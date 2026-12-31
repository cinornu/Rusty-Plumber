#pragma once
#include "keyedit.h"

struct DirectKeyAuth {
    bool active = false;
    bool remember = false;
    bool automatic = false;
    QString user;
    QByteArray key;
    QByteArray passphrase;
    void clear() {
        active = remember = automatic = false;
        if (!user.isEmpty())
            user.fill(QChar(0));
        user.clear();
        key.fill(0);
        key.clear();
        passphrase.fill(0);
        passphrase.clear();
    }
    ~DirectKeyAuth() { clear(); }
};

class NewSessionDialog final : public QDialog {
    QLineEdit *target;
    QSpinBox *number;
    QCheckBox *sftpBox;
    QFrame *hintBox;
    QToolButton *toggleBtn;
    QFrame *keyPanel;
    QLineEdit *keyUser;
    QPushButton *keyBrowse;
    KeyBody *keyBody;
    KeyEye *keyEye;
    SecretEdit *keyPass;
    QLabel *limitWarning;
    QCheckBox *saveAccount;
    QCheckBox *autoLogin;
    QPushButton *okButton;
    bool expanded = false;

    void validate() {
        const bool tooLong = keyPass->isTooLong();
        limitWarning->setVisible(expanded && tooLong);
        keyEye->setEnabled(!keyBody->document()->isEmpty());
        if (expanded) {
            okButton->setEnabled(!tooLong && !target->text().trimmed().isEmpty() &&
                                 !keyUser->text().trimmed().isEmpty() &&
                                 !keyBody->document()->isEmpty());
        } else {
            okButton->setEnabled(true);
        }
    }

    void setExpanded(bool on) {
        expanded = on;
        keyPanel->setVisible(on);
        hintBox->setVisible(on);
        toggleBtn->setText(on ? QStringLiteral("<") : QStringLiteral(">"));
        toggleBtn->setToolTip(on ? UiText::tr("Close SSH key connection panel")
                                 : UiText::tr("Open SSH key connection panel"));
        toggleBtn->setAccessibleName(toggleBtn->toolTip());
        toggleBtn->setProperty("expanded", on);
        toggleBtn->style()->unpolish(toggleBtn);
        toggleBtn->style()->polish(toggleBtn);
        validate();
        if (layout())
            layout()->activate();
        const QSize targetSize = on ? QSize(760, qMax(480, sizeHint().height()))
                                    : QSize(405, qMax(224, sizeHint().height()));
        setMinimumSize(on ? QSize(720, 440) : QSize(405, 224));
        resize(targetSize);
        if (on && isVisible())
            keyUser->setFocus();
    }

  public:
    explicit NewSessionDialog(QWidget *parent = nullptr) : QDialog(parent) {
        setObjectName("newSessionDialog");
        setWindowTitle(UiText::tr("New SSH connection"));

        auto root = new QHBoxLayout(this);
        root->setContentsMargins(0, 0, 0, 0);
        root->setSpacing(0);

        // Left pane (~375px wide -> ~405px total with 30px toggle strip)
        const QColor winCol = palette().color(QPalette::Window);
        const QColor baseCol = palette().color(QPalette::Base);
        const QColor borderCol = palette().color(QPalette::Mid);
        const QColor mutedCol = palette().color(QPalette::PlaceholderText);

        auto leftPane = new QWidget(this);
        leftPane->setObjectName("newSessionLeft");
        leftPane->setMinimumWidth(375);
        auto leftLayout = new QVBoxLayout(leftPane);
        leftLayout->setContentsMargins(20, 16, 20, 18);
        leftLayout->setSpacing(12);

        auto leftTitle = new QLabel(UiText::tr("New SSH connection"), leftPane);
        leftTitle->setStyleSheet(QStringLiteral("font-weight: 700; font-size: 14px;"));
        leftLayout->addWidget(leftTitle);

        auto form = new QFormLayout;
        form->setSpacing(12);
        form->setFieldGrowthPolicy(QFormLayout::ExpandingFieldsGrow);

        target = new QLineEdit(leftPane);
        target->setObjectName("newSessionHost");
        target->setPlaceholderText(QStringLiteral("server.example.org"));
        target->setMaxLength(253);
        target->setMinimumHeight(32);

        number = new QSpinBox(leftPane);
        number->setObjectName("newSessionPort");
        number->setRange(1, 65535);
        number->setValue(22);
        number->setMinimumWidth(110);
        number->setMinimumHeight(32);

        form->addRow(UiText::tr("Host"), target);
        form->addRow(UiText::tr("Port"), number);
        leftLayout->addLayout(form);

        // Hint box shown only in expanded SSH key mode
        hintBox = new QFrame(leftPane);
        hintBox->setObjectName("sshKeyHintBox");
        hintBox->setFrameShape(QFrame::StyledPanel);
        hintBox->setStyleSheet(
            QStringLiteral("QFrame#sshKeyHintBox { background: %1; border: 1px solid %2; "
                           "border-radius: 7px; }")
                .arg(baseCol.name(), borderCol.name()));
        auto hintLayout = new QVBoxLayout(hintBox);
        hintLayout->setContentsMargins(14, 12, 14, 12);
        hintLayout->setSpacing(6);
        auto hintTitle = new QLabel(UiText::tr("SSH key connection mode enabled"), hintBox);
        hintTitle->setObjectName("sshKeyHintTitle");
        hintTitle->setStyleSheet(
            QStringLiteral("color: %1; font-weight: 600; background: transparent; border: none;")
                .arg(Theme::accent.name()));
        auto hintBody = new QLabel(
            UiText::tr("After verifying the host key, authentication will be attempted directly "
                       "with the specified SSH private key without a separate sign-in prompt."),
            hintBox);
        hintBody->setObjectName("sshKeyHintBody");
        hintBody->setWordWrap(true);
        hintBody->setStyleSheet(
            QStringLiteral("color: %1; background: transparent; border: none;")
                .arg(mutedCol.name()));
        hintLayout->addWidget(hintTitle);
        hintLayout->addWidget(hintBody);
        hintBox->hide();
        leftLayout->addWidget(hintBox);

        leftLayout->addStretch(1);

        // Bottom row: SFTP checkbox on bottom-left, OK/Cancel on bottom-right
        auto bottomRow = new QHBoxLayout;
        bottomRow->setSpacing(12);
        sftpBox = new QCheckBox(UiText::tr("Connect SFTP"), leftPane);
        sftpBox->setObjectName("newSessionSftp");
        sftpBox->setChecked(true);
        bottomRow->addWidget(sftpBox, 0, Qt::AlignVCenter);
        bottomRow->addStretch(1);

        auto box = new QDialogButtonBox(QDialogButtonBox::Ok | QDialogButtonBox::Cancel, leftPane);
        okButton = box->button(QDialogButtonBox::Ok);
        okButton->setText(UiText::tr("OK"));
        okButton->setDefault(true);
        box->button(QDialogButtonBox::Cancel)->setText(UiText::tr("Cancel"));
        connect(box, &QDialogButtonBox::accepted, this, &QDialog::accept);
        connect(box, &QDialogButtonBox::rejected, this, &QDialog::reject);
        bottomRow->addWidget(box, 0, Qt::AlignVCenter);
        leftLayout->addLayout(bottomRow);

        root->addWidget(leftPane, 0);

        // Right vertical toggle strip (> / <)
        toggleBtn = new QToolButton(this);
        toggleBtn->setObjectName("sshKeyToggle");
        toggleBtn->setCheckable(true);
        toggleBtn->setAutoRaise(false);
        toggleBtn->setFixedWidth(30);
        toggleBtn->setSizePolicy(QSizePolicy::Fixed, QSizePolicy::Expanding);
        toggleBtn->setCursor(Qt::PointingHandCursor);
        toggleBtn->setStyleSheet(
            QStringLiteral(
                "QToolButton#sshKeyToggle { background: %1; color: %2; font-weight: 700; "
                "font-size: 14px; border: none; border-left: 1px solid %3; border-radius: 0px; }"
                "QToolButton#sshKeyToggle[expanded=\"true\"] { border-right: 1px solid %2; }"
                "QToolButton#sshKeyToggle:hover { background: %4; }")
                .arg(winCol.darker(108).name(), Theme::accent.name(), borderCol.name(),
                     winCol.lighter(115).name()));
        root->addWidget(toggleBtn, 0);

        // Right expandable SSH key panel
        keyPanel = new QFrame(this);
        keyPanel->setObjectName("sshKeyPanel");
        keyPanel->setMinimumWidth(355);
        keyPanel->setStyleSheet(
            QStringLiteral("QFrame#sshKeyPanel { background: %1; }").arg(baseCol.name()));
        auto rightLayout = new QVBoxLayout(keyPanel);
        rightLayout->setContentsMargins(20, 16, 20, 18);
        rightLayout->setSpacing(10);

        auto panelTitle = new QLabel(UiText::tr("SSH key connection"), keyPanel);
        panelTitle->setStyleSheet(
            QStringLiteral("color: %1; font-weight: 700; font-size: 14px;").arg(Theme::accent.name()));
        rightLayout->addWidget(panelTitle);

        auto userLabel = new QLabel(UiText::tr("Username"), keyPanel);
        rightLayout->addWidget(userLabel);
        keyUser = new QLineEdit(keyPanel);
        keyUser->setObjectName("newSessionKeyUser");
        keyUser->setMaxLength(256);
        keyUser->setMinimumHeight(32);
        keyUser->setPlaceholderText(UiText::tr("e.g., user, root"));
        rightLayout->addWidget(keyUser);

        auto keyHeader = new QHBoxLayout;
        keyHeader->setSpacing(8);
        auto keyLabel = new QLabel(UiText::tr("SSH private key (PEM / OpenSSH)"), keyPanel);
        keyBrowse = new QPushButton(UiText::tr("Load key file..."), keyPanel);
        keyBrowse->setObjectName("newSessionKeyBrowse");
        keyBrowse->setAutoDefault(false);
        keyHeader->addWidget(keyLabel);
        keyHeader->addStretch(1);
        keyHeader->addWidget(keyBrowse);
        rightLayout->addLayout(keyHeader);

        auto keyRow = new QHBoxLayout;
        keyRow->setSpacing(8);
        keyBody = new KeyBody;
        keyBody->setParent(keyPanel);
        keyBody->setObjectName("newSessionKeyBody");
        keyBody->setPlaceholderText(UiText::tr("Input is hidden."));
        keyEye = new KeyEye;
        keyEye->setParent(keyPanel);
        keyEye->setObjectName("newSessionKeyEye");
        keyRow->addWidget(keyBody, 1);
        keyRow->addWidget(keyEye, 0, Qt::AlignTop);
        rightLayout->addLayout(keyRow);

        auto passLabel = new QLabel(UiText::tr("Key passphrase (optional)"), keyPanel);
        rightLayout->addWidget(passLabel);
        keyPass = new SecretEdit;
        keyPass->setParent(keyPanel);
        keyPass->setObjectName("newSessionKeyPass");
        keyPass->setMinimumHeight(32);
        keyPass->setAccessibleName(passLabel->text());
        keyPass->setPlaceholderText(QString());
        rightLayout->addWidget(keyPass);

        limitWarning = new QLabel(
            UiText::tr("Password or passphrase exceeds the 4,096-character limit."), keyPanel);
        limitWarning->setWordWrap(true);
        limitWarning->hide();
        rightLayout->addWidget(limitWarning);

        saveAccount =
            new QCheckBox(UiText::tr("Save account (includes SSH key / encrypted)"), keyPanel);
        saveAccount->setObjectName("newSessionSaveAccount");
        saveAccount->setChecked(false);
        rightLayout->addWidget(saveAccount);

        autoLogin = new QCheckBox(UiText::tr("Automatic sign-in (when sole account)"), keyPanel);
        autoLogin->setObjectName("newSessionAutoLogin");
        autoLogin->setEnabled(false);
        rightLayout->addWidget(autoLogin);

        auto footerNote = new QLabel(
            UiText::tr("* When saved, this account is listed as 'SSH Key' under Security → SSH accounts."),
            keyPanel);
        footerNote->setWordWrap(true);
        footerNote->setStyleSheet(QStringLiteral("color: %1; font-size: 11px;").arg(mutedCol.name()));
        rightLayout->addWidget(footerNote);
        rightLayout->addStretch(1);

        root->addWidget(keyPanel, 1);

        auto reveal = [this](bool show) {
            keyBody->showBody(show);
            keyEye->setToolTip(show ? UiText::tr("Hide private key") : UiText::tr("Show private key"));
            keyEye->setAccessibleName(keyEye->toolTip());
        };
        connect(keyEye, &QToolButton::toggled, this, reveal);
        reveal(false);

        connect(toggleBtn, &QToolButton::toggled, this, &NewSessionDialog::setExpanded);
        connect(target, &QLineEdit::textChanged, this, &NewSessionDialog::validate);
        connect(keyUser, &QLineEdit::textChanged, this, &NewSessionDialog::validate);
        connect(keyBody, &QPlainTextEdit::textChanged, this, [this] {
            if (keyBody->document()->isEmpty())
                keyEye->setChecked(false);
            validate();
        });
        connect(keyPass, &QLineEdit::textChanged, this, &NewSessionDialog::validate);
        connect(saveAccount, &QCheckBox::toggled, this, [this](bool on) {
            autoLogin->setEnabled(on);
            if (!on)
                autoLogin->setChecked(false);
        });
        connect(keyBrowse, &QPushButton::clicked, this, [this] {
            if (loadKeyFileIntoBody(this, keyBody, keyEye))
                validate();
        });

        setExpanded(false);
        target->setFocus();
    }

    ~NewSessionDialog() override {
        disconnect(keyBody, nullptr, this, nullptr);
        disconnect(keyPass, nullptr, this, nullptr);
        disconnect(keyEye, nullptr, this, nullptr);
        keyEye->setChecked(false);
        keyBody->clear();
        keyPass->setText({});
    }

    QString host() const { return target->text().trimmed(); }
    int port() const { return number->value(); }
    bool sftpEnabled() const { return sftpBox->isChecked(); }
    bool useSshKey() const { return expanded; }

    void takeDirectKey(DirectKeyAuth &out) {
        out.clear();
        if (!expanded)
            return;
        out.active = true;
        out.remember = saveAccount->isChecked();
        out.automatic = out.remember && autoLogin->isChecked();
        out.user = keyUser->text().trimmed();
        auto key = keyBody->toPlainText();
        auto passphrase = keyPass->text();
        out.key = key.toUtf8();
        out.passphrase = passphrase.toUtf8();
        keyPass->setText({});
        passphrase.fill(QChar(0));
        keyEye->setChecked(false);
        keyBody->clear();
        key.fill(QChar(0));
    }
};
