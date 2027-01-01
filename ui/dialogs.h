#pragma once
#include "rp/src/main.cxx.h"
#include <QDesktopServices>
#include <QtWidgets>
#include "gpu.h"
#include "theme.h"
#include "i18n.h"
#ifdef Q_OS_WIN
#include <qt_windows.h>
#include <cstring>
#include <cwchar>
#include "windowsfile.h"
#endif

inline QString qs(const rust::String &s) { return QString::fromUtf8(s.data(), s.size()); }
inline rust::String rs(const QString &s) { return rust::String(s.toStdString()); }
inline QString endpointText(const QString &host, int port) {
    return (host.contains(':') ? "[" + host + "]" : host) + ":" + QString::number(port);
}
inline QString siteAddress(const QString &host, int port) {
    return "[" + endpointText(host, port) + "]";
}
inline QString stamp() { return QDateTime::currentDateTime().toString(Qt::ISODate); }
inline QKeySequence shortcut(const QJsonObject &cfg, const char *name) {
    return QKeySequence::fromString(cfg.value(name).toString(), QKeySequence::PortableText);
}
inline QDialogButtonBox *buttons(QDialog &d, QFormLayout &form) {
    auto box = new QDialogButtonBox(QDialogButtonBox::Ok | QDialogButtonBox::Cancel);
    QObject::connect(box, &QDialogButtonBox::accepted, &d, &QDialog::accept);
    QObject::connect(box, &QDialogButtonBox::rejected, &d, &QDialog::reject);
    form.addRow(box);
    return box;
}

#ifdef Q_OS_WIN
inline HWND clipboardOwnerHwnd(QWidget *owner) {
    if (owner) {
        if (auto top = owner->window(); top && top->winId())
            return reinterpret_cast<HWND>(top->winId());
    }
    if (auto active = QApplication::activeWindow(); active && active->winId())
        return reinterpret_cast<HWND>(active->winId());
    return GetActiveWindow();
}

struct WinClipboardLock {
    bool open = false;
    explicit WinClipboardLock(HWND hwnd) {
        for (int attempt = 0; attempt < 8; ++attempt) {
            if (OpenClipboard(hwnd)) {
                open = true;
                return;
            }
            Sleep(10);
        }
    }
    ~WinClipboardLock() {
        if (open)
            CloseClipboard();
    }
};
#endif

inline bool setClipboardText(QWidget *owner, const QString &text) {
#ifdef Q_OS_WIN
    if (QGuiApplication::platformName() == "windows") {
        HWND hwnd = clipboardOwnerHwnd(owner);
        if (!hwnd)
            return false;
        WinClipboardLock lock(hwnd);
        if (!lock.open)
            return false;
        if (!EmptyClipboard())
            return false;
        const auto utf16 = text.utf16();
        const size_t chars = size_t(text.size());
        const size_t bytes = (chars + 1) * sizeof(wchar_t);
        HGLOBAL mem = GlobalAlloc(GMEM_MOVEABLE, bytes);
        if (!mem)
            return false;
        void *dst = GlobalLock(mem);
        if (!dst) {
            GlobalFree(mem);
            return false;
        }
        if (chars > 0)
            std::memcpy(dst, utf16, chars * sizeof(wchar_t));
        static_cast<wchar_t *>(dst)[chars] = L'\0';
        GlobalUnlock(mem);
        if (!SetClipboardData(CF_UNICODETEXT, mem)) {
            GlobalFree(mem);
            return false;
        }
        return true;
    }
#else
    Q_UNUSED(owner);
#endif
    if (auto cb = QApplication::clipboard()) {
        cb->setText(text);
        return true;
    }
    return false;
}

inline bool readClipboardText(QWidget *owner, QString &out, int maxChars = 0,
                              bool *tooLarge = nullptr, bool *busy = nullptr) {
    out.clear();
    if (tooLarge)
        *tooLarge = false;
    if (busy)
        *busy = false;
#ifdef Q_OS_WIN
    if (QGuiApplication::platformName() == "windows") {
        WinClipboardLock lock(clipboardOwnerHwnd(owner));
        if (!lock.open) {
            if (busy)
                *busy = true;
            return false;
        }
        if (!IsClipboardFormatAvailable(CF_UNICODETEXT))
            return true;
        HANDLE data = GetClipboardData(CF_UNICODETEXT);
        if (!data)
            return true;
        const size_t totalBytes = GlobalSize(data);
        const size_t totalWchars = totalBytes / sizeof(wchar_t);
        if (totalWchars == 0)
            return true;
        const auto *src = static_cast<const wchar_t *>(GlobalLock(data));
        if (!src)
            return false;
        const size_t limit = maxChars > 0 ? qMin(totalWchars, size_t(maxChars) + 1) : totalWchars;
        const size_t len = wcsnlen(src, limit);
        if (maxChars > 0 && len > size_t(maxChars)) {
            GlobalUnlock(data);
            if (tooLarge)
                *tooLarge = true;
            return false;
        }
        out = QString::fromWCharArray(src, qsizetype(len));
        GlobalUnlock(data);
        return true;
    }
#else
    Q_UNUSED(owner);
#endif
    if (auto cb = QApplication::clipboard()) {
        out = cb->text();
        if (maxChars > 0 && out.size() > maxChars) {
            out.clear();
            if (tooLarge)
                *tooLarge = true;
            return false;
        }
        return true;
    }
    return false;
}

inline void addLocalPlaces(QFileDialog &dialog) {
    auto places = dialog.sidebarUrls();
    for (auto location : {QStandardPaths::HomeLocation, QStandardPaths::DesktopLocation,
                          QStandardPaths::DocumentsLocation, QStandardPaths::DownloadLocation}) {
        const auto path = QStandardPaths::writableLocation(location);
        if (!path.isEmpty() && QDir(path).exists() && !places.contains(QUrl::fromLocalFile(path)))
            places.append(QUrl::fromLocalFile(path));
    }
    for (const auto &drive : QDir::drives()) {
        const auto url = QUrl::fromLocalFile(drive.absoluteFilePath());
        if (!places.contains(url))
            places.append(url);
    }
    dialog.setSidebarUrls(places);
}

inline int &nativeModalDepth() {
    static int depth = 0;
    return depth;
}
inline bool modalDialogOpen() {
    return QApplication::activeModalWidget() != nullptr || nativeModalDepth() > 0;
}
struct NativeModalGuard {
    NativeModalGuard() { ++nativeModalDepth(); }
    ~NativeModalGuard() { --nativeModalDepth(); }
    NativeModalGuard(const NativeModalGuard &) = delete;
    NativeModalGuard &operator=(const NativeModalGuard &) = delete;
};

