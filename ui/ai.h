#pragma once
#include "page.h"
#include <QJsonDocument>

inline QString aiMcpSnippet() {
    QJsonObject env;
    env["RP_AI_ENDPOINT"] = QStringLiteral("<PASTE_ENDPOINT>");
    env["RP_AI_PAIRING_CODE"] = QStringLiteral("<PASTE_PAIRING_CODE>");
    env["RP_AI_DESTINATION"] = QStringLiteral("external");

    QJsonObject server;
    server["command"] = QCoreApplication::applicationFilePath();
    server["args"] = QJsonArray{QStringLiteral("--mcp")};
    server["env"] = env;

    QJsonObject servers;
    servers["rusty-plumber"] = server;

    QJsonObject root;
    root["mcpServers"] = servers;
    return QString::fromUtf8(QJsonDocument(root).toJson(QJsonDocument::Indented));
}

inline void manageAiSharing(QWidget *parent, AiHub &hub, bool configEnabled = true) {
    QDialog d(parent);
    d.setObjectName("aiManageDialog");
    d.setProperty("aiDialog", true);
    d.setWindowTitle(UiText::tr("AI sharing"));
    d.setMinimumWidth(520);
    QVBoxLayout layout(&d);

    QFormLayout form;
    QLabel stateLabel;
    stateLabel.setTextFormat(Qt::PlainText);
    stateLabel.setWordWrap(true);
    form.addRow(UiText::tr("Status"), &stateLabel);

    QLineEdit endpointEdit;
    endpointEdit.setObjectName("aiEndpoint");
    endpointEdit.setReadOnly(true);
    QPushButton copyEndpoint(UiText::tr("Copy"));
    auto endpointRow = new QHBoxLayout;
    endpointRow->addWidget(&endpointEdit, 1);
    endpointRow->addWidget(&copyEndpoint);
    form.addRow(UiText::tr("Local endpoint"), endpointRow);

    QLineEdit pairingEdit;
    pairingEdit.setObjectName("aiPairingCode");
    pairingEdit.setReadOnly(true);
    pairingEdit.setEchoMode(QLineEdit::Password);
    QPushButton togglePairing(UiText::tr("Show"));
    QPushButton copyPairing(UiText::tr("Copy"));
    QPushButton regenPairing(UiText::tr("Regenerate"));
    auto pairingRow = new QHBoxLayout;
    pairingRow->addWidget(&pairingEdit, 1);
    pairingRow->addWidget(&togglePairing);
    pairingRow->addWidget(&copyPairing);
    pairingRow->addWidget(&regenPairing);
    form.addRow(UiText::tr("Pairing code"), pairingRow);

    QLabel regenNote(UiText::tr(
        "Regenerating the pairing code invalidates existing pairings and unused approvals."));
    regenNote.setWordWrap(true);
    form.addRow(QString(), &regenNote);

    QLineEdit localPairingEdit;
    localPairingEdit.setObjectName("aiLocalPairingCode");
    localPairingEdit.setReadOnly(true);
    localPairingEdit.setEchoMode(QLineEdit::Password);
    QPushButton toggleLocalPairing(UiText::tr("Show"));
    QPushButton copyLocalPairing(UiText::tr("Copy"));
    auto localPairingRow = new QHBoxLayout;
    localPairingRow->addWidget(&localPairingEdit, 1);
    localPairingRow->addWidget(&toggleLocalPairing);
    localPairingRow->addWidget(&copyLocalPairing);
    form.addRow(UiText::tr("Trusted local pairing code"), localPairingRow);

    QLabel trustNote(UiText::tr(
        "The default pairing code always requires external sharing consent. Use the trusted local "
        "pairing code only with local LLM tools that never transmit data externally."));
    trustNote.setWordWrap(true);
    form.addRow(QString(), &trustNote);

    QLabel countsLabel;
    countsLabel.setObjectName("aiCounts");
    countsLabel.setTextFormat(Qt::PlainText);
    form.addRow(UiText::tr("Activity"), &countsLabel);

    layout.addLayout(&form);

    QHBoxLayout actions;
    QPushButton retryBtn(UiText::tr("Retry"));
    retryBtn.setObjectName("aiRetry");
    retryBtn.setVisible(false);
    QPushButton revokeAll(UiText::tr("Stop all and revoke"));
    revokeAll.setObjectName("aiRevokeAll");
    QPushButton copyMcp(UiText::tr("Copy MCP config example"));
    copyMcp.setObjectName("aiCopyMcp");
    QPushButton closeBtn(UiText::tr("Close"));
    actions.addWidget(&retryBtn);
    actions.addWidget(&revokeAll);
    actions.addWidget(&copyMcp);
    actions.addStretch(1);
    actions.addWidget(&closeBtn);
    layout.addLayout(&actions);

    auto refresh = [&] {
        const auto st = hub.status();
        QString stateText;
        if (st.failed) {
            stateText = UiText::tr("Error");
            if (!st.detail.empty())
                stateText += QStringLiteral(" — ") + qs(st.detail);
        } else if (!st.enabled) {
            stateText = UiText::tr("Disabled");
        } else if (st.locked) {
            stateText = UiText::tr("Locked");
        } else {
            stateText = UiText::tr("Enabled");
        }
        if (stateLabel.text() != stateText)
            stateLabel.setText(stateText);
        const QString endpoint = qs(st.endpoint);
        if (endpointEdit.text() != endpoint)
            endpointEdit.setText(endpoint);
        const bool active = st.enabled && !st.locked;
        const QString code = active ? qs(hub.pairing_code()) : QString();
        if (pairingEdit.text() != code)
            pairingEdit.setText(code);
        if (!active || code.isEmpty()) {
            pairingEdit.setEchoMode(QLineEdit::Password);
            togglePairing.setText(UiText::tr("Show"));
        }
        const QString localCode = active ? qs(hub.local_pairing_code()) : QString();
        if (localPairingEdit.text() != localCode)
            localPairingEdit.setText(localCode);
        if (!active || localCode.isEmpty()) {
            localPairingEdit.setEchoMode(QLineEdit::Password);
            toggleLocalPairing.setText(UiText::tr("Show"));
        }
        const QString countsText = UiText::tr("Pending: %1 · Active approvals: %2 · Paired clients: %3")
                                       .arg(st.pending_count)
                                       .arg(st.active_grants)
                                       .arg(st.paired_clients);
        if (countsLabel.text() != countsText)
            countsLabel.setText(countsText);
        retryBtn.setVisible(st.failed && configEnabled);
        copyEndpoint.setEnabled(!st.endpoint.empty());
        togglePairing.setEnabled(active && !code.isEmpty());
        copyPairing.setEnabled(active && !code.isEmpty());
        regenPairing.setEnabled(active);
        toggleLocalPairing.setEnabled(active && !localCode.isEmpty());
        copyLocalPairing.setEnabled(active && !localCode.isEmpty());
    };

    QObject::connect(&copyEndpoint, &QPushButton::clicked, &d, [&] {
        if (!endpointEdit.text().isEmpty())
            QApplication::clipboard()->setText(endpointEdit.text());
    });
    QObject::connect(&togglePairing, &QPushButton::clicked, &d, [&] {
        const bool hidden = pairingEdit.echoMode() == QLineEdit::Password;
        pairingEdit.setEchoMode(hidden ? QLineEdit::Normal : QLineEdit::Password);
        togglePairing.setText(hidden ? UiText::tr("Hide") : UiText::tr("Show"));
    });
    QObject::connect(&copyPairing, &QPushButton::clicked, &d, [&] {
        const QString code = qs(hub.pairing_code());
        if (!code.isEmpty())
            QApplication::clipboard()->setText(code);
    });
    QObject::connect(&toggleLocalPairing, &QPushButton::clicked, &d, [&] {
        const bool hidden = localPairingEdit.echoMode() == QLineEdit::Password;
        localPairingEdit.setEchoMode(hidden ? QLineEdit::Normal : QLineEdit::Password);
        toggleLocalPairing.setText(hidden ? UiText::tr("Hide") : UiText::tr("Show"));
    });
    QObject::connect(&copyLocalPairing, &QPushButton::clicked, &d, [&] {
        const QString localCode = qs(hub.local_pairing_code());
        if (!localCode.isEmpty())
            QApplication::clipboard()->setText(localCode);
    });
    QObject::connect(&regenPairing, &QPushButton::clicked, &d, [&] {
        hub.regenerate_pairing_code();
        refresh();
    });
    QObject::connect(&retryBtn, &QPushButton::clicked, &d, [&] {
        if (!configEnabled)
            return;
        hub.set_enabled(true);
        refresh();
    });

    QObject::connect(&revokeAll, &QPushButton::clicked, &d, [&] {
        hub.revoke_all();
        refresh();
    });
    QObject::connect(&copyMcp, &QPushButton::clicked, &d, [&] {
        QApplication::clipboard()->setText(aiMcpSnippet());
    });
    QObject::connect(&closeBtn, &QPushButton::clicked, &d, &QDialog::accept);

    QTimer refreshTimer(&d);
    refreshTimer.setInterval(1000);
    QObject::connect(&refreshTimer, &QTimer::timeout, &d, refresh);
    refreshTimer.start();

    refresh();
    d.exec();
}

