#pragma once
#include "rp/src/main.cxx.h"
#include <QtWidgets>
#include "gpu.h"
#include "i18n.h"
#ifdef Q_OS_WIN
#include <qt_windows.h>
#include "windowsfile.h"
#endif

inline QString qs(const rust::String &s) { return QString::fromUtf8(s.data(), s.size()); }
inline rust::String rs(const QString &s) { return rust::String(s.toStdString()); }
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

inline QString chooseLocalPath(QWidget *parent, const QString &title, bool folder = false) {
#ifdef Q_OS_WIN
    if (QGuiApplication::platformName() == "windows" && !qApp->property("selfTest").toBool()) {
        std::wstring path;
        const auto kind = folder ? FileChoice::Folder : FileChoice::Open;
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
    SecretEdit() {
        setEchoMode(NoEcho);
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

inline bool configure(QWidget *parent, const QString &root, QJsonObject &cfg, const QString &actual,
                      const QString &device = {}) {
    QDialog d(parent);
    bool first = !cfg["complete"].toBool();
    d.setWindowTitle(first ? UiText::tr("Rusty Plumber · First run")
                           : UiText::tr("Rendering and input settings"));
    QFormLayout form(&d);
    form.addRow(new QLabel(UiText::tr("Settings folder · ") + QDir::toNativeSeparators(root)));
    QComboBox language;
    for (const auto &code : Languages::available())
        language.addItem(code == "en" ? QString("English") : QLocale(code).nativeLanguageName(), code);
    language.setObjectName("language");
    const auto initial = language.findData(cfg["language"].toString());
    language.setCurrentIndex(initial < 0 ? language.findData("ko") : initial);
    form.addRow(UiText::tr("Language"), &language);
    QLabel renderer, deviceTitle, deviceName;
    for (auto label : {&renderer, &deviceName}) {
        label->setTextFormat(Qt::PlainText);
        label->setWordWrap(true);
        label->setTextInteractionFlags(Qt::TextSelectableByMouse);
    }
    form.addRow(UiText::tr("Current renderer"), &renderer);
    form.addRow(&deviceTitle, &deviceName);
    QCheckBox gpu(UiText::tr("Use GPU acceleration · May increase power consumption"));
    gpu.setChecked(cfg["gpu"].toBool());
    form.addRow(&gpu);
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
            mode = !probe                  ? "CPU Raster"
                   : detected.isEmpty()    ? UiText::tr("OpenGL · Could not identify device")
                   : softwareGpu(detected) ? UiText::tr("CPU Raster · OpenGL software renderer")
                                           : UiText::tr("OpenGL · Will apply when a session starts");
        }
        renderer.setText(mode);
        deviceTitle.setText(probe ? UiText::tr("Detected device") : UiText::tr("Active GPU"));
        deviceName.setText(probe ? (detected.isEmpty() ? UiText::tr("Unavailable") : detected)
                                 : (device.isEmpty() ? UiText::tr("Not in use") : device));
    };
    QObject::connect(&gpu, &QCheckBox::toggled, &d, updateGpu);
    updateGpu();
    QComboBox fps;
    fps.addItems({"30", "60", "120"});
    fps.setCurrentText(QString::number(cfg["fps"].toInt()));
    form.addRow(UiText::tr("Frame limit (FPS)"), &fps);
    QCheckBox light(UiText::tr("Light terminal"));
    light.setChecked(cfg["light"].toBool());
    form.addRow(&light);
    QComboBox font;
    for (const auto &name : QFontDatabase::families())
        if (name == "D2Coding" || QFontDatabase::isFixedPitch(name))
            font.addItem(name);
    auto family = cfg["font"].toString();
    if (font.findText(family) < 0)
        family = QFontDatabase::systemFont(QFontDatabase::FixedFont).family();
    font.setCurrentText(family);
    form.addRow(UiText::tr("Monospace font"), &font);
    QComboBox fallback;
    fallback.setObjectName("fallbackFont");
    fallback.addItem(UiText::tr("Automatic"), QString());
    for (const auto &name : QFontDatabase::families())
        if (name == "Pretendard Variable" || name == "D2Coding" || !QFontDatabase::isPrivateFamily(name))
            fallback.addItem(name, name);
    const auto savedFallback = cfg["fallback_font"].toString();
    if (!savedFallback.isEmpty() && fallback.findData(savedFallback) < 0)
        fallback.addItem(UiText::tr("%1 (unavailable)").arg(savedFallback), savedFallback);
    fallback.setCurrentIndex(qMax(0, fallback.findData(savedFallback)));
    form.addRow(UiText::tr("Fallback font"), &fallback);
    QSpinBox size;
    size.setRange(6, 48);
    size.setValue(cfg["size"].toInt());
    form.addRow(UiText::tr("Size (pt)"), &size);
    QComboBox right;
    right.addItems({UiText::tr("Menu"), UiText::tr("Paste"), UiText::tr("Copy selection or paste"),
                    UiText::tr("Do nothing")});
    right.setCurrentIndex(cfg["right"].toInt());
    form.addRow(UiText::tr("Right-click"), &right);
    QKeySequenceEdit copy(shortcut(cfg, "copy")), paste(shortcut(cfg, "paste"));
    for (auto edit : {&copy, &paste}) {
        edit->setMaximumSequenceLength(1);
        edit->setClearButtonEnabled(true);
    }
    form.addRow(UiText::tr("Copy"), &copy);
    form.addRow(UiText::tr("Paste"), &paste);
    QPushButton reset(UiText::tr("Restore default shortcuts"));
    QObject::connect(&reset, &QPushButton::clicked, &d, [&] {
        copy.setKeySequence(QKeySequence("Ctrl+Shift+C"));
        paste.setKeySequence(QKeySequence("Ctrl+Shift+V"));
    });
    form.addRow(&reset);
    auto box = buttons(d, form);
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
            next["gpu"] = gpu.isChecked();
            next["light"] = light.isChecked();
            next["fps"] = fps.currentText().toInt();
            next["font"] = font.currentText();
            next["fallback_font"] = fallback.currentData().toString();
            next["size"] = size.value();
            next["right"] = right.currentIndex();
            next["copy"] = c.toString(QKeySequence::PortableText);
            next["paste"] = v.toString(QKeySequence::PortableText);
        }
        next["complete"] = true;
        try {
            store_settings(rs(root), rs(QString::fromUtf8(QJsonDocument(next).toJson())));
        } catch (const std::exception &) {
            QMessageBox::critical(
                parent, UiText::tr("Cannot save settings"),
                root + UiText::tr(" · Check write permissions and free space in this folder."));
            continue;
        }
        cfg = next;
        return true;
    }
}
