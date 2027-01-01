#pragma once
#include "dialogs.h"
#include <QDesktopServices>
#include <QProgressBar>
#include <QUrl>

inline QString formatUpdatePackageSize(quint64 bytes) {
    if (bytes >= 1024ULL * 1024ULL)
        return QString::number(double(bytes) / (1024.0 * 1024.0), 'f', 1) + QStringLiteral(" MiB");
    if (bytes >= 1024ULL)
        return QString::number(double(bytes) / 1024.0, 'f', 1) + QStringLiteral(" KiB");
    return QString::number(bytes) + QStringLiteral(" B");
}

inline bool isTrustedReleaseTagUrl(const QString &url) {
    if (!url.startsWith(QStringLiteral("https://github.com/cinornu/Rusty-Plumber/releases/tag/v")))
        return false;
    for (const QChar ch : url) {
        if (ch.isSpace() || ch.unicode() < 0x21 || ch.unicode() == 0x7f)
            return false;
    }
    const QUrl parsed(url, QUrl::StrictMode);
    return parsed.isValid() && parsed.scheme() == QLatin1String("https") &&
           parsed.host() == QLatin1String("github.com");
}

enum class UpdateRestartChoice { Cancel, CloseAndUpdate, UpdateOnExit };

inline UpdateRestartChoice confirmUpdateRestart(QWidget *parent, int activeSessions,
                                                int activeTransfers) {
    if (activeSessions <= 0 && activeTransfers <= 0)
        return UpdateRestartChoice::CloseAndUpdate;
    QDialog d(parent);
    d.setObjectName("updateRestartDialog");
    d.setWindowTitle(UiText::tr("Update"));
    d.setMinimumWidth(420);
    auto *layout = new QVBoxLayout(&d);
    layout->setContentsMargins(18, 16, 18, 16);
    layout->setSpacing(10);

    auto *msg = new QLabel(
        UiText::tr("Updating now will close active sessions and restart Rusty Plumber."), &d);
    msg->setWordWrap(true);
    layout->addWidget(msg);

    if (activeSessions > 0) {
        auto *sessLbl = new QLabel(UiText::tr("Active sessions: %1").arg(activeSessions), &d);
        sessLbl->setObjectName("updateActiveSessions");
        sessLbl->setTextFormat(Qt::PlainText);
        layout->addWidget(sessLbl);
    }
    if (activeTransfers > 0) {
        auto *xferLbl =
            new QLabel(UiText::tr("Active file transfers: %1").arg(activeTransfers), &d);
        xferLbl->setObjectName("updateActiveTransfers");
        xferLbl->setTextFormat(Qt::PlainText);
        layout->addWidget(xferLbl);
    }

    layout->addSpacing(6);
    auto *box = new QDialogButtonBox(&d);
    auto *closeNowBtn =
        box->addButton(UiText::tr("Close and update"), QDialogButtonBox::AcceptRole);
    auto *onExitBtn =
        box->addButton(UiText::tr("Update on exit"), QDialogButtonBox::ActionRole);
    auto *cancelBtn = box->addButton(UiText::tr("Cancel"), QDialogButtonBox::RejectRole);
    closeNowBtn->setObjectName("updateCloseAndRestart");
    onExitBtn->setObjectName("updateOnExit");
    cancelBtn->setObjectName("updateRestartCancel");
    closeNowBtn->setAutoDefault(false);
    onExitBtn->setAutoDefault(false);
    cancelBtn->setDefault(true);
    cancelBtn->setFocus();
    layout->addWidget(box);

    UpdateRestartChoice choice = UpdateRestartChoice::Cancel;
    QObject::connect(closeNowBtn, &QPushButton::clicked, &d, [&] {
        choice = UpdateRestartChoice::CloseAndUpdate;
        d.accept();
    });
    QObject::connect(onExitBtn, &QPushButton::clicked, &d, [&] {
        choice = UpdateRestartChoice::UpdateOnExit;
        d.accept();
    });
    QObject::connect(cancelBtn, &QPushButton::clicked, &d, [&] {
        choice = UpdateRestartChoice::Cancel;
        d.reject();
    });
    d.exec();
    return choice;
}