inline void reviewAiRequest(QWidget *parent, AiHub &hub, const AiPending &req,
                            const QList<Page *> &pages, Page *currentPage,
                            const QStringList &targetLabels = {}) {
    if (!hub.has_pending(req.request_id) || hub.status().locked)
        return;

    struct TargetEntry {
        QPointer<Page> page;
        Token id{};
        Phase phase = Phase::Online;
    };
    QDialog d(parent);
    d.setObjectName("aiApprovalDialog");
    d.setProperty("aiApprovalDialog", true);
    d.setWindowTitle(UiText::tr("Approve AI output request"));
    d.setMinimumWidth(620);

    QVBoxLayout layout(&d);
    QFormLayout info;
    auto *clientLabel = new QLabel(qs(req.client_name));
    clientLabel->setTextFormat(Qt::PlainText);
    info.addRow(UiText::tr("Client"), clientLabel);

    const QString destBadge = req.external
                                  ? UiText::tr("External / Cloud (separate consent required)")
                                  : UiText::tr("Local only");
    auto *destLabel = new QLabel(destBadge + QStringLiteral(" · ") + qs(req.destination));
    destLabel->setTextFormat(Qt::PlainText);
    destLabel->setWordWrap(true);
    if (req.external) {
        QPalette pal = destLabel->palette();
        pal.setColor(QPalette::WindowText, QColor("#d9534f"));
        destLabel->setPalette(pal);
        QFont f = destLabel->font();
        f.setBold(true);
        destLabel->setFont(f);
    }
    info.addRow(UiText::tr("Destination"), destLabel);

    auto *purposeLabel = new QLabel(qs(req.purpose));
    purposeLabel->setTextFormat(Qt::PlainText);
    purposeLabel->setWordWrap(true);
    info.addRow(UiText::tr("Purpose"), purposeLabel);

    QComboBox targetCombo;
    targetCombo.setObjectName("aiTargetSession");
    QVector<TargetEntry> targets;
    int defaultIndex = 0;
    for (int i = 0; i < pages.size(); ++i) {
        auto *p = pages.at(i);
        if (!p || p->locked)
            continue;
        const auto st = p->core->state();
        if (st.phase != Phase::Online && st.phase != Phase::Closed)
            continue;
        if (st.id.session == 0)
            continue;
        const int idx = targets.size();
        targets.push_back({QPointer<Page>(p), st.id, st.phase});
        const QString label = i < targetLabels.size() && !targetLabels.at(i).isEmpty()
                                  ? targetLabels.at(i)
                                  : p->address() + QStringLiteral(" (#%1.%2)")
                                                       .arg(st.id.session)
                                                       .arg(st.id.attempt);
        targetCombo.addItem(label);
        if (p == currentPage)
            defaultIndex = idx;
    }
    if (!targets.isEmpty())
        targetCombo.setCurrentIndex(defaultIndex);
    info.addRow(UiText::tr("Target session"), &targetCombo);

    QRadioButton scopeSelection(UiText::tr("Selected text"));
    QRadioButton scopeRecent(UiText::tr("Recent lines"));
    QSpinBox linesSpin;
    linesSpin.setRange(1, 500);
    linesSpin.setValue(qBound(1, int(req.lines), 500));
    auto *scopeRow = new QHBoxLayout;
    scopeRow->addWidget(&scopeSelection);
    scopeRow->addWidget(&scopeRecent);
    scopeRow->addWidget(&linesSpin);
    scopeRow->addStretch(1);
    info.addRow(UiText::tr("Output scope"), scopeRow);

    layout.addLayout(&info);

    QLabel scopeNote;
    scopeNote.setObjectName("aiScopeNote");
    scopeNote.setTextFormat(Qt::PlainText);
    scopeNote.setWordWrap(true);
    scopeNote.hide();
    layout.addWidget(&scopeNote);

    QLabel metaLabel;
    metaLabel.setObjectName("aiPreviewMeta");
    metaLabel.setTextFormat(Qt::PlainText);
    metaLabel.setWordWrap(true);
    layout.addWidget(&metaLabel);

    QPlainTextEdit editor;
    editor.setObjectName("aiPreviewText");
    editor.setMinimumHeight(220);
    layout.addWidget(&editor, 1);

    QHBoxLayout validationRow;
    QLabel validationLabel;
    validationLabel.setObjectName("aiValidationWarning");
    validationLabel.setTextFormat(Qt::PlainText);
    validationLabel.setWordWrap(true);
    {
        QPalette pal = validationLabel.palette();
        pal.setColor(QPalette::WindowText, QColor("#d9534f"));
        validationLabel.setPalette(pal);
    }
    validationLabel.hide();
    QPushButton applySanitizedBtn(UiText::tr("Apply cleanup"));
    applySanitizedBtn.setObjectName("aiApplySanitized");
    applySanitizedBtn.setAutoDefault(false);
    applySanitizedBtn.hide();
    validationRow.addWidget(&validationLabel, 1);
    validationRow.addWidget(&applySanitizedBtn);
    layout.addLayout(&validationRow);

    QLabel warningLabel(UiText::tr(
        "Automatic checks cannot remove every token or personal detail. Once approved, this copy "
        "can be read once within 60 seconds and cannot be recalled after delivery. The output is "
        "treated as data for analysis only."));
    warningLabel.setWordWrap(true);
    layout.addWidget(&warningLabel);

    QCheckBox consent(UiText::tr("I consent to sending this text copy to an external or cloud service."));
    consent.setObjectName("aiExternalConsent");
    consent.setChecked(false);
    if (req.external)
        layout.addWidget(&consent);

    QHBoxLayout btnRow;
    btnRow.addStretch(1);
    QPushButton approveBtn(UiText::tr("Approve (60s · 1 read)"));
    approveBtn.setObjectName("aiApprove");
    approveBtn.setAutoDefault(false);
    QPushButton denyBtn(UiText::tr("Deny"));
    denyBtn.setObjectName("aiDeny");
    denyBtn.setDefault(true);
    denyBtn.setAutoDefault(true);
    btnRow.addWidget(&approveBtn);
    btnRow.addWidget(&denyBtn);
    layout.addLayout(&btnRow);

    bool populating = false;
    bool approved = false;
    bool initialTruncated = false;

    auto currentEntry = [&]() -> const TargetEntry * {
        const int idx = targetCombo.currentIndex();
        if (idx < 0 || idx >= targets.size())
            return nullptr;
        return &targets[idx];
    };

    auto targetStillValid = [&](const TargetEntry *entry) {
        if (!entry || !entry->page || entry->page->locked)
            return false;
        const auto st = entry->page->core->state();
        return sameTarget(entry->id, st.id) && st.phase == entry->phase;
    };

    auto updateMetaAndButtons = [&] {
        const auto text = editor.toPlainText();
        const auto bytes = text.toUtf8().size();
        const auto check = ai_sanitize_text(rs(text), 500);
        const bool previewMismatch = check.truncated || (qs(check.text) != text);

        QStringList parts;
        parts << UiText::tr("%1 lines").arg(check.lines);
        parts << UiText::tr("%1 bytes").arg(bytes);
        if (initialTruncated || check.truncated)
            parts << UiText::tr("Truncated");
        if (check.sensitive_hint)
            parts << UiText::tr("Possible sensitive data detected");
        metaLabel.setText(parts.join(QStringLiteral(" · ")));

        const auto *entry = currentEntry();
        const bool targetValid = targetStillValid(entry);
        const bool hasText = !text.trimmed().isEmpty();
        const bool consentOk = !req.external || consent.isChecked();

        QString warning;
        bool canCleanup = false;
        if (!targetValid) {
            warning = UiText::tr("The selected session closed, locked, or changed. Approval is disabled.");
        } else if (check.truncated) {
            warning = UiText::tr("Edited text exceeds the 500-line or 64 KiB limit. Shorten or apply cleanup before approving.");
            canCleanup = true;
        } else if (previewMismatch) {
            warning = UiText::tr("Edited text contains unsupported control or escape sequences. Remove them or apply cleanup before approving.");
            canCleanup = true;
        }
        validationLabel.setText(warning);
        validationLabel.setVisible(!warning.isEmpty());
        applySanitizedBtn.setVisible(canCleanup);

        approveBtn.setEnabled(targetValid && !previewMismatch && hasText && consentOk);
    };

    auto resetConsentAndReload = [&] {
        if (req.external)
            consent.setChecked(false);
        populating = true;
        const auto *entry = currentEntry();
        initialTruncated = false;
        if (targetStillValid(entry)) {
            if (scopeSelection.isChecked()) {
                const auto sel = entry->page->term->selectedText();
                const auto ext = ai_sanitize_text(rs(sel), 500);
                editor.setPlainText(qs(ext.text));
                initialTruncated = ext.truncated;
            } else {
                const auto ext = entry->page->core->ai_recent_output(quint32(linesSpin.value()));
                editor.setPlainText(qs(ext.text));
                initialTruncated = ext.truncated;
            }
        } else {
            editor.clear();
        }
        populating = false;
        linesSpin.setEnabled(scopeRecent.isChecked());
        updateMetaAndButtons();
    };

    bool preferSelection = false;
    bool selectionFallback = false;
    if (qs(req.scope) == QStringLiteral("selection")) {
        if (const auto *entry = currentEntry();
            entry && entry->page && !entry->page->term->selectedText().isEmpty()) {
            preferSelection = true;
        } else {
            selectionFallback = true;
        }
    }
    scopeSelection.setChecked(preferSelection);
    scopeRecent.setChecked(!preferSelection);
    if (selectionFallback) {
        scopeNote.setText(
            UiText::tr("No text is selected in the target session; showing recent output instead."));
        scopeNote.show();
    }

    QObject::connect(&targetCombo, &QComboBox::currentIndexChanged, &d, [&] {
        scopeNote.hide();
        resetConsentAndReload();
    });
    QObject::connect(&scopeSelection, &QRadioButton::toggled, &d, [&] {
        scopeNote.hide();
        resetConsentAndReload();
    });
    QObject::connect(&linesSpin, &QSpinBox::valueChanged, &d, resetConsentAndReload);
    QObject::connect(&consent, &QCheckBox::toggled, &d, updateMetaAndButtons);
    QObject::connect(&editor, &QPlainTextEdit::textChanged, &d, [&] {
        if (!populating) {
            if (req.external)
                consent.setChecked(false);
            updateMetaAndButtons();
        }
    });
    QObject::connect(&applySanitizedBtn, &QPushButton::clicked, &d, [&] {
        const auto text = editor.toPlainText();
        const auto check = ai_sanitize_text(rs(text), 500);
        if (check.truncated)
            initialTruncated = true;
        if (req.external)
            consent.setChecked(false);
        populating = true;
        editor.setPlainText(qs(check.text));
        populating = false;
        updateMetaAndButtons();
    });
    QObject::connect(&approveBtn, &QPushButton::clicked, &d, [&] {
        const auto *entry = currentEntry();
        const auto text = editor.toPlainText();
        const auto check = ai_sanitize_text(rs(text), 500);
        const bool previewMismatch = check.truncated || (qs(check.text) != text);
        if (hub.status().locked || !hub.has_pending(req.request_id) ||
            !targetStillValid(entry) || previewMismatch || text.trimmed().isEmpty()) {
            updateMetaAndButtons();
            return;
        }
        const bool confirmed = !req.external || consent.isChecked();
        if (confirmed) {
            if (hub.approve(req.request_id, entry->id, rs(text), confirmed, initialTruncated,
                            entry->phase == Phase::Online)) {
                approved = true;
                d.accept();
            } else {
                QMessageBox::warning(
                    &d, UiText::tr("AI sharing"),
                    UiText::tr("Could not approve this request because the session closed, "
                               "locked, or expired."));
                d.reject();
            }
        } else {
            updateMetaAndButtons();
        }
    });
    QObject::connect(&denyBtn, &QPushButton::clicked, &d, &QDialog::reject);

    QTimer watchTimer(&d);
    watchTimer.setInterval(500);
    QObject::connect(&watchTimer, &QTimer::timeout, &d, [&] {
        if (!hub.has_pending(req.request_id) || hub.status().locked) {
            d.reject();
            return;
        }
        updateMetaAndButtons();
    });
    watchTimer.start();

    resetConsentAndReload();
    denyBtn.setFocus();
    d.exec();
    if (!approved && hub.has_pending(req.request_id))
        hub.deny(req.request_id);
}
