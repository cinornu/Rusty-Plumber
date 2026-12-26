#pragma once
#include "page.h"
#include <QFileDialog>
#include <QFileInfo>
#include <QJsonArray>
#include <QJsonDocument>
#include <QJsonObject>
#include <QJsonParseError>
#include <QPlainTextEdit>
#include <QRegularExpression>
#include <QSaveFile>
#include <functional>

inline bool isValidMcpServerKey(const QString &key) {
    static const QRegularExpression re(QStringLiteral("^[A-Za-z0-9._-]{1,64}$"));
    return re.match(key).hasMatch();
}

inline QJsonObject buildMcpServerEntry(const QString &endpoint, const QString &pairingCode,
                                       bool localDestination, const QString &clientName = {},
                                       const QString &dataDirRoot = {},
                                       bool customDataDir = false) {
    QJsonObject env;
    env["RP_AI_ENDPOINT"] =
        endpoint.isEmpty() ? QStringLiteral("<PASTE_ENDPOINT>") : endpoint;
    env["RP_AI_PAIRING_CODE"] =
        pairingCode.isEmpty() ? QStringLiteral("<PASTE_PAIRING_CODE>") : pairingCode;
    env["RP_AI_DESTINATION"] =
        localDestination ? QStringLiteral("local") : QStringLiteral("external");
    const QString trimmedClient = clientName.trimmed();
    if (!trimmedClient.isEmpty())
        env["RP_AI_CLIENT_NAME"] = trimmedClient;

    QJsonArray args{QStringLiteral("--mcp")};
    if (customDataDir && !dataDirRoot.isEmpty()) {
        args.append(QStringLiteral("--data-dir"));
        args.append(QDir::toNativeSeparators(dataDirRoot));
    }

    QJsonObject server;
    server["command"] = QDir::toNativeSeparators(QCoreApplication::applicationFilePath());
    server["args"] = args;
    server["env"] = env;
    return server;
}

inline bool mergeMcpConfigJson(const QString &existingText, const QString &serverKey,
                               const QJsonObject &entry, QString &mergedOut,
                               QString &errorOut) {
    const QString key = serverKey.trimmed();
    if (!isValidMcpServerKey(key)) {
        errorOut = UiText::tr(
            "Server key must be 1–64 characters using letters, digits, '.', '_' or '-'.");
        return false;
    }

    QJsonObject root;
    if (!existingText.trimmed().isEmpty()) {
        QJsonParseError pe{};
        const auto doc = QJsonDocument::fromJson(existingText.toUtf8(), &pe);
        if (pe.error != QJsonParseError::NoError) {
            errorOut =
                UiText::tr("Invalid JSON (offset %1): %2").arg(pe.offset).arg(pe.errorString());
            return false;
        }
        if (!doc.isObject()) {
            errorOut = UiText::tr("Top-level MCP configuration must be a JSON object.");
            return false;
        }
        root = doc.object();
    }

    QJsonObject servers;
    if (root.contains(QStringLiteral("mcpServers"))) {
        const auto existing = root.value(QStringLiteral("mcpServers"));
        if (!existing.isObject()) {
            errorOut = UiText::tr("Existing \"mcpServers\" field must be a JSON object.");
            return false;
        }
        servers = existing.toObject();
    }

    servers[key] = entry;
    root[QStringLiteral("mcpServers")] = servers;
    mergedOut = QString::fromUtf8(QJsonDocument(root).toJson(QJsonDocument::Indented));
    errorOut.clear();
    return true;
}

