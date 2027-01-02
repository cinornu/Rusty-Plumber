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

inline bool shouldShowUpdateAction(bool floating, int state, bool canSelfInstall) {
    return !floating && (state == 3 || state == 4 || (state == 5 && canSelfInstall));
}

inline bool shouldAutoPromptUpdate(const QString &ver, qint64 lastCheck,
                                   const QString &skippedVer, const QString &promptedVer,
                                   qint64 promptedCheck) {
    if (ver.isEmpty() || ver == skippedVer)
        return false;
    return !(ver == promptedVer && lastCheck == promptedCheck);
}

inline bool tryCommitSkippedVersion(QJsonObject &config, const QString &ver, qint64 lastCheck,
                                    QString &promptedVer, qint64 &promptedCheck,
                                    const std::function<void(const QJsonObject &)> &persist) {
    QJsonObject nextCfg = config;
    nextCfg["update_skipped_version"] = ver;
    try {
        persist(nextCfg);
    } catch (const std::exception &) {
        return false;
    }
    config = nextCfg;
    promptedVer = ver;
    promptedCheck = lastCheck;
    return true;
}

enum class UpdateRestartChoice { Cancel, CloseAndUpdate, UpdateOnExit };

inline UpdateRestartChoice confirmUpdateRestart(QWidget *parent, const QString &availableVer,
                                                int openSessions, int activeTransfers) {
    if (openSessions <= 0 && activeTransfers <= 0)
        return UpdateRestartChoice::CloseAndUpdate;
    QDialog d(parent);
    d.setObjectName("updateRestartDialog");
    d.setWindowTitle(UiText::tr("Update", "update"));
    d.setMinimumWidth(420);
    auto *layout = new QVBoxLayout(&d);
    layout->setContentsMargins(18, 16, 18, 16);
    layout->setSpacing(10);

    auto *msg = new QLabel(
        UiText::tr("To apply update v%1, the app must restart.\n%2 open session(s) will be closed "
                   "and unsaved logs will be discarded.")
            .arg(availableVer)
            .arg(openSessions),
        &d);
    msg->setObjectName("updateRestartMessage");
    msg->setTextFormat(Qt::PlainText);
    msg->setWordWrap(true);
    layout->addWidget(msg);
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
    d.setWindowTitle(UiText::tr("Update available", "update"));
    d.setMinimumWidth(480);

    auto *layout = new QVBoxLayout(&d);
    layout->setContentsMargins(18, 16, 18, 16);
    layout->setSpacing(10);

    const QString availableVer = qs(initial.available_version);
    const QString curVer =
        initial.current_version.empty() ? qApp->applicationVersion() : qs(initial.current_version);
    const QString releaseUrl = qs(initial.release_url);
    const bool canSelfInstall = initial.can_self_install;

    auto *heading =
        new QLabel(UiText::tr("Rusty Plumber v%1 is available.").arg(availableVer), &d);
    heading->setObjectName("updateDialogHeading");
    heading->setTextFormat(Qt::PlainText);
    heading->setStyleSheet(QStringLiteral("font-weight: 700; font-size: 14px;"));
    layout->addWidget(heading);

    QString metaText = initial.package_size > 0
                           ? UiText::tr("Current: v%1 · New: v%2 (%3)")
                                 .arg(curVer, availableVer,
                                      formatUpdatePackageSize(initial.package_size))
                           : UiText::tr("Current: v%1 · New: v%2").arg(curVer, availableVer);
    auto *metaLabel = new QLabel(metaText, &d);
    metaLabel->setObjectName("updateDialogMeta");
    metaLabel->setTextFormat(Qt::PlainText);
    layout->addWidget(metaLabel);

    auto *hintLabel = new QLabel(
        canSelfInstall ? UiText::tr("When updating, the app downloads the package, closes, applies "
                                    "the new version, and restarts.")
                       : UiText::tr("Automatic updates are not supported in this environment. "
                                    "Please download and apply the file manually."),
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
        canSelfInstall ? UiText::tr("Update now") : UiText::tr("Download", "update"),
        QDialogButtonBox::AcceptRole);
    primaryBtn->setObjectName(canSelfInstall ? "updateDialogNow" : "updateDialogDownload");
    auto *laterBtn = box->addButton(UiText::tr("Later", "update"), QDialogButtonBox::RejectRole);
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
    bool cancelledDownload = false;
    bool downloadingUi = false;

    auto setDownloadingUi = [&](bool downloading) {
        downloadingUi = downloading;
        if (downloading) {
            statusLabel->setText(UiText::tr("Downloading and verifying package..."));
            statusLabel->show();
            bar->show();
            primaryBtn->setEnabled(false);
            skipBtn->setEnabled(false);
            laterBtn->setText(UiText::tr("Cancel"));
        } else {
            bar->hide();
            primaryBtn->setEnabled(true);
            skipBtn->setEnabled(true);
            laterBtn->setText(UiText::tr("Later", "update"));
        }
    };

    auto handleStaged = [&] {
        if (handlingStaged)
            return;
        handlingStaged = true;
        poll->stop();
        bar->hide();
        downloadingUi = false;
        laterBtn->setText(UiText::tr("Later", "update"));
        statusLabel->setText(
            UiText::tr("Package verification complete. Closing the app to apply the update."));
        statusLabel->show();
        const auto counts = activeCounts ? activeCounts() : std::pair<int, int>{0, 0};
        const auto choice = confirmUpdateRestart(&d, availableVer, counts.first, counts.second);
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
            setDownloadingUi(true);
        } else if (st.state == 5) {
            handleStaged();
        } else if (st.state == 6) {
            poll->stop();
            setDownloadingUi(false);
            statusLabel->setText(
                UiText::tr("Update failed: %1").arg(translatedMessage(qs(st.detail))));
            statusLabel->show();
        } else if (!st.busy) {
            poll->stop();
            setDownloadingUi(false);
        }
    };
    QObject::connect(poll, &QTimer::timeout, &d, syncProgress);

    if (initial.state == 4) {
        setDownloadingUi(true);
        poll->start();
    } else if (initial.state == 5 && canSelfInstall) {
        statusLabel->setText(UiText::tr("Ready to apply on exit: v%1").arg(availableVer));
        statusLabel->show();
    }

    QObject::connect(primaryBtn, &QPushButton::clicked, &d, [&] {
        if (!canSelfInstall) {
            if (!isTrustedReleaseTagUrl(releaseUrl)) {
                statusLabel->setText(UiText::tr("Update failed: %1").arg(releaseUrl));
                statusLabel->show();
                return;
            }
            if (allowExternalOpen && !QDesktopServices::openUrl(QUrl(releaseUrl))) {
                statusLabel->setText(UiText::tr("Update failed: %1").arg(releaseUrl));
                statusLabel->show();
                return;
            }
            outcome = UpdateDialogOutcome::OpenedDownload;
            d.accept();
            return;
        }
        const auto cur = updater.status();
        if (cur.available_version != initial.available_version) {
            poll->stop();
            setDownloadingUi(false);
            statusLabel->setText(UiText::tr("Update failed: %1").arg(qs(cur.available_version)));
            statusLabel->show();
            return;
        }
        if (cur.state == 5) {
            handleStaged();
            return;
        }
        if (updater.download_update()) {
            setDownloadingUi(true);
            poll->start();
        } else {
            const auto errSt = updater.status();
            statusLabel->setText(
                UiText::tr("Update failed: %1").arg(translatedMessage(qs(errSt.detail))));
            statusLabel->show();
        }
    });
    QObject::connect(laterBtn, &QPushButton::clicked, &d, [&] {
        outcome = UpdateDialogOutcome::Later;
        if (downloadingUi) {
            const auto st = updater.status();
            if (st.state == 4 ||
                (st.state == 5 && st.available_version == initial.available_version)) {
                cancelledDownload = true;
                if (!updater.cancel_staged_update()) {
                    cancelledDownload = false;
                    poll->stop();
                    setDownloadingUi(false);
                    statusLabel->setText(
                        UiText::tr("Update failed: %1")
                            .arg(translatedMessage(qs(updater.status().detail))));
                    statusLabel->show();
                    return;
                }
            }
        }
        d.reject();
    });
    QObject::connect(skipBtn, &QPushButton::clicked, &d, [&] {
        outcome = UpdateDialogOutcome::SkipVersion;
        d.reject();
    });
    QObject::connect(&d, &QDialog::rejected, &d, [&] {
        if (!cancelledDownload && downloadingUi && outcome == UpdateDialogOutcome::Later) {
            const auto st = updater.status();
            if (st.state == 4 ||
                (st.state == 5 && st.available_version == initial.available_version)) {
                cancelledDownload = true;
                if (!updater.cancel_staged_update()) {
                    QMessageBox::warning(
                        parent, UiText::tr("Update", "update"),
                        UiText::tr("Update failed: %1")
                            .arg(translatedMessage(qs(updater.status().detail))));
                }
            }
        }
    });

    d.exec();
    return outcome;
}