inline QStringList chooseLocalPaths(QWidget *parent, const QString &title) {
    if (nativeModalDepth() > 0)
        return {};
#ifdef Q_OS_WIN
    if (QGuiApplication::platformName() == "windows" && !qApp->property("selfTest").toBool()) {
        std::vector<std::wstring> paths;
        NativeModalGuard guard;
        if (windowsPaths(reinterpret_cast<HWND>(parent->window()->winId()), title.toStdWString(),
                         paths)) {
            QStringList out;
            out.reserve(int(paths.size()));
            for (const auto &p : paths)
                out.append(QString::fromStdWString(p));
            return out;
        }
    }
    QFileDialog dialog(parent, title);
    dialog.setOption(QFileDialog::DontUseNativeDialog);
    dialog.setFileMode(QFileDialog::ExistingFiles);
    addLocalPlaces(dialog);
    return dialog.exec() == QDialog::Accepted ? dialog.selectedFiles() : QStringList();
#else
    return QFileDialog::getOpenFileNames(parent, title);
#endif
}

inline QString chooseLocalPath(QWidget *parent, const QString &title, bool folder = false) {
    if (nativeModalDepth() > 0)
        return {};
#ifdef Q_OS_WIN
    if (QGuiApplication::platformName() == "windows" && !qApp->property("selfTest").toBool()) {
        std::wstring path;
        const auto kind = folder ? FileChoice::Folder : FileChoice::Open;
        NativeModalGuard guard;
        if (windowsPath(reinterpret_cast<HWND>(parent->window()->winId()), kind, title.toStdWString(),
                        path))
            return QString::fromStdWString(path);
    }
    QFileDialog dialog(parent, title);
    dialog.setOption(QFileDialog::DontUseNativeDialog);
    dialog.setFileMode(folder ? QFileDialog::Directory : QFileDialog::ExistingFile);
    dialog.setOption(QFileDialog::ShowDirsOnly, folder);
    addLocalPlaces(dialog);
    return dialog.exec() == QDialog::Accepted ? dialog.selectedFiles().value(0) : QString();
#else
    return folder ? QFileDialog::getExistingDirectory(parent, title)
                  : QFileDialog::getOpenFileName(parent, title);
#endif
}

class SecretEdit final : public QLineEdit {
    int count = 0;

  public:
    static constexpr int kMaxSecretLength = 4096;
    SecretEdit() {
        setEchoMode(NoEcho);
        setMaxLength(kMaxSecretLength + 1);
        setInputMethodHints(Qt::ImhHiddenText | Qt::ImhSensitiveData | Qt::ImhNoPredictiveText);
        setDragEnabled(false);
        setAcceptDrops(false);
        setContextMenuPolicy(Qt::NoContextMenu);
        setAccessibleName(UiText::tr("Password"));
        connect(this, &QLineEdit::textChanged, this, [this](const QString &text) {
            int next = 0;
            if (!text.isEmpty()) {
                do {
                    next = QRandomGenerator::global()->bounded(8, 17);
                } while (next == count);
            }
            count = next;
            update();
        });
    }
    bool isTooLong() const { return text().size() > kMaxSecretLength; }
    int maskCount() const { return count; }
    void paintEvent(QPaintEvent *) override {
        QStyleOptionFrame frame;
        initStyleOption(&frame);
        QPainter painter(this);
        style()->drawPrimitive(QStyle::PE_PanelLineEdit, &frame, &painter, this);
        painter.setPen(palette().color(count ? QPalette::Text : QPalette::PlaceholderText));
        painter.drawText(rect().adjusted(6, 0, -6, 0), Qt::AlignVCenter | Qt::AlignLeft,
                         count ? QString(count, QChar(0x2022)) : placeholderText());
    }
};

inline void addCloseButton(QDialog &dialog, QVBoxLayout &layout) {
    auto close = new QDialogButtonBox(QDialogButtonBox::Close);
    QObject::connect(close, &QDialogButtonBox::rejected, &dialog, &QDialog::reject);
    layout.addWidget(close);
}

inline bool validArt(const QString &text) {
    try {
        parse_art(text.toStdString());
        return true;
    } catch (const std::exception &) {
        return false;
    }
}

inline bool loadArtFile(const QString &path, QPlainTextEdit &text) {
    QFile file(path);
    if (!QFileInfo(path).isFile() || !file.open(QIODevice::ReadOnly))
        return false;
    const auto data = file.read(65537);
    QStringDecoder decode(QStringDecoder::Utf8, QStringConverter::Flag::Stateless);
    QString decoded = decode(data);
    decoded.replace("\r\n", "\n");
    if (file.error() != QFile::NoError || data.size() > 65536 || decode.hasError() || !validArt(decoded))
        return false;
    text.setPlainText(decoded);
    return true;
}
inline void editWelcomeArt(QWidget *parent, QString &art) {
    QDialog editor(parent);
    editor.setWindowTitle(UiText::tr("ASCII art"));
    QVBoxLayout layout(&editor);
    layout.addWidget(new QLabel(UiText::tr("UTF-8 up to 64 KiB · ANSI colors or Fastfetch $1–$9")));
    QPlainTextEdit text;
    text.setObjectName("artText");
    text.setFont(Theme::monoFont(10));
    text.setLineWrapMode(QPlainTextEdit::NoWrap);
    text.setPlainText(art);
    layout.addWidget(&text);
    QDialogButtonBox actions(QDialogButtonBox::Ok | QDialogButtonBox::Cancel);
    auto load = actions.addButton(UiText::tr("Load text file"), QDialogButtonBox::ActionRole);
    auto clear = actions.addButton(UiText::tr("Reset"), QDialogButtonBox::ResetRole);
    QObject::connect(clear, &QPushButton::clicked, &text, &QPlainTextEdit::clear);
    QObject::connect(load, &QPushButton::clicked, &editor, [&] {
        auto path = chooseLocalPath(&editor, UiText::tr("Load text file"));
        if (path.isEmpty())
            return;
        if (loadArtFile(path, text))
            return;
        QMessageBox::warning(
            &editor, editor.windowTitle(),
            UiText::tr("Use UTF-8 up to 64 KiB. Only ANSI color and bold codes are allowed."));
    });
    QObject::connect(&actions, &QDialogButtonBox::accepted, &editor, [&] {
        if (validArt(text.toPlainText()))
            editor.accept();
        else
            QMessageBox::warning(
                &editor, editor.windowTitle(),
                UiText::tr("Use UTF-8 up to 64 KiB. Only ANSI color and bold codes are allowed."));
    });
    QObject::connect(&actions, &QDialogButtonBox::rejected, &editor, &QDialog::reject);
    layout.addWidget(&actions);
    editor.resize(580, 420);
    if (editor.exec() == QDialog::Accepted)
        art = text.toPlainText();
}