inline bool loadMcpConfigFile(const QString &path, QString &textOut, QString &errorOut) {
    const QFileInfo fi(path);
    if (fi.isSymLink() || QFileInfo(fi.absolutePath()).isSymLink()) {
        errorOut = UiText::tr("Refusing to read through a symbolic link.");
        return false;
    }
    if (!fi.exists() || !fi.isFile()) {
        errorOut = UiText::tr("Configuration file not found.");
        return false;
    }
    constexpr qint64 kMaxMcpFileBytes = 1024 * 1024;
    if (fi.size() > kMaxMcpFileBytes) {
        errorOut = UiText::tr("Configuration file is larger than 1 MiB.");
        return false;
    }
    QFile file(path);
    if (!file.open(QIODevice::ReadOnly)) {
        errorOut = UiText::tr("Could not open the configuration file.");
        return false;
    }
    const QByteArray bytes = file.read(kMaxMcpFileBytes + 1);
    if (bytes.size() > kMaxMcpFileBytes) {
        errorOut = UiText::tr("Configuration file is larger than 1 MiB.");
        return false;
    }
    textOut = QString::fromUtf8(bytes);
    errorOut.clear();
    return true;
}

inline bool saveMcpConfigFile(const QString &path, const QString &jsonText, QString &errorOut) {
    const QFileInfo fi(path);
    if (fi.isSymLink() || QFileInfo(fi.absolutePath()).isSymLink()) {
        errorOut = UiText::tr("Refusing to write through a symbolic link.");
        return false;
    }
    QSaveFile out(path);
    if (!out.open(QIODevice::WriteOnly | QIODevice::Truncate)) {
        errorOut = UiText::tr("Could not write to the configuration file.");
        return false;
    }
    const QByteArray bytes = jsonText.toUtf8();
    if (out.write(bytes) != bytes.size()) {
        out.cancelWriting();
        errorOut = UiText::tr("Could not save the configuration file.");
        return false;
    }
#ifndef Q_OS_WIN
    if (!out.setPermissions(QFileDevice::ReadOwner | QFileDevice::WriteOwner)) {
        out.cancelWriting();
        errorOut = UiText::tr("Could not set private permissions on the configuration file.");
        return false;
    }
#endif
    if (!out.commit()) {
        out.cancelWriting();
        errorOut = UiText::tr("Could not save the configuration file.");
        return false;
    }
    errorOut.clear();
    return true;
}

inline QString aiMcpSnippet() {
    QString out;
    QString err;
    mergeMcpConfigJson(QString(), QStringLiteral("rusty-plumber"),
                       buildMcpServerEntry({}, {}, false), out, err);
    return out;
}

inline bool isValidMcpClientName(const QString &name) {
    return name.size() <= 64 && !name.contains(QRegularExpression(QStringLiteral("[\\p{Cc}]")));
}

