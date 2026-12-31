#pragma once
#include "dialogs.h"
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
        auto inserted = source->text();
        if (inserted.size() <= maxPasteBytes) {
            auto insertedBytes = inserted.toUtf8();
            if (insertedBytes.size() <= maxPasteBytes) {
                const auto cursor = textCursor();
                auto remaining = toPlainText();
                const auto originalSize = remaining.size();
                remaining.remove(cursor.selectionStart(), cursor.selectionEnd() - cursor.selectionStart());
                auto remainingBytes = remaining.toUtf8();
                remaining.resize(originalSize);
                remaining.fill(QChar(0));
                const bool fits = remainingBytes.size() + insertedBytes.size() <= maxPasteBytes;
                remainingBytes.fill(0);
                if (fits)
                    insertPlainText(inserted);
            }
            insertedBytes.fill(0);
        }
        inserted.fill(QChar(0));
    }

  public:
    static constexpr int maxPasteBytes = 1024 * 1024;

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
        setPlaceholderText(UiText::tr("Input is hidden."));
        showBody(false);
        connect(this, &QPlainTextEdit::textChanged, this, [this] {
            const int previous = mask;
            do {
                mask = QRandomGenerator::global()->bounded(8, 17);
            } while (mask == previous);
            viewport()->update();
        });
    }
    ~KeyBody() override {
        QSignalBlocker guard(this);
        clear();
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

inline bool loadKeyFileIntoBody(QWidget *parent, KeyBody *body, KeyEye *eye) {
    const auto path = chooseLocalPath(parent, UiText::tr("Choose a private key"));
    if (path.isEmpty() || !parent->isVisible())
        return false;
    QFile file(path);
    if (!file.open(QIODevice::ReadOnly)) {
        QMessageBox::warning(parent, UiText::tr("SSH private key"),
                             UiText::tr("Could not read the private key file."));
        return false;
    }
    QByteArray raw = file.read(KeyBody::maxPasteBytes + 1);
    if (raw.size() > KeyBody::maxPasteBytes) {
        raw.fill(0);
        QMessageBox::warning(parent, UiText::tr("SSH private key"),
                             UiText::tr("Private key exceeds 1 MiB."));
        return false;
    }
    QString text = QString::fromUtf8(raw);
    raw.fill(0);
    if (text.trimmed().isEmpty()) {
        text.fill(QChar(0));
        QMessageBox::warning(parent, UiText::tr("SSH private key"),
                             UiText::tr("The selected file is empty."));
        return false;
    }
    if (eye)
        eye->setChecked(false);
    body->setPlainText(text);
    text.fill(QChar(0));
    return true;
}