inline QString loadWelcomeImage(const QString &path) {
    QFile file(path);
    if (!QFileInfo(path).isFile() || !file.open(QIODevice::ReadOnly) || file.size() > 32 * 1024 * 1024)
        return {};
    QImageReader reader(&file);
    const auto format = reader.format();
    if (format != "png" && format != "jpeg" && format != "bmp")
        return {};
    auto size = reader.size();
    if (size.isEmpty() || qint64(size.width()) * size.height() > 32000000)
        return {};
    reader.setAutoTransform(true);
    if (size.width() > 256 || size.height() > 256)
        reader.setScaledSize(size.scaled(256, 256, Qt::KeepAspectRatio).expandedTo({1, 1}));
    auto image = reader.read();
    if (image.isNull() || image.width() > 256 || image.height() > 256)
        return {};
    QImage pixels(image.size(), QImage::Format_RGBA8888);
    pixels.fill(Qt::transparent);
    QPainter painter(&pixels);
    painter.drawImage(pixels.rect(), image);
    painter.end();
    QBuffer buffer;
    buffer.open(QIODevice::WriteOnly);
    if (!pixels.save(&buffer, "PNG"))
        return {};
    return QString::fromLatin1(buffer.data().toBase64());
}

inline constexpr bool kWelcomeImageEnabled = false;

inline QPixmap welcomePixmap(const QString &data) {
    QBuffer buffer;
    buffer.setData(QByteArray::fromBase64(data.toLatin1(), QByteArray::AbortOnBase64DecodingErrors));
    if (!buffer.data().startsWith("\x89PNG\r\n\x1a\n"))
        return {};
    buffer.open(QIODevice::ReadOnly);
    QImageReader reader(&buffer, "png");
    reader.setAutoDetectImageFormat(false);
    const auto size = reader.size();
    if (size.isEmpty() || size.width() > 256 || size.height() > 256)
        return {};
    return QPixmap::fromImage(reader.read());
}

class NoWheelTabBar : public QTabBar {
  protected:
    void wheelEvent(QWheelEvent *event) override { event->accept(); }
};

class TabPanel final : public QTabWidget {
  public:
    TabPanel() { setTabBar(new NoWheelTabBar); }
};

inline bool gpuRequested(const QJsonObject &cfg) {
    return cfg["gpu"].toBool() && !qApp->property("forceCpu").toBool();
}

inline void selectMonoFont(QComboBox &box, const QString &requested, const QString &systemMono) {
    if (box.findText(systemMono) < 0)
        box.addItem(systemMono);
    box.setCurrentText(box.findText(requested) >= 0 ? requested : systemMono);
}

struct MasterPasswordActions {
    std::function<bool()> initialized;
    std::function<void(QWidget *)> change;
    std::function<void(QWidget *)> remove;
};