inline bool extractMcpProfileFromJson(const QString &jsonText, const QString &fallbackKey,
                                      bool fallbackLocal, const QString &fallbackClient,
                                      QString &serverKeyOut, bool &localOut, QString &clientOut,
                                      QString &errorOut) {
    serverKeyOut = fallbackKey.trimmed();
    localOut = fallbackLocal;
    clientOut = fallbackClient.trimmed();
    if (!isValidMcpServerKey(serverKeyOut)) {
        errorOut = UiText::tr(
            "Server key must be 1–64 characters using letters, digits, '.', '_' or '-'.");
        return false;
    }
    if (!isValidMcpClientName(clientOut)) {
        errorOut = UiText::tr(
            "RP_AI_CLIENT_NAME must be up to 64 characters without control characters.");
        return false;
    }
    if (jsonText.trimmed().isEmpty()) {
        errorOut.clear();
        return true;
    }
    QJsonParseError pe{};
    const auto doc = QJsonDocument::fromJson(jsonText.toUtf8(), &pe);
    if (pe.error != QJsonParseError::NoError) {
        errorOut =
            UiText::tr("Invalid JSON (offset %1): %2").arg(pe.offset).arg(pe.errorString());
        return false;
    }
    if (!doc.isObject()) {
        errorOut = UiText::tr("Top-level MCP configuration must be a JSON object.");
        return false;
    }
    const auto root = doc.object();
    if (root.contains(QStringLiteral("mcpServers"))) {
        const auto serversVal = root.value(QStringLiteral("mcpServers"));
        if (!serversVal.isObject()) {
            errorOut = UiText::tr("Existing \"mcpServers\" field must be a JSON object.");
            return false;
        }
        const auto servers = serversVal.toObject();
        QString matchedKey;
        if (servers.contains(serverKeyOut)) {
            matchedKey = serverKeyOut;
        } else if (servers.size() == 1 && isValidMcpServerKey(servers.keys().first())) {
            const auto candidate = servers.value(servers.keys().first()).toObject();
            if (candidate.value(QStringLiteral("env")).toObject().contains(
                    QStringLiteral("RP_AI_DESTINATION")))
                matchedKey = servers.keys().first();
        }
        if (!matchedKey.isEmpty() && servers.value(matchedKey).isObject()) {
            serverKeyOut = matchedKey;
            const auto env = servers.value(matchedKey).toObject().value(QStringLiteral("env")).toObject();
            if (env.contains(QStringLiteral("RP_AI_DESTINATION"))) {
                const auto destVal = env.value(QStringLiteral("RP_AI_DESTINATION"));
                const QString dest = destVal.isString() ? destVal.toString().trimmed() : QString();
                if (dest == QStringLiteral("local")) {
                    localOut = true;
                } else if (dest == QStringLiteral("external")) {
                    localOut = false;
                } else {
                    errorOut = UiText::tr("RP_AI_DESTINATION must be \"local\" or \"external\".");
                    return false;
                }
            }
            if (env.contains(QStringLiteral("RP_AI_CLIENT_NAME"))) {
                const auto cnVal = env.value(QStringLiteral("RP_AI_CLIENT_NAME"));
                if (!cnVal.isString()) {
                    errorOut = UiText::tr(
                        "RP_AI_CLIENT_NAME must be up to 64 characters without control characters.");
                    return false;
                }
                const QString cn = cnVal.toString().trimmed();
                if (!isValidMcpClientName(cn)) {
                    errorOut = UiText::tr(
                        "RP_AI_CLIENT_NAME must be up to 64 characters without control characters.");
                    return false;
                }
                clientOut = cn;
            }
        }
    }
    errorOut.clear();
    return true;
}