enum class UpdateDialogOutcome { Later, SkipVersion, ApplyAndRelaunch, ApplyOnExit, OpenedDownload };

inline UpdateDialogOutcome showUpdateDialog(QWidget *parent, UpdateHub &updater,
                                            const UpdateStatus &initial,
                                            std::function<std::pair<int, int>()> activeCounts,
                                            bool allowExternalOpen = true) {
    QDialog d(parent);
    d.setObjectName("updateAvailableDialog");
    d.setWindowTitle(UiText::tr("Update available"));
    d.setMinimumWidth(480);

    auto *layout = new QVBoxLayout(&d);
    layout->setContentsMargins(18, 16, 18, 16);
    layout->setSpacing(10);

    const QString availableVer = qs(initial.available_version);
    const QString curVer =
        initial.current_version.empty() ? qApp->applicationVersion() : qs(initial.current_version);
    const QString releaseUrl = qs(initial.release_url);
    const bool canSelfInstall = initial.can_self_install;

    auto *heading = new QLabel(UiText::tr("New version: v%1").arg(availableVer), &d);
    heading->setObjectName("updateDialogHeading");
    heading->setTextFormat(Qt::PlainText);
    heading->setStyleSheet(QStringLiteral("font-weight: 700; font-size: 14px;"));
    layout->addWidget(heading);

    QString metaText = UiText::tr("Current version: v%1").arg(curVer);
    if (initial.package_size > 0) {
        metaText += QStringLiteral(" · ") +
                    UiText::tr("Package size: %1").arg(formatUpdatePackageSize(initial.package_size));
    }
    auto *metaLabel = new QLabel(metaText, &d);
    metaLabel->setObjectName("updateDialogMeta");
    metaLabel->setTextFormat(Qt::PlainText);
    layout->addWidget(metaLabel);

    auto *hintLabel = new QLabel(
        canSelfInstall ? UiText::tr("Updating now will download the update and restart Rusty Plumber.")
                       : UiText::tr("Open the GitHub Release page to download this version."),
        &d);
    hintLabel->setWordWrap(true);
    layout->addWidget(hintLabel);

    auto *notesTitle = new QLabel(UiText::tr("Release notes"), &d);
    notesTitle->setStyleSheet(QStringLiteral("font-weight: 600;"));
    layout->addWidget(notesTitle);

    auto *notesEdit = new QPlainTextEdit(&d);
    notesEdit->setObjectName("updateReleaseNotes");
    notesEdit->setReadOnly(true);
    notesEdit->setMinimumHeight(150);
    notesEdit->setMaximumHeight(240);
    const QString notesText = qs(initial.notes).trimmed();
    notesEdit->setPlainText(notesText.isEmpty() ? UiText::tr("No release notes available.")
                                                : notesText);
    layout->addWidget(notesEdit, 1);

    auto *statusLabel = new QLabel(&d);
    statusLabel->setObjectName("updateDialogStatus");
    statusLabel->setTextFormat(Qt::PlainText);
    statusLabel->setWordWrap(true);
    statusLabel->hide();
    layout->addWidget(statusLabel);

    auto *bar = new QProgressBar(&d);
    bar->setObjectName("updateDialogProgress");
    bar->setRange(0, 0);
    bar->setTextVisible(false);
    bar->setFixedHeight(10);
    bar->hide();
    layout->addWidget(bar);

    auto *box = new QDialogButtonBox(&d);
    auto *primaryBtn = box->addButton(
        canSelfInstall ? UiText::tr("Update now") : UiText::tr("Download"),
        QDialogButtonBox::AcceptRole);
    primaryBtn->setObjectName(canSelfInstall ? "updateDialogNow" : "updateDialogDownload");
    auto *laterBtn = box->addButton(UiText::tr("Later"), QDialogButtonBox::RejectRole);
    laterBtn->setObjectName("updateDialogLater");
    auto *skipBtn = box->addButton(UiText::tr("Skip this version"), QDialogButtonBox::ActionRole);
    skipBtn->setObjectName("updateDialogSkip");
    primaryBtn->setAutoDefault(false);
    skipBtn->setAutoDefault(false);
    laterBtn->setDefault(true);
    laterBtn->setFocus();
    layout->addWidget(box);

    UpdateDialogOutcome outcome = UpdateDialogOutcome::Later;
    auto *poll = new QTimer(&d);
    poll->setInterval(150);
    bool handlingStaged = false;

    auto handleStaged = [&] {
        if (handlingStaged)
            return;
        handlingStaged = true;
        poll->stop();
        bar->hide();
        statusLabel->setText(UiText::tr("Update ready. Restarting to apply..."));
        statusLabel->show();
        const auto counts = activeCounts ? activeCounts() : std::pair<int, int>{0, 0};
        const auto choice = confirmUpdateRestart(&d, counts.first, counts.second);
        if (choice == UpdateRestartChoice::CloseAndUpdate) {
            outcome = UpdateDialogOutcome::ApplyAndRelaunch;
            d.accept();
            return;
        }
        if (choice == UpdateRestartChoice::UpdateOnExit) {
            outcome = UpdateDialogOutcome::ApplyOnExit;
            d.accept();
            return;
        }
        handlingStaged = false;
        primaryBtn->setEnabled(true);
        skipBtn->setEnabled(true);
        statusLabel->setText(UiText::tr("Ready to apply on exit: v%1").arg(availableVer));
        statusLabel->show();
    };

    auto syncProgress = [&] {
        const auto st = updater.status();
        if (st.state == 4) {
            statusLabel->setText(UiText::tr("Downloading..."));
            statusLabel->show();
            bar->show();
            primaryBtn->setEnabled(false);
            skipBtn->setEnabled(false);
        } else if (st.state == 5) {
            handleStaged();
        } else if (st.state == 6) {
            poll->stop();
            bar->hide();
            statusLabel->setText(translatedMessage(qs(st.detail)));
            statusLabel->show();
            primaryBtn->setEnabled(true);
            skipBtn->setEnabled(true);
        } else if (!st.busy) {
            poll->stop();
            bar->hide();
            primaryBtn->setEnabled(true);
            skipBtn->setEnabled(true);
        }
    };
    QObject::connect(poll, &QTimer::timeout, &d, syncProgress);

    if (initial.state == 4) {
        statusLabel->setText(UiText::tr("Downloading..."));
        statusLabel->show();
        bar->show();
        primaryBtn->setEnabled(false);
        skipBtn->setEnabled(false);
        poll->start();
    } else if (initial.state == 5 && canSelfInstall) {
        statusLabel->setText(UiText::tr("Ready to apply on exit: v%1").arg(availableVer));
        statusLabel->show();
    }

    QObject::connect(primaryBtn, &QPushButton::clicked, &d, [&] {
        if (!canSelfInstall) {
            if (isTrustedReleaseTagUrl(releaseUrl) && allowExternalOpen)
                QDesktopServices::openUrl(QUrl(releaseUrl));
            outcome = UpdateDialogOutcome::OpenedDownload;
            d.accept();
            return;
        }
        const auto cur = updater.status();
        if (cur.state == 5 || initial.state == 5) {
            handleStaged();
            return;
        }
        if (updater.download_update()) {
            statusLabel->setText(UiText::tr("Downloading..."));
            statusLabel->show();
            bar->show();
            primaryBtn->setEnabled(false);
            skipBtn->setEnabled(false);
            poll->start();
        } else {
            const auto errSt = updater.status();
            if (!errSt.detail.empty()) {
                statusLabel->setText(translatedMessage(qs(errSt.detail)));
                statusLabel->show();
            }
        }
    });
    QObject::connect(laterBtn, &QPushButton::clicked, &d, [&] {
        outcome = UpdateDialogOutcome::Later;
        d.reject();
    });
    QObject::connect(skipBtn, &QPushButton::clicked, &d, [&] {
        outcome = UpdateDialogOutcome::SkipVersion;
        d.reject();
    });

    d.exec();
    return outcome;
}