inline bool configure(QWidget *parent, const QString &root, QJsonObject &cfg, const QString &actual,
                      const QString &device = {}, std::function<bool(QWidget *)> prepareOutput = {},
                      UpdateHub *updater = nullptr, MasterPasswordActions masterActions = {},
                      std::function<bool(QWidget *)> openUpdate = {}) {
    QDialog d(parent);
    bool first = !cfg["complete"].toBool();
    d.setWindowTitle(first ? UiText::tr("Rusty Plumber · First run") : UiText::tr("Settings"));
    QFormLayout form(&d);
    TabPanel tabs;
    form.addRow(&tabs);
    auto addTab = [&](const QString &name) {
        auto page = new QWidget;
        tabs.addTab(page, name);
        return new QFormLayout(page);
    };
    auto general = addTab(UiText::tr("General"));
    auto security = addTab(UiText::tr("Security"));
    auto hardware = addTab(UiText::tr("Performance"));
    auto appearance = addTab(UiText::tr("Appearance"));
    auto shortcuts = addTab(UiText::tr("Controls"));
    auto logTab = addTab(UiText::tr("Log"));
    auto versionTab = addTab(UiText::tr("Version"));
    QLabel mode;
    mode.setObjectName("storageMode");
    mode.setTextFormat(Qt::PlainText);
    mode.setTextInteractionFlags(Qt::TextSelectableByMouse);
    mode.setText(custom_data_dir() ? UiText::tr("Custom data folder (--data-dir)")
                                   : UiText::tr("Portable (userdata folder)"));
    general->addRow(UiText::tr("Run mode"), &mode);
    QLabel path;
    path.setObjectName("settingsPath");
    path.setTextFormat(Qt::PlainText);
    path.setTextInteractionFlags(Qt::TextSelectableByMouse);
    path.setWordWrap(true);
    path.setText(QDir::toNativeSeparators(qs(settings_file_path(rs(root)))));
    general->addRow(UiText::tr("Settings file path"), &path);
    QLabel dataDir;
    dataDir.setObjectName("dataPath");
    dataDir.setTextFormat(Qt::PlainText);
    dataDir.setTextInteractionFlags(Qt::TextSelectableByMouse);
    dataDir.setWordWrap(true);
    dataDir.setText(QDir::toNativeSeparators(qs(data_dir_path(rs(root)))));
    general->addRow(UiText::tr("Data folder"), &dataDir);
    QComboBox language;
    for (const auto &code : Languages::available())
        language.addItem(code == "en" ? QString("English") : QLocale(code).nativeLanguageName(), code);
    language.setObjectName("language");
    const auto initial = language.findData(cfg["language"].toString());
    language.setCurrentIndex(initial < 0 ? language.findData("ko") : initial);
    general->addRow(UiText::tr("Language"), &language);
    QComboBox updateMode;
    updateMode.setObjectName("updateMode");
    updateMode.addItem(UiText::tr("Daily"), 1);
    updateMode.addItem(UiText::tr("Weekly"), 2);
    updateMode.addItem(UiText::tr("Do not check", "update"), 0);
    const int savedInterval =
        qBound(0,
               cfg.contains("update_check_interval")
                   ? cfg["update_check_interval"].toInt(1)
                   : (cfg["update_mode"].toInt(1) == 0 ? 0 : 1),
               2);
    const int intervalIdx = updateMode.findData(savedInterval);
    updateMode.setCurrentIndex(intervalIdx < 0 ? 0 : intervalIdx);
    versionTab->addRow(UiText::tr("Update check interval"), &updateMode);
    QComboBox updateChannel;
    updateChannel.setObjectName("updateChannel");
    updateChannel.addItem(UiText::tr("Stable"), QStringLiteral("stable"));
    updateChannel.addItem(UiText::tr("Beta"), QStringLiteral("beta"));
    const int channelIdx = updateChannel.findData(cfg["update_channel"].toString());
    updateChannel.setCurrentIndex(channelIdx < 0 ? 0 : channelIdx);
    const QString savedChannel = updateChannel.currentData().toString();
    QString checkedChannel = savedChannel;
    auto setUpdateMode = [updater, &cfg](int mode) {
        updater->set_config(quint8(mode), cfg["last_update_check"].toInteger(0),
                            cfg["last_update_attempt"].toInteger(0));
    };
    versionTab->addRow(UiText::tr("Update channel"), &updateChannel);
    if (updater) {
        auto updateInfo = new QLabel(versionTab->parentWidget());
        updateInfo->setObjectName("updateStatus");
        updateInfo->setTextFormat(Qt::PlainText);
        updateInfo->setWordWrap(true);
        updateInfo->setTextInteractionFlags(Qt::TextSelectableByMouse);
        versionTab->addRow(updateInfo);

        auto checkNow = new QPushButton(UiText::tr("Check now"), versionTab->parentWidget());
        checkNow->setObjectName("checkUpdateNow");
        auto downloadBtn =
            new QPushButton(UiText::tr("Update now"), versionTab->parentWidget());
        downloadBtn->setObjectName("downloadUpdate");
        auto cancelBtn =
            new QPushButton(UiText::tr("Postpone / cancel"), versionTab->parentWidget());
        cancelBtn->setObjectName("cancelUpdate");
        auto updateButtons = new QHBoxLayout;
        updateButtons->addWidget(checkNow);
        updateButtons->addWidget(downloadBtn);
        updateButtons->addWidget(cancelBtn);
        updateButtons->addStretch(1);
        versionTab->addRow(updateButtons);

        auto formatSize = [](quint64 bytes) -> QString {
            if (bytes >= 1024ULL * 1024ULL)
                return QString::number(double(bytes) / (1024.0 * 1024.0), 'f', 1) + " MiB";
            if (bytes >= 1024ULL)
                return QString::number(double(bytes) / 1024.0, 'f', 1) + " KiB";
            return QString::number(bytes) + " B";
        };
        auto refreshUpdate = [updater, updateInfo, checkNow, downloadBtn, cancelBtn, formatSize,
                              &checkedChannel, savedChannel, &updateChannel] {
            const auto st = updater->status();
            QStringList lines;
            const QString curVer =
                st.current_version.empty() ? qApp->applicationVersion() : qs(st.current_version);
            QString stateText;
            if (st.recovery_blocked) {
                stateText = UiText::tr("Recovery required");
            } else if (!st.configured && st.state != 1 && st.state != 4) {
                stateText = UiText::tr("Not configured (development build)");
            } else {
                switch (st.state) {
                case 1:
                    stateText = UiText::tr("Checking...");
                    break;
                case 2:
                    stateText = UiText::tr("Up to date");
                    break;
                case 3:
                    stateText = st.package_size > 0
                                    ? UiText::tr("Update available: v%1 (%2)")
                                          .arg(qs(st.available_version), formatSize(st.package_size))
                                    : UiText::tr("Update available: v%1")
                                          .arg(qs(st.available_version));
                    break;
                case 4:
                    stateText = UiText::tr("Downloading...");
                    break;
                case 5:
                    stateText = UiText::tr("Ready to apply on exit: v%1")
                                    .arg(qs(st.available_version));
                    break;
                case 6:
                    stateText = UiText::tr("Error");
                    break;
                default:
                    stateText = UiText::tr("Not checked yet");
                    break;
                }
            }
            lines << UiText::tr("Current version: v%1 · %2").arg(curVer, stateText);
            if (st.last_check > 0) {
                const auto when = QDateTime::fromSecsSinceEpoch(st.last_check)
                                      .toLocalTime()
                                      .toString(QStringLiteral("yyyy-MM-dd HH:mm"));
                lines << UiText::tr("Last check: %1").arg(when);
            }
            if (!st.detail.empty())
                lines << translatedMessage(qs(st.detail));
            if (!st.notes.empty()) {
                QString notes = qs(st.notes).trimmed();
                if (notes.size() > 320)
                    notes = notes.left(320) + QStringLiteral("...");
                lines << notes;
            }
            updateInfo->setText(lines.join('\n'));
            checkNow->setEnabled(!st.busy && st.state != 5 && !st.recovery_blocked);
            const bool canDownload =
                checkedChannel == savedChannel &&
                updateChannel.currentData().toString() == savedChannel &&
                !st.recovery_blocked &&
                ((st.state == 3 && (st.can_self_install || !st.release_url.empty())) ||
                 (st.state == 5 && st.can_self_install));
            downloadBtn->setText(st.can_self_install ? UiText::tr("Update now")
                                                     : UiText::tr("Download", "update"));
            downloadBtn->setVisible(canDownload);
            downloadBtn->setEnabled(canDownload && !st.busy);
            const bool canCancel =
                !st.recovery_blocked && (st.state == 4 || st.state == 5 || st.state == 6);
            cancelBtn->setVisible(canCancel);
            cancelBtn->setEnabled(canCancel);
        };
        QObject::connect(&updateChannel, &QComboBox::currentIndexChanged, &d, refreshUpdate);
        QObject::connect(checkNow, &QPushButton::clicked, &d,
                         [updater, &cfg, &updateChannel, &checkedChannel, savedChannel,
                          savedInterval, refreshUpdate, setUpdateMode] {
                             const auto st = updater->status();
                             if (st.busy || st.state == 5 || st.recovery_blocked)
                                 return;
                             const QString channel = updateChannel.currentData().toString();
                             updater->set_channel(rs(channel));
                             // An unsaved channel check may fetch a manifest, but must not stage.
                             if (channel != savedChannel)
                                 setUpdateMode(1);
                             else if (checkedChannel != savedChannel)
                                 setUpdateMode(savedInterval);
                             checkedChannel = channel;
                             updater->check_updates(true, cfg["complete"].toBool());
                             refreshUpdate();
                         });
        QObject::connect(&d, &QDialog::rejected, &d,
                         [updater, savedChannel, &checkedChannel, savedInterval, setUpdateMode] {
                             updater->cancel_update_check();
                             updater->set_channel(rs(savedChannel));
                             if (checkedChannel != savedChannel)
                                 setUpdateMode(savedInterval);
                         });
        QObject::connect(downloadBtn, &QPushButton::clicked, &d,
                         [updater, refreshUpdate, openUpdate, &d] {
                             const auto st = updater->status();
                             if (!st.can_self_install) {
                                 const QString url = qs(st.release_url);
                                 const QUrl parsed(url, QUrl::StrictMode);
                                 if (url.startsWith(QStringLiteral(
                                         "https://github.com/cinornu/Rusty-Plumber/releases/tag/v")) &&
                                     !url.contains(QRegularExpression(QStringLiteral("[\\s\\p{Cc}]"))) &&
                                     parsed.isValid() && parsed.scheme() == QLatin1String("https") &&
                                     parsed.host() == QLatin1String("github.com"))
                                     QDesktopServices::openUrl(parsed);
                                 return;
                             }
                             if (openUpdate) {
                                 if (openUpdate(&d)) {
                                     d.reject();
                                     return;
                                 }
                             } else {
                                 updater->download_update();
                             }
                             refreshUpdate();
                         });
        QObject::connect(cancelBtn, &QPushButton::clicked, &d, [updater, refreshUpdate] {
            updater->cancel_staged_update();
            refreshUpdate();
        });
        refreshUpdate();
        auto updatePoll = new QTimer(&d);
        updatePoll->setInterval(300);
        QObject::connect(updatePoll, &QTimer::timeout, &d, refreshUpdate);
        updatePoll->start();
    }
    QLabel renderer, deviceName;
    for (auto label : {&renderer, &deviceName}) {
        label->setTextFormat(Qt::PlainText);
        label->setWordWrap(true);
        label->setTextInteractionFlags(Qt::TextSelectableByMouse);
    }
    hardware->addRow(UiText::tr("Renderer"), &renderer);
    hardware->addRow(UiText::tr("GPU"), &deviceName);
    QCheckBox gpu(UiText::tr("Use GPU acceleration · May increase power consumption"));
    gpu.setChecked(gpuRequested(cfg));
    gpu.setEnabled(!qApp->property("forceCpu").toBool());
    hardware->addRow(&gpu);
    QString detected;
    auto updateGpu = [&] {
        const bool probe = gpu.isChecked() && device.isEmpty();
        if (probe && detected.isNull()) {
            detected = probeGpu();
            if (detected.isEmpty())
                detected = QStringLiteral("");
        }
        QString mode = actual;
        if (mode.isEmpty()) {
            mode = !probe                  ? UiText::tr("CPU (S/W)")
                   : detected.isEmpty()    ? UiText::tr("OpenGL · Could not identify device")
                   : softwareGpu(detected) ? UiText::tr("CPU (S/W) · OpenGL software renderer")
                                           : UiText::tr("OpenGL");
        }
        renderer.setText(mode);
        deviceName.setText(probe ? (detected.isEmpty() ? UiText::tr("Unavailable") : detected)
                                 : (device.isEmpty() ? UiText::tr("Not in use") : device));
    };
    QObject::connect(&gpu, &QCheckBox::toggled, &d, updateGpu);
    QObject::connect(&tabs, &QTabWidget::currentChanged, &d, [&] {
        if (tabs.currentWidget() == hardware->parentWidget())
            updateGpu();
    });
    QComboBox fps;
    fps.setObjectName("fps");
    fps.addItem(UiText::tr("30 (Power saving)"), 30);
    fps.addItem(UiText::tr("60 (Balanced)"), 60);
    fps.addItem("120", 120);
    fps.setCurrentIndex(fps.findData(cfg["fps"].toInt(60)));
    hardware->addRow(UiText::tr("Frame limit (FPS)"), &fps);
    QCheckBox light(UiText::tr("Light terminal"));
    light.setChecked(cfg["light"].toBool());
    appearance->addRow(&light);
    QComboBox font;
    for (const auto &name : QFontDatabase::families())
        if (Theme::isSelectableMonoFamily(name))
            font.addItem(name);
    auto family = cfg["font"].toString();
    if (first && family.isEmpty())
        family = Theme::initialMonoFamily();
    selectMonoFont(font, family, Theme::systemMonoFamily());
    const auto defaultFamily = font.currentText();
    appearance->addRow(UiText::tr("Monospace font"), &font);
    QComboBox fallback;
    fallback.setObjectName("fallbackFont");
    fallback.addItem(UiText::tr("Automatic"), QString());
    for (const auto &name : QFontDatabase::families())
        if (name == "RP Sans" || name == "Yeomil Mono" || name == "D2Coding" ||
            !QFontDatabase::isPrivateFamily(name))
            fallback.addItem(name, name);
    auto savedFallback = cfg["fallback_font"].toString();
    if (savedFallback == "Pretendard Variable" && fallback.findData(savedFallback) < 0 &&
        fallback.findData("RP Sans") >= 0)
        savedFallback = "RP Sans";
    if (!savedFallback.isEmpty() && fallback.findData(savedFallback) < 0)
        fallback.addItem(UiText::tr("%1 (unavailable)").arg(savedFallback), savedFallback);
    fallback.setCurrentIndex(qMax(0, fallback.findData(savedFallback)));
    appearance->addRow(UiText::tr("Fallback font"), &fallback);
    QSpinBox size;
    size.setRange(6, 48);
    size.setValue(cfg["size"].toInt());
    appearance->addRow(UiText::tr("Size (pt)"), &size);
    QSpinBox history, archive;
    history.setObjectName("historyLines");
    history.setRange(2048, 8192);
    history.setSingleStep(256);
    history.setValue(cfg["history_lines"].toInt(2048));
    archive.setObjectName("archiveMiB");
    archive.setRange(4, 16);
    archive.setValue(cfg["archive_mib"].toInt(4));
    logTab->addRow(UiText::tr("Scrollback (lines)"), &history);
    logTab->addRow(UiText::tr("Previous sessions (MiB)"), &archive);
    QSpinBox memory;
    memory.setObjectName("memoryWarningMiB");
    memory.setRange(64, 65536);
    memory.setSingleStep(64);
    memory.setValue(cfg["memory_warning_mib"].toInt(1024));
    logTab->addRow(UiText::tr("Total history warning (MiB)"), &memory);
    QCheckBox logEnabled(UiText::tr("Record real-time session logs"));
    logEnabled.setObjectName("logEnabled");
    logEnabled.setChecked(cfg["log_enabled"].toBool(false));
    logEnabled.setToolTip(
        UiText::tr("Continuously records session output. Logs are saved in plain text, so take "
                   "care not to expose sensitive information."));
    logTab->addRow(&logEnabled);
    QLineEdit logDir(cfg["log_dir"].toString());
    logDir.setObjectName("logDir");
    logDir.setPlaceholderText(UiText::tr("Default (logs folder)"));
    QPushButton chooseLogDir(UiText::tr("Choose folder"));
    chooseLogDir.setObjectName("chooseLogDir");
    QObject::connect(&chooseLogDir, &QPushButton::clicked, &d, [&] {
        const auto folder = chooseLocalPath(&d, UiText::tr("Choose log folder"), true);
        if (!folder.isEmpty())
            logDir.setText(folder);
    });
    auto logDirRow = new QHBoxLayout;
    logDirRow->addWidget(&logDir, 1);
    logDirRow->addWidget(&chooseLogDir);
    logTab->addRow(UiText::tr("Log folder"), logDirRow);
    QSpinBox logBufferMiB;
    logBufferMiB.setObjectName("logBufferMiB");
    logBufferMiB.setRange(1, 32);
    logBufferMiB.setValue(cfg["log_buffer_mib"].toInt(1));
    logBufferMiB.setToolTip(
        UiText::tr("RAM buffer per session before flushing to disk. Larger values reduce SSD wear."));
    logTab->addRow(UiText::tr("Log RAM buffer (MiB)"), &logBufferMiB);
    QComboBox logFlushSecs;
    logFlushSecs.setObjectName("logFlushSecs");
    logFlushSecs.addItem(UiText::tr("Buffer full or close only (SSD saver)"), 0);
    logFlushSecs.addItem(UiText::tr("10 s (Default)"), 10);
    logFlushSecs.addItem(UiText::tr("30 s"), 30);
    logFlushSecs.addItem(UiText::tr("60 s"), 60);
    logFlushSecs.addItem(UiText::tr("300 s (5 min)"), 300);
    logFlushSecs.addItem(UiText::tr("600 s (10 min)"), 600);
    const int savedFlush = cfg["log_flush_secs"].toInt(10);
    if (savedFlush >= 5 && savedFlush <= 600 && logFlushSecs.findData(savedFlush) < 0)
        logFlushSecs.addItem(UiText::tr("%1 s").arg(savedFlush), savedFlush);
    logFlushSecs.setCurrentIndex(qMax(0, logFlushSecs.findData(savedFlush)));
    logTab->addRow(UiText::tr("Log flush interval"), &logFlushSecs);
    auto updateLogUi = [&] {
        const bool on = logEnabled.isChecked();
        logDir.setEnabled(on);
        chooseLogDir.setEnabled(on);
        logBufferMiB.setEnabled(on);
        logFlushSecs.setEnabled(on);
    };
    QObject::connect(&logEnabled, &QCheckBox::toggled, &d, updateLogUi);
    updateLogUi();
    QSpinBox lockMinutes;
    lockMinutes.setObjectName("lockMinutes");
    lockMinutes.setRange(0, 1440);
    lockMinutes.setSpecialValueText(UiText::tr("Never"));
    lockMinutes.setSuffix(UiText::tr(" min"));
    lockMinutes.setValue(cfg["lock_minutes"].toInt(0));
    security->addRow(UiText::tr("Auto-lock when idle"), &lockMinutes);
    QCheckBox recordHistory(
        UiText::tr("Register automatic sign-in only for successfully signed-in sessions"));
    recordHistory.setObjectName("recordHistory");
    recordHistory.setChecked(cfg["record_history"].toBool(true));
    security->addRow(&recordHistory);
    auto masterSpacer = new QWidget(security->parentWidget());
    masterSpacer->setFixedHeight(8);
    security->addRow(masterSpacer);
    QPushButton changeMasterBtn(UiText::tr("Change"));
    changeMasterBtn.setObjectName("settingsChangeMaster");
    changeMasterBtn.setAutoDefault(false);
    QPushButton deleteMasterBtn(UiText::tr("Delete"));
    deleteMasterBtn.setObjectName("settingsDeleteMaster");
    deleteMasterBtn.setAutoDefault(false);
    auto masterRow = new QHBoxLayout;
    masterRow->addWidget(&changeMasterBtn);
    masterRow->addWidget(&deleteMasterBtn);
    masterRow->addStretch(1);
    security->addRow(UiText::tr("Master password"), masterRow);
    auto refreshMasterButtons = [&] {
        const bool hasMaster = masterActions.initialized && masterActions.initialized();
        changeMasterBtn.setEnabled(hasMaster && bool(masterActions.change));
        deleteMasterBtn.setEnabled(hasMaster && bool(masterActions.remove));
    };
    QObject::connect(&changeMasterBtn, &QPushButton::clicked, &d, [&] {
        if (masterActions.change)
            masterActions.change(&d);
        refreshMasterButtons();
    });
    QObject::connect(&deleteMasterBtn, &QPushButton::clicked, &d, [&] {
        if (masterActions.remove)
            masterActions.remove(&d);
        refreshMasterButtons();
    });
    refreshMasterButtons();
    QComboBox workspaceMode;
    workspaceMode.setObjectName("workspaceMode");
    workspaceMode.addItems({UiText::tr("Off"), UiText::tr("On crash"),
                            UiText::tr("Ask on startup"), UiText::tr("Restore on startup")});
    workspaceMode.setCurrentIndex(cfg["workspace_mode"].toInt());
    workspaceMode.setEnabled(recordHistory.isChecked());
    QObject::connect(&recordHistory, &QCheckBox::toggled, &workspaceMode, &QWidget::setEnabled);
    workspaceMode.setToolTip(UiText::tr(
        "Requires connection history. Stores addresses and layout without passwords or output."));
    general->addRow(UiText::tr("Session recovery"), &workspaceMode);
    QCheckBox recoverOutput(UiText::tr("Start locked on recovery"));
    recoverOutput.setObjectName("recoverOutput");
    recoverOutput.setChecked(cfg["recover_output"].toBool());
    auto updateOutput = [&] {
        recoverOutput.setEnabled(recordHistory.isChecked() && workspaceMode.currentIndex() != 0);
    };
    QObject::connect(&recordHistory, &QCheckBox::toggled, &d, updateOutput);
    QObject::connect(&workspaceMode, &QComboBox::currentIndexChanged, &d, updateOutput);
    updateOutput();
    general->addRow(&recoverOutput);
    QString art = cfg["welcome_art"].toString();
    QString image = cfg["welcome_image"].toString();
    QComboBox content;
    content.setObjectName("welcomeType");
    content.addItems({UiText::tr("ASCII art"), UiText::tr("Image")});
    content.setCurrentIndex(kWelcomeImageEnabled && cfg["show_image"].toBool() ? 1 : 0);
    if (!kWelcomeImageEnabled)
        content.setEnabled(false);
    QPushButton editArt, clearImage(UiText::tr("Reset"));
    editArt.setObjectName("editArt");
    auto row = new QHBoxLayout;
    row->addWidget(&content);
    row->addWidget(&editArt);
    row->addWidget(&clearImage);
    appearance->addRow(UiText::tr("Home tab screen"), row);
    auto updateArt = [&] {
        const bool bitmap = kWelcomeImageEnabled && content.currentIndex() == 1;
        editArt.setText(bitmap ? UiText::tr("Load image") : UiText::tr("Edit"));
        editArt.setIcon(bitmap && !image.isEmpty() ? QIcon(welcomePixmap(image)) : QIcon());
        clearImage.setVisible(bitmap && !image.isEmpty());
    };
    QObject::connect(&content, &QComboBox::currentIndexChanged, &d, updateArt);
    QObject::connect(&clearImage, &QPushButton::clicked, &d, [&] {
        image.clear();
        updateArt();
    });
    QObject::connect(&editArt, &QPushButton::clicked, &d, [&] {
        if (content.currentIndex() == 0) {
            editWelcomeArt(&d, art);
            return;
        }
        const auto filename = chooseLocalPath(&d, UiText::tr("Load image"));
        if (filename.isEmpty())
            return;
        auto loaded = loadWelcomeImage(filename);
        if (loaded.isEmpty()) {
            QMessageBox::warning(
                &d, UiText::tr("Load image"),
                UiText::tr("Choose a readable PNG, JPEG or BMP up to 32 MiB and 32 megapixels."));
            return;
        }
        image = loaded;
        updateArt();
    });
    updateArt();
    QCheckBox highlightEnabled(UiText::tr("Highlight terminal keywords"));
    highlightEnabled.setObjectName("highlightEnabled");
    highlightEnabled.setChecked(cfg["highlight_enabled"].toBool(true));
    QCheckBox highlightPreserve(UiText::tr("Keep server colors and show tags only"));
    highlightPreserve.setObjectName("highlightPreserveColors");
    highlightPreserve.setChecked(cfg["highlight_preserve_colors"].toBool(false));
    appearance->addRow(&highlightEnabled);
    appearance->addRow(&highlightPreserve);
    QLineEdit highlightWarn(
        cfg["highlight_warn"].toString("CAUTION, WARN, WARNING, 주의, 경고"));
    QLineEdit highlightError(cfg["highlight_error"].toString("ERROR, FAILED, 오류, 실패"));
    QLineEdit highlightCritical(
        cfg["highlight_critical"].toString("CRITICAL, FATAL, 심각, 치명적"));
    highlightWarn.setObjectName("highlightWarn");
    highlightError.setObjectName("highlightError");
    highlightCritical.setObjectName("highlightCritical");
    QString highlightColors[3]{
        cfg["highlight_warn_color"].toString("#f0c674"),
        cfg["highlight_error_color"].toString("#ff8182"),
        cfg["highlight_critical_color"].toString("#ff5572"),
    };
    QPushButton highlightColorButtons[3];
    const char *colorNames[3]{"highlightWarnColor", "highlightErrorColor", "highlightCriticalColor"};
    const char *rowLabels[3]{QT_TRANSLATE_NOOP("UiText", "Warning"),
                             QT_TRANSLATE_NOOP("UiText", "Error"),
                             QT_TRANSLATE_NOOP("UiText", "Critical")};
    QLineEdit *highlightEdits[3]{&highlightWarn, &highlightError, &highlightCritical};
    auto paintSwatch = [&](int i) {
        QPixmap px(14, 14);
        QColor c(highlightColors[i]);
        px.fill(c.isValid() ? c : QColor("#f0c674"));
        highlightColorButtons[i].setIcon(QIcon(px));
        highlightColorButtons[i].setText(highlightColors[i]);
    };
    for (int i = 0; i < 3; ++i) {
        highlightColorButtons[i].setObjectName(colorNames[i]);
        paintSwatch(i);
        QObject::connect(&highlightColorButtons[i], &QPushButton::clicked, &d, [&, i] {
            const auto picked = QColorDialog::getColor(QColor(highlightColors[i]), &d,
                                                       UiText::tr("Highlight color"));
            if (picked.isValid()) {
                highlightColors[i] = picked.name(QColor::HexRgb);
                paintSwatch(i);
            }
        });
        auto hrow = new QHBoxLayout;
        hrow->addWidget(highlightEdits[i], 1);
        hrow->addWidget(&highlightColorButtons[i]);
        appearance->addRow(UiText::tr(rowLabels[i]), hrow);
    }
    QPushButton resetHighlight(UiText::tr("Restore default highlights"));
    resetHighlight.setObjectName("resetHighlight");
    QObject::connect(&resetHighlight, &QPushButton::clicked, &d, [&] {
        highlightEnabled.setChecked(true);
        highlightPreserve.setChecked(false);
        highlightWarn.setText("CAUTION, WARN, WARNING, 주의, 경고");
        highlightError.setText("ERROR, FAILED, 오류, 실패");
        highlightCritical.setText("CRITICAL, FATAL, 심각, 치명적");
        highlightColors[0] = "#f0c674";
        highlightColors[1] = "#ff8182";
        highlightColors[2] = "#ff5572";
        for (int i = 0; i < 3; ++i)
            paintSwatch(i);
    });
    appearance->addRow(&resetHighlight);
    auto updateHighlightUi = [&] {
        const bool on = highlightEnabled.isChecked();
        highlightPreserve.setEnabled(on);
        for (int i = 0; i < 3; ++i) {
            highlightEdits[i]->setEnabled(on);
            highlightColorButtons[i].setEnabled(on);
        }
    };
    QObject::connect(&highlightEnabled, &QCheckBox::toggled, &d, updateHighlightUi);
    updateHighlightUi();
    QComboBox right;
    right.addItems({UiText::tr("Menu"), UiText::tr("Paste"), UiText::tr("Copy selection or paste"),
                    UiText::tr("Do nothing")});
    right.setCurrentIndex(cfg["right"].toInt());
    shortcuts->addRow(UiText::tr("Right-click"), &right);
    QKeySequenceEdit copy(shortcut(cfg, "copy")), paste(shortcut(cfg, "paste"));
    for (auto edit : {&copy, &paste}) {
        edit->setMaximumSequenceLength(1);
        edit->setClearButtonEnabled(true);
    }
    copy.setObjectName("copyShortcut");
    shortcuts->addRow(UiText::tr("Copy"), &copy);
#ifdef Q_OS_WIN
    if (QGuiApplication::platformName() == "windows") {
        constexpr int probe = 0x5250;
        if (RegisterHotKey(nullptr, probe, MOD_CONTROL | MOD_SHIFT, 'C')) {
            UnregisterHotKey(nullptr, probe);
        } else if (GetLastError() == ERROR_HOTKEY_ALREADY_REGISTERED) {
            auto conflict = new QLabel(UiText::tr(
                "Ctrl+Shift+C is registered by another application. "
                "Change the shortcut in settings or disable it in the other app."));
            conflict->setWordWrap(true);
            shortcuts->addRow(conflict);
        }
    }
#endif
    shortcuts->addRow(UiText::tr("Paste"), &paste);
    QPushButton reset(UiText::tr("Restore default shortcuts"));
    QObject::connect(&reset, &QPushButton::clicked, &d, [&] {
        copy.setKeySequence(QKeySequence("Ctrl+Shift+C"));
        paste.setKeySequence(QKeySequence("Ctrl+Shift+V"));
    });
    shortcuts->addRow(&reset);
    QCheckBox extended(UiText::tr("Rogue mode"));
    extended.setObjectName("extendedControls");
    extended.setChecked(cfg["extended_controls"].toBool());
    shortcuts->addRow(&extended);
    auto rogueNote = new QLabel(
        UiText::tr("Converts numpad input into classic Rogue directional controls."));
    rogueNote->setObjectName("rogueModeNote");
    rogueNote->setWordWrap(true);
    shortcuts->addRow(rogueNote);
    auto box = buttons(d, form);
    d.setMinimumWidth(490);
    if (first) {
        auto skip = box->addButton(UiText::tr("Start with defaults"), QDialogButtonBox::ActionRole);
        QObject::connect(skip, &QPushButton::clicked, &d, [&] { d.done(2); });
    }
    for (;;) {
        auto result = d.exec();
        if (!result)
            return false;
        auto next = cfg;
        next["language"] = language.currentData().toString();
        if (result == 1) {
            auto c = copy.keySequence(), v = paste.keySequence();
            if (!c.isEmpty() && c == v) {
                tabs.setCurrentWidget(shortcuts->parentWidget());
                QMessageBox::warning(&d, UiText::tr("Shortcut conflict"),
                                     UiText::tr("Choose different shortcuts for copy and paste."));
                continue;
            }
            auto conflicts = [](QKeySequence k) {
                return !k.isEmpty() && !(k[0].keyboardModifiers() &
                                         (Qt::AltModifier | Qt::MetaModifier | Qt::ShiftModifier));
            };
            if ((conflicts(c) || conflicts(v)) &&
                QMessageBox::question(&d, UiText::tr("Shell input conflict"),
                                      UiText::tr("This shortcut will override shell input. Apply it?"),
                                      QMessageBox::Yes | QMessageBox::No,
                                      QMessageBox::No) != QMessageBox::Yes)
                continue;
            if (gpu.isEnabled())
                next["gpu"] = gpu.isChecked();
            next["light"] = light.isChecked();
            next["fps"] = fps.currentData().toInt();
            next["font"] = font.currentText();
            next["fallback_font"] = fallback.currentData().toString();
            if ((history.value() < cfg["history_lines"].toInt(2048) ||
                 archive.value() < cfg["archive_mib"].toInt(4)) &&
                QMessageBox::question(
                    &d, UiText::tr("Shorter history"),
                    UiText::tr("Older output may be discarded in open sessions. Continue?"),
                    QMessageBox::Yes | QMessageBox::No, QMessageBox::No) != QMessageBox::Yes)
                continue;
            next["history_lines"] = history.value();
            next["archive_mib"] = archive.value();
            next["memory_warning_mib"] = memory.value();
            const auto logDirText = logDir.text().trimmed();
            const auto logDirUtf8 = logDirText.toUtf8();
            if (logDirUtf8.size() > 1024 || logDirUtf8.contains('\0') || logDirUtf8.contains('\n') ||
                logDirUtf8.contains('\r')) {
                tabs.setCurrentWidget(logTab->parentWidget());
                QMessageBox::warning(
                    &d, UiText::tr("Continuous logging"),
                    UiText::tr("Log folder path must be up to 1,024 UTF-8 bytes without line breaks."));
                continue;
            }
            const int interval = updateMode.currentData().toInt();
            next["update_check_interval"] = interval;
            next["update_mode"] = (interval == 0 ? 0 : 1);
            next["update_channel"] = updateChannel.currentData().toString();
            next["log_enabled"] = logEnabled.isChecked();
            next["log_dir"] = logDirText;
            next["log_buffer_mib"] = logBufferMiB.value();
            next["log_flush_secs"] = logFlushSecs.currentData().toInt();
            next["lock_minutes"] = lockMinutes.value();
            next["record_history"] = recordHistory.isChecked();
            next["workspace_mode"] = workspaceMode.currentIndex();
            next["recover_output"] = recoverOutput.isEnabled() && recoverOutput.isChecked();
            next["welcome_art"] = art;
            next["welcome_image"] = image;
            next["show_image"] =
                kWelcomeImageEnabled ? (content.currentIndex() == 1) : cfg["show_image"].toBool();
            auto validKeywords = [](const QString &raw) {
                if (raw.toUtf8().size() > 1024)
                    return false;
                QSet<QByteArray> seen;
                for (const auto &part : raw.split(',')) {
                    const auto trimmed = part.trimmed();
                    if (trimmed.isEmpty())
                        continue;
                    auto utf8 = trimmed.toUtf8();
                    if (utf8.size() > 64)
                        return false;
                    for (char &ch : utf8)
                        if (ch >= 'A' && ch <= 'Z')
                            ch += 'a' - 'A';
                    seen.insert(utf8);
                    if (seen.size() > 64)
                        return false;
                }
                return true;
            };
            if (!validKeywords(highlightWarn.text()) || !validKeywords(highlightError.text()) ||
                !validKeywords(highlightCritical.text())) {
                tabs.setCurrentWidget(appearance->parentWidget());
                QMessageBox::warning(
                    &d, UiText::tr("Keyword highlight"),
                    UiText::tr("Each keyword must be up to 64 bytes, with at most 64 keywords and "
                               "1,024 bytes per level."));
                continue;
            }
            next["highlight_enabled"] = highlightEnabled.isChecked();
            next["highlight_preserve_colors"] = highlightPreserve.isChecked();
            next["highlight_warn"] = highlightWarn.text();
            next["highlight_error"] = highlightError.text();
            next["highlight_critical"] = highlightCritical.text();
            next["highlight_warn_color"] = highlightColors[0];
            next["highlight_error_color"] = highlightColors[1];
            next["highlight_critical_color"] = highlightColors[2];
            next["size"] = size.value();
            next["right"] = right.currentIndex();
            next["extended_controls"] = extended.isChecked();
            next["copy"] = c.toString(QKeySequence::PortableText);
            next["paste"] = v.toString(QKeySequence::PortableText);
        } else if (first) {
            next["font"] = defaultFamily;
        }
        if (next["log_enabled"].toBool(false) && !cfg["log_enabled"].toBool(false)) {
            if (QMessageBox::question(
                    &d, UiText::tr("Continuous logging"),
                    UiText::tr("Save continuous plain-text session logs? Shell output may include "
                               "tokens, commands and sensitive data. You can pause logging per tab."),
                    QMessageBox::Yes | QMessageBox::No, QMessageBox::No) != QMessageBox::Yes)
                continue;
        }
        const bool enable = next["recover_output"].toBool();
        const bool hadOutput = cfg["recover_output"].toBool();
        const bool disableLayout =
            cfg["workspace_mode"].toInt() && cfg["record_history"].toBool(true) &&
            (!next["workspace_mode"].toInt() || !next["record_history"].toBool(true));
        if (enable && !hadOutput) {
            if (QMessageBox::question(
                    &d, UiText::tr("Workspace recovery"),
                    UiText::tr("Save encrypted output for all tabs in the workspace? Each tab keeps up "
                               "to 2,000 rows or 2 MiB. Output may include commands and sensitive data. "
                               "Saving pauses while locked."),
                    QMessageBox::Yes | QMessageBox::No, QMessageBox::No) != QMessageBox::Yes ||
                !prepareOutput || !prepareOutput(&d))
                continue;
        } else if (disableLayout || (hadOutput && !enable)) {
            const auto message =
                disableLayout
                    ? UiText::tr(
                          "Delete saved layouts and any encrypted output? Manually saved logs are kept.")
                    : UiText::tr("Delete encrypted output and keep the saved layout? Manually saved "
                                 "logs are kept.");
            if (QMessageBox::question(&d, UiText::tr("Workspace recovery"), message,
                                      QMessageBox::Yes | QMessageBox::No,
                                      QMessageBox::No) != QMessageBox::Yes)
                continue;
        }
        next["complete"] = true;
        try {
            store_settings(rs(root), rs(QString::fromUtf8(QJsonDocument(next).toJson())));
        } catch (const std::exception &) {
            QMessageBox::critical(
                parent, UiText::tr("Cannot save settings"),
                QDir::toNativeSeparators(qs(settings_file_path(rs(root)))) +
                    UiText::tr(" · Check write permissions and free space in this folder. If this "
                               "is a read-only folder (for example, Program Files), move the app "
                               "to a writable folder."));
            continue;
        }
        cfg = next;
        if (updater) {
            const QString committedChannel =
                cfg["update_channel"].toString(QStringLiteral("stable"));
            if (committedChannel != checkedChannel)
                updater->cancel_update_check();
            updater->set_channel(rs(committedChannel));
            if (checkedChannel != savedChannel)
                setUpdateMode(savedInterval);
        }
        return true;
    }
}