inline void configureMcpJson(QWidget *parent, AiHub &hub, const QString &dataDirRoot = {},
                             bool customDataDir = false, QJsonObject *config = nullptr,
                             std::function<bool()> saveConfig = {}) {
    QDialog d(parent);
    d.setObjectName("aiMcpDialog");
    d.setProperty("aiDialog", true);
    d.setWindowTitle(UiText::tr("MCP JSON setup"));
    d.setMinimumWidth(560);
    QVBoxLayout layout(&d);

    QLabel stateNote;
    stateNote.setObjectName("aiMcpStateNote");
    stateNote.setTextFormat(Qt::PlainText);
    stateNote.setWordWrap(true);
    layout.addWidget(&stateNote);

    const QString initialKey =
        (config && isValidMcpServerKey((*config)["ai_mcp_server_key"].toString()))
            ? (*config)["ai_mcp_server_key"].toString()
            : QStringLiteral("rusty-plumber");
    const bool initialLocal = config ? (*config)["ai_mcp_local_destination"].toBool(false) : false;
    const QString initialClient =
        config ? (*config)["ai_mcp_client_name"].toString().trimmed() : QString();
    bool applied = config ? (*config)["ai_mcp_applied"].toBool(false) : false;

    QFormLayout form;
    QComboBox destCombo;
    destCombo.setObjectName("aiMcpDestination");
    destCombo.addItem(UiText::tr("External / Cloud (always asks consent)"), false);
    destCombo.addItem(UiText::tr("Trusted local LLM only"), true);
    destCombo.setCurrentIndex(initialLocal ? 1 : 0);
    form.addRow(UiText::tr("Destination mode"), &destCombo);

    QLineEdit serverKeyEdit(initialKey);
    serverKeyEdit.setObjectName("aiMcpServerKey");
    serverKeyEdit.setMaxLength(64);
    form.addRow(UiText::tr("Server key"), &serverKeyEdit);

    QLineEdit clientEdit(initialClient);
    clientEdit.setObjectName("aiMcpClientName");
    clientEdit.setMaxLength(64);
    clientEdit.setPlaceholderText(UiText::tr("e.g. Claude Desktop, Cursor, OpenClaw"));
    form.addRow(UiText::tr("Client name (optional)"), &clientEdit);

    QCheckBox includeCode(UiText::tr("Include active pairing code in generated JSON"));
    includeCode.setObjectName("aiMcpIncludeCode");
    includeCode.setChecked(false);
    form.addRow(QString(), &includeCode);

    QLabel codeNote(UiText::tr(
        "Pairing codes rotate on restart or regeneration and are never saved in settings.toml. "
        "Keep saved MCP config files private."));
    codeNote.setWordWrap(true);
    form.addRow(QString(), &codeNote);
    layout.addLayout(&form);

    auto monoFont = Theme::monoFont(9);
    monoFont.setStyleHint(QFont::Monospace);

    auto *previewHeader = new QHBoxLayout;
    auto *exampleLabel = new QLabel(UiText::tr("Generated JSON example"));
    exampleLabel->setObjectName("aiMcpExampleHeader");
    previewHeader->addWidget(exampleLabel);
    previewHeader->addStretch(1);
    QPushButton copyGenerated(UiText::tr("Copy JSON"));
    copyGenerated.setObjectName("aiMcpCopyGenerated");
    previewHeader->addWidget(&copyGenerated);
    layout.addLayout(previewHeader);

    QPlainTextEdit generatedEdit;
    generatedEdit.setObjectName("aiMcpGenerated");
    generatedEdit.setReadOnly(true);
    generatedEdit.setFont(monoFont);
    generatedEdit.setMinimumHeight(115);
    layout.addWidget(&generatedEdit);

    QLabel appliedHeader;
    appliedHeader.setObjectName("aiMcpAppliedHeader");
    layout.addWidget(&appliedHeader);

    QPlainTextEdit inputEdit;
    inputEdit.setObjectName("aiMcpInput");
    inputEdit.setFont(monoFont);
    inputEdit.setMinimumHeight(125);
    inputEdit.setPlaceholderText(UiText::tr(
        "Paste or edit MCP config JSON here, or leave empty to apply the generated example above. "
        "Other servers and settings are preserved."));
    layout.addWidget(&inputEdit);

    QLabel statusLabel;
    statusLabel.setObjectName("aiMcpStatus");
    statusLabel.setTextFormat(Qt::PlainText);
    statusLabel.setWordWrap(true);
    layout.addWidget(&statusLabel);

    QHBoxLayout actions;
    QPushButton loadBtn(UiText::tr("Load JSON…"));
    loadBtn.setObjectName("aiMcpLoadFile");
    QPushButton applyBtn(UiText::tr("Apply"));
    applyBtn.setObjectName("aiMcpApply");
    QPushButton unapplyBtn(UiText::tr("Unapply"));
    unapplyBtn.setObjectName("aiMcpUnapply");
    QPushButton copyAppliedBtn(UiText::tr("Copy applied"));
    copyAppliedBtn.setObjectName("aiMcpCopyApplied");
    QPushButton saveBtn(UiText::tr("Save to file…"));
    saveBtn.setObjectName("aiMcpSaveFile");
    QPushButton closeBtn(UiText::tr("Close"));
    actions.addWidget(&loadBtn);
    actions.addWidget(&applyBtn);
    actions.addWidget(&unapplyBtn);
    actions.addWidget(&copyAppliedBtn);
    actions.addWidget(&saveBtn);
    actions.addStretch(1);
    actions.addWidget(&closeBtn);
    layout.addLayout(&actions);

    QString lastFilePath;
    QString appliedJsonCache;

    auto entryFor = [&](bool localDest, const QString &clientName) {
        const auto st = hub.status();
        const bool active = st.enabled && !st.locked;
        const QString endpoint = qs(st.endpoint);
        const QString code =
            (includeCode.isChecked() && active)
                ? qs(localDest ? hub.local_pairing_code() : hub.pairing_code())
                : QString();
        return buildMcpServerEntry(endpoint, code, localDest, clientName, dataDirRoot,
                                   customDataDir);
    };

    auto currentEntry = [&] {
        return entryFor(destCombo.currentData().toBool(), clientEdit.text());
    };

    auto updateAppliedHeader = [&] {
        appliedHeader.setText(applied ? UiText::tr("MCP JSON settings (Applied)")
                                      : UiText::tr("MCP JSON settings (Not applied)"));
        unapplyBtn.setEnabled(applied);
        copyAppliedBtn.setEnabled(applied);
    };

    auto refreshPreview = [&] {
        const auto st = hub.status();
        if (st.failed) {
            stateNote.setText(UiText::tr(
                "AI API reported an error. Fix it in AI sharing first; placeholders are shown."));
        } else if (!st.enabled) {
            stateNote.setText(UiText::tr(
                "AI API is disabled. Enable it in AI sharing to obtain an active pairing code; "
                "placeholders are shown."));
        } else if (st.locked) {
            stateNote.setText(UiText::tr(
                "AI API is locked. Unlock the master password to embed the active pairing code; "
                "placeholders are shown."));
        } else {
            stateNote.setText(UiText::tr(
                "AI API is active. Current local endpoint and pairing code are ready to use."));
        }

        QString preview;
        QString err;
        if (mergeMcpConfigJson(QString(), serverKeyEdit.text(), currentEntry(), preview, err)) {
            generatedEdit.setPlainText(preview);
            copyGenerated.setEnabled(true);
        } else {
            generatedEdit.setPlainText(err);
            copyGenerated.setEnabled(false);
        }
        updateAppliedHeader();
    };

    if (applied) {
        QString initJson;
        QString initErr;
        if (mergeMcpConfigJson(QString(), serverKeyEdit.text(), currentEntry(), initJson, initErr)) {
            appliedJsonCache = initJson;
            inputEdit.setPlainText(initJson);
        }
    }

    QObject::connect(&destCombo, QOverload<int>::of(&QComboBox::currentIndexChanged), &d,
                     refreshPreview);
    QObject::connect(&serverKeyEdit, &QLineEdit::textChanged, &d, refreshPreview);
    QObject::connect(&clientEdit, &QLineEdit::textChanged, &d, refreshPreview);
    QObject::connect(&includeCode, &QCheckBox::toggled, &d, refreshPreview);

    QObject::connect(&copyGenerated, &QPushButton::clicked, &d, [&] {
        QString preview;
        QString err;
        if (mergeMcpConfigJson(QString(), serverKeyEdit.text(), currentEntry(), preview, err)) {
            setClipboardText(&d, preview);
            statusLabel.setText(UiText::tr("Copied generated MCP JSON to clipboard."));
        } else {
            statusLabel.setText(err);
        }
    });
    QObject::connect(&loadBtn, &QPushButton::clicked, &d, [&] {
        const QString path = QFileDialog::getOpenFileName(
            &d, UiText::tr("Load MCP config JSON"), lastFilePath,
            UiText::tr("JSON files (*.json);;All files (*)"));
        if (path.isEmpty())
            return;
        QString text;
        QString err;
        if (loadMcpConfigFile(path, text, err)) {
            lastFilePath = path;
            inputEdit.setPlainText(text);
            statusLabel.setText(
                UiText::tr("Loaded %1").arg(QDir::toNativeSeparators(path)));
        } else {
            statusLabel.setText(err);
        }
    });
    QObject::connect(&applyBtn, &QPushButton::clicked, &d, [&] {
        QString parsedKey;
        bool parsedLocal = false;
        QString parsedClient;
        QString err;
        if (!extractMcpProfileFromJson(inputEdit.toPlainText(), serverKeyEdit.text(),
                                       destCombo.currentData().toBool(), clientEdit.text(),
                                       parsedKey, parsedLocal, parsedClient, err)) {
            statusLabel.setText(err);
            return;
        }
        QString appliedJson;
        if (!mergeMcpConfigJson(inputEdit.toPlainText(), parsedKey,
                                entryFor(parsedLocal, parsedClient), appliedJson, err)) {
            statusLabel.setText(err);
            return;
        }
        if (config) {
            const QJsonObject backup = *config;
            (*config)["ai_mcp_applied"] = true;
            (*config)["ai_mcp_server_key"] = parsedKey;
            (*config)["ai_mcp_local_destination"] = parsedLocal;
            (*config)["ai_mcp_client_name"] = parsedClient;
            if (saveConfig && !saveConfig()) {
                *config = backup;
                statusLabel.setText(UiText::tr("Could not save MCP settings to settings.toml."));
                return;
            }
        }
        {
            QSignalBlocker b1(serverKeyEdit);
            QSignalBlocker b2(destCombo);
            QSignalBlocker b3(clientEdit);
            serverKeyEdit.setText(parsedKey);
            destCombo.setCurrentIndex(parsedLocal ? 1 : 0);
            clientEdit.setText(parsedClient);
        }
        applied = true;
        appliedJsonCache = appliedJson;
        inputEdit.setPlainText(appliedJson);
        refreshPreview();
        statusLabel.setText(
            UiText::tr("Applied MCP JSON settings for \"%1\".").arg(parsedKey));
    });
    QObject::connect(&unapplyBtn, &QPushButton::clicked, &d, [&] {
        if (!applied)
            return;
        if (config) {
            const QJsonObject backup = *config;
            (*config)["ai_mcp_applied"] = false;
            if (saveConfig && !saveConfig()) {
                *config = backup;
                statusLabel.setText(UiText::tr("Could not save MCP settings to settings.toml."));
                return;
            }
        }
        applied = false;
        appliedJsonCache.clear();
        updateAppliedHeader();
        statusLabel.setText(UiText::tr("MCP JSON settings unapplied."));
    });
    QObject::connect(&copyAppliedBtn, &QPushButton::clicked, &d, [&] {
        if (!applied)
            return;
        QString toCopy = appliedJsonCache;
        if (toCopy.isEmpty()) {
            const QString key =
                (config && isValidMcpServerKey((*config)["ai_mcp_server_key"].toString()))
                    ? (*config)["ai_mcp_server_key"].toString()
                    : serverKeyEdit.text();
            const bool localDest =
                config ? (*config)["ai_mcp_local_destination"].toBool(false)
                       : destCombo.currentData().toBool();
            const QString client =
                config ? (*config)["ai_mcp_client_name"].toString() : clientEdit.text();
            QString err;
            if (!mergeMcpConfigJson(QString(), key, entryFor(localDest, client), toCopy, err)) {
                statusLabel.setText(err);
                return;
            }
        }
        setClipboardText(&d, toCopy);
        statusLabel.setText(UiText::tr("Copied applied MCP JSON to clipboard."));
    });
    QObject::connect(&saveBtn, &QPushButton::clicked, &d, [&] {
        QString merged;
        QString err;
        if (!mergeMcpConfigJson(inputEdit.toPlainText(), serverKeyEdit.text(), currentEntry(),
                                merged, err)) {
            statusLabel.setText(err);
            return;
        }
        const QString suggested =
            lastFilePath.isEmpty() ? QStringLiteral("mcp-config.json") : lastFilePath;
        const QString path = QFileDialog::getSaveFileName(
            &d, UiText::tr("Save MCP config JSON"), suggested,
            UiText::tr("JSON files (*.json);;All files (*)"));
        if (path.isEmpty())
            return;
        if (saveMcpConfigFile(path, merged, err)) {
            lastFilePath = path;
            inputEdit.setPlainText(merged);
            statusLabel.setText(
                UiText::tr("Saved MCP JSON to %1").arg(QDir::toNativeSeparators(path)));
        } else {
            statusLabel.setText(err);
        }
    });
    QObject::connect(&closeBtn, &QPushButton::clicked, &d, &QDialog::accept);

    refreshPreview();
    d.exec();
}

inline void manageAiSharing(QWidget *parent, AiHub &hub, bool configEnabled = true,
                            std::function<bool(QWidget *)> unlockVault = {},
                            const QString &dataDirRoot = {}, bool customDataDir = false,
                            std::function<bool(bool)> setApiEnabled = {},
                            QJsonObject *config = nullptr,
                            std::function<bool()> saveConfig = {}) {
    QDialog d(parent);
    d.setObjectName("aiManageDialog");
    d.setProperty("aiDialog", true);
    d.setWindowTitle(UiText::tr("AI sharing"));
    d.setMinimumWidth(520);
    QVBoxLayout layout(&d);

    QFormLayout form;
    QLabel stateLabel;
    stateLabel.setObjectName("aiStateLabel");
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
        "Regenerating the pairing code cancels pairing for all currently connected clients."));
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
    form.addRow(UiText::tr("Local pairing code"), localPairingRow);

    QLabel trustNote(UiText::tr(
        "The pairing code is required when connecting to external environments. Use the local "
        "pairing code only with local LLMs that do not transmit data externally."));
    trustNote.setWordWrap(true);
    form.addRow(QString(), &trustNote);

    QLabel countsLabel;
    countsLabel.setObjectName("aiCounts");
    countsLabel.setTextFormat(Qt::PlainText);
    form.addRow(UiText::tr("Connection status"), &countsLabel);

    layout.addLayout(&form);

    QHBoxLayout actions;
    QPushButton toggleServerBtn(configEnabled ? UiText::tr("Stop MCP server")
                                              : UiText::tr("Start MCP server"));
    toggleServerBtn.setObjectName("aiToggleServer");
    toggleServerBtn.setEnabled(bool(setApiEnabled));
    toggleServerBtn.setToolTip(UiText::tr(
        "Off by default. Lets paired local tools request a one-time user-approved copy of terminal "
        "output. Nothing is shared until you approve each request."));
    QPushButton disconnectAllBtn(UiText::tr("Disconnect all"));
    disconnectAllBtn.setObjectName("aiRevokeAll");
    QPushButton mcpSetup(UiText::tr("MCP JSON settings"));
    mcpSetup.setObjectName("aiMcpSetup");
    QPushButton retryBtn(UiText::tr("Retry"));
    retryBtn.setObjectName("aiRetry");
    retryBtn.setVisible(false);
    QPushButton unlockBtn(UiText::tr("Unlock"));
    unlockBtn.setObjectName("aiUnlockVault");
    unlockBtn.setVisible(false);
    QPushButton closeBtn(UiText::tr("Close"));
    actions.addWidget(&toggleServerBtn);
    actions.addWidget(&disconnectAllBtn);
    actions.addWidget(&mcpSetup);
    actions.addWidget(&retryBtn);
    actions.addWidget(&unlockBtn);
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
            stateText = UiText::tr("Stopped");
        } else if (st.locked) {
            stateText = UiText::tr("Locked");
        } else {
            stateText = UiText::tr("Running");
        }
        if (stateLabel.text() != stateText)
            stateLabel.setText(stateText);
        const QString serverLabel =
            configEnabled ? UiText::tr("Stop MCP server") : UiText::tr("Start MCP server");
        if (toggleServerBtn.text() != serverLabel)
            toggleServerBtn.setText(serverLabel);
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
        const QString countsText = UiText::tr("Waiting: %1 · Pending approval: %2 · Paired: %3")
                                       .arg(st.pending_count)
                                       .arg(st.active_grants)
                                       .arg(st.paired_clients);
        if (countsLabel.text() != countsText)
            countsLabel.setText(countsText);
        disconnectAllBtn.setEnabled(st.enabled);
        retryBtn.setVisible(st.failed && configEnabled);
        unlockBtn.setVisible(st.locked && bool(unlockVault));
        copyEndpoint.setEnabled(!st.endpoint.empty());
        togglePairing.setEnabled(active && !code.isEmpty());
        copyPairing.setEnabled(active && !code.isEmpty());
        regenPairing.setEnabled(active);
        toggleLocalPairing.setEnabled(active && !localCode.isEmpty());
        copyLocalPairing.setEnabled(active && !localCode.isEmpty());
    };

    QObject::connect(&copyEndpoint, &QPushButton::clicked, &d, [&] {
        if (!endpointEdit.text().isEmpty())
            setClipboardText(&d, endpointEdit.text());
    });
    QObject::connect(&togglePairing, &QPushButton::clicked, &d, [&] {
        const bool hidden = pairingEdit.echoMode() == QLineEdit::Password;
        pairingEdit.setEchoMode(hidden ? QLineEdit::Normal : QLineEdit::Password);
        togglePairing.setText(hidden ? UiText::tr("Hide") : UiText::tr("Show"));
    });
    QObject::connect(&copyPairing, &QPushButton::clicked, &d, [&] {
        const QString code = qs(hub.pairing_code());
        if (!code.isEmpty())
            setClipboardText(&d, code);
    });
    QObject::connect(&toggleLocalPairing, &QPushButton::clicked, &d, [&] {
        const bool hidden = localPairingEdit.echoMode() == QLineEdit::Password;
        localPairingEdit.setEchoMode(hidden ? QLineEdit::Normal : QLineEdit::Password);
        toggleLocalPairing.setText(hidden ? UiText::tr("Hide") : UiText::tr("Show"));
    });
    QObject::connect(&copyLocalPairing, &QPushButton::clicked, &d, [&] {
        const QString localCode = qs(hub.local_pairing_code());
        if (!localCode.isEmpty())
            setClipboardText(&d, localCode);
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
    QObject::connect(&unlockBtn, &QPushButton::clicked, &d, [&] {
        if (unlockVault && unlockVault(&d))
            refresh();
    });

    QObject::connect(&toggleServerBtn, &QPushButton::clicked, &d, [&] {
        if (!setApiEnabled)
            return;
        const bool wantEnable = !configEnabled;
        if (wantEnable) {
            if (QMessageBox::question(
                    &d, UiText::tr("AI read-only API"),
                    UiText::tr("Enable the AI read-only output API? Paired local tools can request a "
                               "one-time copy of selected or recent terminal output after your "
                               "approval. External/cloud sharing requires separate consent."),
                    QMessageBox::Yes | QMessageBox::No, QMessageBox::No) != QMessageBox::Yes) {
                return;
            }
        }
        if (setApiEnabled(wantEnable))
            configEnabled = wantEnable;
        refresh();
    });
    QObject::connect(&disconnectAllBtn, &QPushButton::clicked, &d, [&] {
        hub.disconnect_all();
        refresh();
    });
    QObject::connect(&mcpSetup, &QPushButton::clicked, &d, [&] {
        configureMcpJson(&d, hub, dataDirRoot, customDataDir, config, saveConfig);
        refresh();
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
                const auto sel = entry->page->term->selectedTextLimited(501, 131072);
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
            entry && entry->page &&
            !entry->page->term->selectedTextLimited(1, 4).isEmpty()) {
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
