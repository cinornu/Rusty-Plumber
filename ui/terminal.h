#pragma once
#include "dialogs.h"
#include "frame.h"
#include "keymap.h"
#include "theme.h"
#include <QOpenGLWidget>
#include <QOpenGLFunctions>
#include <functional>
#include <chrono>

inline bool sameTarget(Token a, Token b) { return a.session == b.session && a.attempt == b.attempt; }
inline bool pasteAllowed(const State &s, Token id, bool focused, bool accepted) {
    return accepted && focused && s.phase == Phase::Online && sameTarget(s.id, id);
}
inline QByteArray pasted(QString text, bool bracketed) {
    auto data = text.toUtf8();
    if (bracketed)
        return "\x1b[200~" + data + "\x1b[201~";
    return data;
}

class Surface final : public QOpenGLWidget {
  public:
    using QOpenGLWidget::QOpenGLWidget;
    std::function<void()> failed;
    std::function<void(QPainter &)> draw;
    QString device;
    bool ready = false, displayed = false;
    ~Surface() override {
        if (context())
            disconnect(context(), nullptr, this, nullptr);
    }
    void initializeGL() override {
        if (!context() || !context()->isValid()) {
            failed();
            return;
        }
        auto name = context()->functions()->glGetString(GL_RENDERER);
        device = name ? QString::fromUtf8(reinterpret_cast<const char *>(name)).trimmed() : QString();
        connect(context(), &QOpenGLContext::aboutToBeDestroyed, this, [this] { failed(); });
    }
    void paintGL() override {
        if (!isValid() || !context()->isValid() || device.isEmpty() || softwareGpu(device)) {
            failed();
            return;
        }
        QPainter p(this);
        if (!p.isActive()) {
            failed();
            return;
        }
        draw(p);
        ready = true;
    }
};

class Terminal final : public QWidget {
    Core &core;
    bool pending = false;
    bool inputFocused() const { return inputTarget && hasFocus() && isActiveWindow(); }
    Frame frame{};
    std::vector<Row> lines;
    Surface *gl = nullptr;
    bool localChange = true, movingGpu = false;
    bool blocked = false, light = false, dragging = false;
    bool highlightEnabled = true, highlightPreserveColors = false;
    QColor highlightColors[3]{QColor("#f0c674"), QColor("#ff8182"), QColor("#ff5572")};
    qreal cw = 9, ch = 18, baseline = 14;
    int columns = 80, rows = 24;
    int angleRemainder = 0, pixelRemainder = 0, remoteRemainder = 0;
    int anchor = -1, tip = -1, right = 0;
    QKeySequence copyKey, pasteKey;
    QString preedit;
    bool resettingIme = false, committed = false, hadPreedit = false;
    Qt::MouseButton reported = Qt::NoButton;
    qreal gutterWidth() const { return qMax<qreal>(10, qCeil(cw) + 2); }
    qreal leftMargin() const { return 3 + gutterWidth(); }
    QRectF cell(int x, int y, int width = 1) const {
        return {leftMargin() + x * cw, 6 + y * ch, width * cw, ch};
    }
    QPoint position(QPoint p) const {
        return {qBound(0, int((p.x() - leftMargin()) / cw), columns - 1),
                qBound(0, int((p.y() - 6) / ch), rows - 1)};
    }
    int index(QPoint p) const {
        auto at = position(p);
        return at.y() * columns + at.x();
    }
    bool selected(const Glyph &g) const {
        int i = g.y * columns + g.x;
        return i + (g.wide ? 1 : 0) >= qMin(anchor, tip) && i <= qMax(anchor, tip);
    }
    QColor color(uint n) const { return Theme::color(n, light); }
    void draw(QPainter &p, const QRegion &region = {}) {
        ++paints;
        p.setRenderHint(QPainter::TextAntialiasing);
        p.fillRect(rect(), color(257));
        p.setPen(color(256));
        if (phase == Phase::Idle) {
            p.drawText(rect(), Qt::AlignCenter, UiText::tr("Select Connect to start an SSH session"));
            return;
        }
        QFont regular = font(), bold = regular;
        bold.setBold(true);
        auto tagColor = [this](uint level) -> QColor {
            const auto &base = highlightColors[level - 1];
            return light ? base.darker(145) : base;
        };
        for (const auto &row : lines) {
            if (highlightEnabled && row.tag >= 1 && row.tag <= 3) {
                QRectF gutter(2, 6 + row.y * ch, gutterWidth() - 1, ch);
                if (region.isEmpty() || region.intersects(gutter.toAlignedRect().adjusted(-2, -2, 2, 2))) {
                    const auto accent = tagColor(row.tag);
                    p.fillRect(QRectF(gutter.x(), gutter.y() + 2, 2.0, ch - 4), accent);
                    p.setPen(accent);
                    p.setFont(bold);
                    static constexpr const char *symbols[3] = {"!", "×", "‼"};
                    p.drawText(gutter.adjusted(2, 0, 0, 0), Qt::AlignCenter,
                               QString::fromUtf8(symbols[row.tag - 1]));
                }
            }
            for (const auto &g : row.cells) {
                auto r = cell(g.x, g.y, g.wide ? 2 : 1);
                if (!region.isEmpty() && !region.intersects(r.toAlignedRect().adjusted(-2, -2, 2, 2)))
                    continue;
                const bool marked = selected(g);
                const bool hasServerColor = g.fg != 256 || g.bg != 257;
                const bool applyHighlight = highlightEnabled && g.highlight >= 1 && g.highlight <= 3 &&
                                            (!highlightPreserveColors || !hasServerColor);
                if (marked) {
                    p.fillRect(r, Theme::selection);
                } else {
                    if (g.bg != 257)
                        p.fillRect(r, color(g.bg));
                    if (applyHighlight) {
                        QColor tint = highlightColors[g.highlight - 1];
                        tint.setAlpha(light ? 48 : 54);
                        p.fillRect(r, tint);
                    }
                }
                if (!g.underline && (!g.len || (g.len == 1 && row.text.data()[g.start] == ' ')))
                    continue;
                p.setPen(marked ? Qt::white : applyHighlight ? tagColor(g.highlight) : color(g.fg));
                p.setFont((g.bold || applyHighlight) ? bold : regular);
                p.drawText(QPointF(r.x(), r.y() + baseline), glyphText(row, g));
                if (g.underline)
                    p.drawLine(r.bottomLeft() - QPointF(0, 1), r.bottomRight() - QPointF(0, 1));
            }
        }
        auto caret = cell(frame.x, frame.y);
        if (phase == Phase::Online && frame.cursor && hasFocus()) {
            const qreal stroke = 1.0;
            const QColor caretColor = color(256);
            p.fillRect(QRectF(caret.left(), caret.top(), caret.width(), stroke), caretColor);
            p.fillRect(QRectF(caret.left(), caret.bottom() - stroke, caret.width(), stroke),
                       caretColor);
            p.fillRect(QRectF(caret.left(), caret.top(), stroke, caret.height()), caretColor);
            p.fillRect(QRectF(caret.right() - stroke, caret.top(), stroke, caret.height()),
                       caretColor);
        }
        if (!preedit.isEmpty()) {
            p.setFont(regular);
            caret.setWidth(fontMetrics().horizontalAdvance(preedit) + 3);
            p.fillRect(caret, Theme::caret);
            p.setPen(Qt::white);
            p.drawText(caret, Qt::AlignVCenter, preedit);
            p.drawLine(caret.bottomLeft(), caret.bottomRight());
        }
    }
    void metricsChanged() {
        QFontMetricsF fm(font(), this);
        const auto scale = devicePixelRatioF();
        auto snap = [scale](qreal value) { return qCeil(value * scale) / scale; };
        cw = snap(fm.horizontalAdvance('M'));
        ch = snap(fm.height() + 2);
        baseline = snap(fm.ascent() + 1);
        const int cols = qBound(2, int((width() - leftMargin() - 6) / cw), 500);
        const int heightInRows = qBound(1, int((height() - 12) / ch), 250);
        if (cols != columns || heightInRows != rows) {
            columns = cols;
            rows = heightInRows;
            core.resize(columns, rows);
            dragging = false;
            anchor = tip = -1;
        }
        if (gl)
            gl->setGeometry(rect());
        dirty();
    }
    void dropSurface(bool immediate = false) {
        if (!gl)
            return;
        auto old = gl;
        gl = nullptr;
        old->failed = [] {};
        old->draw = [](QPainter &) {};
        old->hide();
        if (immediate)
            delete old;
        else
            old->deleteLater();
    }
    void fallback() {
        blocked = true;
        dropSurface();
        renderer = UiText::tr(
            "CPU Raster · OpenGL initialization failed, software rendering detected or device lost");
        dirty();
    }
    void enableGpu() {
        renderer = UiText::tr("Checking OpenGL");
        gl = new Surface(this);
        gl->setAttribute(Qt::WA_TransparentForMouseEvents);
        gl->setGeometry(rect());
        QPointer<Surface> current(gl);
        gl->failed = [this, current] {
            QTimer::singleShot(0, this, [this, current] {
                if (current && gl == current.data())
                    fallback();
            });
        };
        gl->draw = [this](QPainter &p) { draw(p); };
        connect(gl, &QOpenGLWidget::frameSwapped, this, [this, current] {
            if (current && gl == current.data() && gl->ready) {
                gl->displayed = true;
                renderer = UiText::tr("OpenGL (frame displayed)");
            }
        });
        gl->show();
        QTimer::singleShot(1800, this, [this, current] {
            if (current && gl == current.data() && isVisible() && !window()->isMinimized() && !gl->ready)
                fallback();
        });
    }
    bool send(QByteArray data) {
        if (phase != Phase::Online || !inputFocused() || data.isEmpty())
            return false;
        if (data.size() > 65536) {
            notice(UiText::tr("Input is limited to 64 KiB at a time."));
            return false;
        }
        rust::Vec<uint8_t> bytes;
        bytes.reserve(data.size());
        for (unsigned char c : data)
            bytes.push_back(c);
        if (!core.input(id, std::move(bytes))) {
            notice(UiText::tr("The connection changed or the input queue is full."));
            return false;
        }
        if (frame.offset) {
            core.scroll(-100000);
            dirty();
        }
        return true;
    }
    void cancelComposition() {
        if (preedit.isEmpty())
            return;
        preedit.clear();
        QScopedValueRollback<bool> guard(resettingIme, true);
        QGuiApplication::inputMethod()->reset();
    }
    bool commitComposition() {
        if (preedit.isEmpty())
            return true;
        if (!inputFocused() || phase != Phase::Online)
            return false;
        const auto target = id;
        committed = false;
        QGuiApplication::inputMethod()->commit();
        if (!inputFocused() || !sameTarget(id, target) || phase != Phase::Online)
            return false;
        if (!preedit.isEmpty() || !committed) {
            notice(UiText::tr("Finish composing the text and try again."));
            return false;
        }
        return true;
    }
    enum class ClipboardAction { None, Copy, Paste };
    ClipboardAction clipboardAction(const QKeyEvent &event) const {
        const auto mods = event.modifiers() & ~(Qt::KeypadModifier | Qt::GroupSwitchModifier);
        const auto sequence = QKeySequence(QKeyCombination(mods, Qt::Key(event.key())));
        if (!copyKey.isEmpty() && sequence == copyKey)
            return ClipboardAction::Copy;
        if ((!pasteKey.isEmpty() && sequence == pasteKey) ||
            (mods == Qt::ShiftModifier && event.key() == Qt::Key_Insert))
            return ClipboardAction::Paste;
        if (copyKey == QKeySequence("Ctrl+Shift+C") && mods == Qt::ControlModifier &&
            event.key() == Qt::Key_Insert)
            return ClipboardAction::Copy;
        return ClipboardAction::None;
    }
    static QString glyphText(const Row &row, const Glyph &g) {
        return g.len ? QString::fromUtf8(row.text.data() + g.start, g.len) : QString();
    }
    QString selectedRow(const Row &row) const {
        QString text;
        for (const auto &g : row.cells)
            if (selected(g))
                text += glyphText(row, g);
        return text;
    }
    QRegion updateRows(Frame &next) {
        QRegion damage;
        if (next.offset != frame.offset || next.rows != lines.size()) {
            dragging = false;
            anchor = tip = -1;
        }
        lines.resize(next.rows);
        for (auto &row : next.changes) {
            damage += QRectF(0, 6 + row.y * ch, width(), ch).toAlignedRect().adjusted(0, -2, 0, 2);
            auto &old = lines.at(row.y);
            if (anchor >= 0 && !dragging && row.y >= qMin(anchor, tip) / columns &&
                row.y <= qMax(anchor, tip) / columns && selectedRow(old) != selectedRow(row))
                anchor = tip = -1;
            old = std::move(row);
        }
        return damage;
    }
    void copy() {
        const auto text = selectedText();
        if (!text.isEmpty())
            QApplication::clipboard()->setText(text);
    }
    void paste() {
        if (!inputFocused() || phase != Phase::Online)
            return;
        const auto target = id;
        const auto text = QApplication::clipboard()->text();
        if (text.size() > 65536 || text.toUtf8().size() + (core.modes().paste ? 12 : 0) > 65536) {
            notice(UiText::tr("The pasted text exceeds the input limit."));
            return;
        }
        if (text.isEmpty())
            return;
        if (text.contains(QChar(27)) || text.contains(QChar(0))) {
            notice(UiText::tr("Paste blocked because it contains ESC or NUL."));
            return;
        }
        if (!commitComposition() || !sameTarget(id, target))
            return;
        if (text.contains('\n') || text.contains('\r')) {
            QDialog d(this);
            d.setWindowTitle(UiText::tr("Confirm multiline paste"));
            QFormLayout form(&d);
            QPlainTextEdit preview;
            preview.setPlainText(text);
            preview.setReadOnly(true);
            form.addRow(UiText::tr("Destination"), new QLabel(endpoint));
            form.addRow(&preview);
            form.addRow(new QLabel(UiText::tr("Line breaks may execute commands.")));
            auto box = buttons(d, form);
            box->button(QDialogButtonBox::Cancel)->setDefault(true);
            connect(qApp, &QGuiApplication::applicationStateChanged, &d, [&](Qt::ApplicationState s) {
                if (s != Qt::ApplicationActive)
                    d.reject();
            });
            connect(qApp, &QApplication::focusChanged, &d, [&](QWidget *, QWidget *to) {
                if (d.isVisible() && to && to != &d && !d.isAncestorOf(to))
                    d.reject();
            });
            previewDialog = &d;
            bool ok = d.exec() == QDialog::Accepted;
            previewDialog = nullptr;
            if (!ok || !sameTarget(id, target))
                return;
        }
        if (pasteAllowed(core.state(), target, inputFocused(), true))
            send(pasted(text, core.modes().paste));
    }
    void menu(QPoint point) {
        QMenu m;
        auto c = m.addAction(UiText::tr("Copy")), v = m.addAction(UiText::tr("Paste"));
        c->setEnabled(anchor >= 0);
        v->setEnabled(phase == Phase::Online);
        auto token = id;
        auto choice = m.exec(point);
        if (!sameTarget(token, id))
            return;
        if (choice == c)
            copy();
        if (choice == v)
            paste();
    }
    static int mouseCode(Qt::MouseButton button) {
        return button == Qt::RightButton ? 2 : button == Qt::MiddleButton ? 1 : 0;
    }
    bool mouseReport(QPoint pos, int code, bool release) {
        auto at = position(pos) + QPoint(1, 1);
        if (core.modes().sgr)
            return send(QString("\x1b[<%1;%2;%3%4")
                            .arg(code)
                            .arg(at.x())
                            .arg(at.y())
                            .arg(release ? "m" : "M")
                            .toLatin1());
        else if (at.x() < 224 && at.y() < 224)
            return send(QByteArray("\x1b[M") + char(32 + (release ? 3 : code)) + char(32 + at.x()) +
                        char(32 + at.y()));
        return false;
    }

  public:
    std::function<void()> scheduleFrame, activated;
    bool inputTarget = false;
    QString selectedText() const {
        if (anchor < 0)
            return {};
        QStringList selectedLines;
        for (int y = qMin(anchor, tip) / columns;
             y <= qMax(anchor, tip) / columns && y < int(lines.size()); ++y)
            selectedLines.append(selectedRow(lines[y]));
        return selectedLines.join('\n');
    }
    bool checkClipboard();
    bool handleCopyChord(bool repeat) {
        QKeyEvent key(QEvent::KeyPress, Qt::Key_C, Qt::ControlModifier | Qt::ShiftModifier, {}, repeat);
        if (clipboardAction(key) == ClipboardAction::None)
            return false;
        keyPressEvent(&key);
        return true;
    }
    void flushFrame() {
        if (!pending || !isVisible() || window()->isMinimized())
            return;
        pending = false;
        ++requests;
        auto next = core.frame();
        const bool cursorMoved =
            frame.cursor != next.cursor || frame.x != next.x || frame.y != next.y;
        bool all = localChange || next.offset != frame.offset || anchor >= 0 ||
                   !preedit.isEmpty() || hadPreedit;
        hadPreedit = !preedit.isEmpty();
        localChange = false;
        QRegion damage = updateRows(next);
        if (cursorMoved) {
            damage += cell(frame.x, frame.y).toAlignedRect().adjusted(-2, -2, 2, 2);
            damage += cell(next.x, next.y).toAlignedRect().adjusted(-2, -2, 2, 2);
        }
        frame = std::move(next);
        if (gl) {
            if (gl->ready && (!gl->isValid() || !gl->context()->isValid()))
                fallback();
            else
                gl->update();
        } else if (all)
            update();
        else if (!damage.isEmpty())
            update(damage);
        if (hasFocus())
            QGuiApplication::inputMethod()->update(Qt::ImCursorRectangle);
    }
    QString endpoint, renderer = "CPU Raster";
    Phase phase = Phase::Idle;
    Token id{};
    QDialog *previewDialog = nullptr;
    std::function<void(QString)> notice;
    QString gpuDevice() const {
        if (!gl)
            return {};
        return gl->ready && !gl->device.isEmpty() ? gl->device : UiText::tr("Checking");
    }
    std::function<void(int)> closedAction;
    bool recoveredKey(QKeyEvent *e, QPlainTextEdit *view) {
        if (clipboardAction(*e) == ClipboardAction::Copy) {
            view->copy();
            return true;
        }
        return closedKey(e);
    }
    QString diagnostics() const {
        return UiText::tr("Received %1 B · Updates %2 / Paints %3%4")
            .arg(frame.bytes)
            .arg(requests)
            .arg(paints)
            .arg(frame.full ? UiText::tr(" · Older lines may have been discarded") : "");
    }
    quint64 requests = 0, paints = 0;
    explicit Terminal(Core &c) : core(c) {
        setFocusPolicy(Qt::StrongFocus);
        setAttribute(Qt::WA_InputMethodEnabled);
        setMinimumSize(280, 160);
        setCursor(Qt::IBeamCursor);
    }
    ~Terminal() override { dropSurface(); }
    void dirty(bool local = true) {
        localChange |= local;
        pending = true;
        if (scheduleFrame && isVisible())
            scheduleFrame();
    }
    static QFont terminalFont(const QJsonObject &cfg) {
        auto f = QFontDatabase::systemFont(QFontDatabase::FixedFont);
        const auto installed = QFontDatabase::families();
        const auto primary = cfg["font"].toString();
        const auto fallback = cfg["fallback_font"].toString();
        QStringList families{installed.contains(primary) ? primary : f.family()};
        if (!families.contains(fallback) && installed.contains(fallback))
            families.append(fallback);
        f.setFamilies(families);
        Theme::smooth(f);
        f.setPointSize(cfg["size"].toInt());
        return f;
    }
    quint64 historyEstimate(const QJsonObject &cfg) const {
        return history_bytes(columns, rows, cfg["history_lines"].toInt(2048),
                             cfg["archive_mib"].toInt(4));
    }
    void apply(const QJsonObject &cfg) {
        core.set_limits(cfg["history_lines"].toInt(2048), cfg["archive_mib"].toInt(4));
        highlightEnabled = cfg["highlight_enabled"].toBool(true);
        highlightPreserveColors = cfg["highlight_preserve_colors"].toBool(false);
        auto pickColor = [&](const char *key, const char *fallback) {
            QColor c(cfg[key].toString(fallback));
            return c.isValid() ? c : QColor(fallback);
        };
        highlightColors[0] = pickColor("highlight_warn_color", "#f0c674");
        highlightColors[1] = pickColor("highlight_error_color", "#ff8182");
        highlightColors[2] = pickColor("highlight_critical_color", "#ff5572");
        core.set_highlight(
            highlightEnabled, rs(cfg["highlight_warn"].toString("CAUTION, WARN, WARNING, 주의, 경고")),
            rs(cfg["highlight_error"].toString("ERROR, FAILED, 오류, 실패")),
            rs(cfg["highlight_critical"].toString("CRITICAL, FATAL, 심각, 치명적")));
        light = cfg["light"].toBool();
        right = cfg["right"].toInt();
        copyKey = shortcut(cfg, "copy");
        pasteKey = shortcut(cfg, "paste");
        setFont(terminalFont(cfg));
        if (!gpuRequested(cfg)) {
            blocked = false;
            dropSurface();
            renderer = "CPU Raster";
        } else if (!blocked && !gl)
            enableGpu();
        else if (gl)
            renderer =
                gl->displayed ? UiText::tr("OpenGL (frame displayed)") : UiText::tr("Checking OpenGL");
        else if (blocked)
            renderer = UiText::tr("CPU Raster · Turn GPU off and back on to retry");
        metricsChanged();
    }
    void transition(const State &s) {
        if (!sameTarget(id, s.id) || s.phase != Phase::Online) {
            if (previewDialog)
                previewDialog->reject();
            if (hasFocus())
                cancelComposition();
            else
                preedit.clear();
            reported = Qt::NoButton;
            dragging = false;
        }
        if (!sameTarget(id, s.id)) {
            anchor = tip = -1;
            angleRemainder = pixelRemainder = remoteRemainder = 0;
            frame = Frame{};
            lines.clear();
        }
        id = s.id;
        phase = s.phase;
        dirty();
    }
    void prepareMove() {
        movingGpu = gl != nullptr;
        if (movingGpu)
            dropSurface(true);
    }
    void finishMove() {
        if (std::exchange(movingGpu, false))
            enableGpu();
    }
    void simulateFailure() { fallback(); }

  protected:
    void resizeEvent(QResizeEvent *) override { metricsChanged(); }
    void showEvent(QShowEvent *) override { dirty(); }
    void paintEvent(QPaintEvent *e) override {
        if (!gl) {
            QPainter p(this);
            draw(p, e->region());
        }
    }
    void focusOutEvent(QFocusEvent *e) override {
        cancelComposition();
        reported = Qt::NoButton;
        remoteRemainder = 0;
        dragging = false;
        dirty();
        QWidget::focusOutEvent(e);
    }
    void focusInEvent(QFocusEvent *e) override {
        if (activated)
            activated();
        dirty();
        QWidget::focusInEvent(e);
    }
    QVariant inputMethodQuery(Qt::InputMethodQuery query) const override {
        if (query == Qt::ImCursorRectangle)
            return cell(frame.x, frame.y);
        if (query == Qt::ImEnabled)
            return phase == Phase::Online;
        return QWidget::inputMethodQuery(query);
    }
    void inputMethodEvent(QInputMethodEvent *e) override {
        if (resettingIme || phase != Phase::Online || !inputFocused())
            return;
        preedit = e->preeditString();
        if (!e->commitString().isEmpty())
            committed = send(e->commitString().toUtf8());
        dirty();
        e->accept();
    }
    bool event(QEvent *e) override {
        if (e->type() == QEvent::DevicePixelRatioChange)
            metricsChanged();
        if (e->type() == QEvent::ShortcutOverride &&
            clipboardAction(*static_cast<QKeyEvent *>(e)) != ClipboardAction::None) {
            e->accept();
            return true;
        }
        if (e->type() == QEvent::KeyPress && (static_cast<QKeyEvent *>(e)->key() == Qt::Key_Tab ||
                                              static_cast<QKeyEvent *>(e)->key() == Qt::Key_Backtab)) {
            keyPressEvent(static_cast<QKeyEvent *>(e));
            return true;
        }
        return QWidget::event(e);
    }
    bool closedKey(QKeyEvent *e) {
        if (phase == Phase::Closed && !e->isAutoRepeat() && closedAction &&
            !(e->modifiers() & (Qt::ControlModifier | Qt::AltModifier | Qt::MetaModifier)) &&
            (e->key() == Qt::Key_R || e->key() == Qt::Key_S || e->key() == Qt::Key_Return ||
             e->key() == Qt::Key_Enter)) {
            closedAction(e->key());
            return true;
        }
        return false;
    }
    void keyPressEvent(QKeyEvent *e) override {
        if (closedKey(e))
            return;
        const auto action = clipboardAction(*e);
        if (action != ClipboardAction::None) {
            e->accept();
            if (!e->isAutoRepeat()) {
                if (action == ClipboardAction::Copy)
                    copy();
                else
                    paste();
            }
            return;
        }
        const int k = e->key();
        if ((k == Qt::Key_Tab || k == Qt::Key_Backtab) && !commitComposition())
            return;
        if (phase != Phase::Online || !preedit.isEmpty())
            return;
        if ((k == Qt::Key_PageUp || k == Qt::Key_PageDown) && e->modifiers() == Qt::ShiftModifier) {
            core.scroll(k == Qt::Key_PageUp ? rows : -rows);
            dirty();
            return;
        }
        if (k >= Qt::Key_Escape) {
            const auto special = terminalKey(k, e->modifiers(), core.modes().app_cursor);
            if (!special.isEmpty()) {
                send(special);
                return;
            }
        }
        QByteArray bytes;
        if (k == Qt::Key_Return || k == Qt::Key_Enter)
            bytes = "\r";
        else if (k == Qt::Key_Backspace)
            bytes = "\x7f";
        else if (k == Qt::Key_Escape)
            bytes = "\x1b";
        else if (k == Qt::Key_Tab)
            bytes = "\t";
        else if (e->modifiers() & Qt::ControlModifier && k >= Qt::Key_A && k <= Qt::Key_Z)
            bytes.append(char(k - Qt::Key_A + 1));
        else
            bytes = e->text().toUtf8();
        if (e->modifiers() & Qt::AltModifier && !bytes.isEmpty())
            bytes.prepend('\x1b');
        send(bytes);
    }
    void mousePressEvent(QMouseEvent *e) override {
        setFocus();
        bool shift = e->modifiers() & Qt::ShiftModifier;
        reported = Qt::NoButton;
        if (!shift && phase == Phase::Online && core.modes().mouse) {
            if (mouseReport(e->pos(), mouseCode(e->button()), false))
                reported = e->button();
            return;
        }
        if (e->button() == Qt::RightButton) {
            if (shift || right == 0) {
                if (commitComposition())
                    menu(e->globalPosition().toPoint());
            } else if (right == 1 || (right == 2 && anchor < 0))
                paste();
            else if (right == 2)
                copy();
        } else if (e->button() == Qt::LeftButton) {
            dragging = true;
            anchor = tip = index(e->pos());
            dirty();
        }
    }
    void mouseMoveEvent(QMouseEvent *e) override {
        if (dragging) {
            tip = index(e->pos());
            dirty();
        }
    }
    void mouseReleaseEvent(QMouseEvent *e) override {
        if (dragging) {
            tip = index(e->pos());
            dragging = false;
            if (anchor == tip)
                anchor = tip = -1;
            dirty();
        } else if (reported == e->button()) {
            reported = Qt::NoButton;
            if (phase == Phase::Online && core.modes().mouse)
                mouseReport(e->pos(), mouseCode(e->button()), true);
        }
    }
    void wheelEvent(QWheelEvent *e) override {
        const int pixel = e->pixelDelta().y(), angle = e->angleDelta().y();
        const bool remote =
            phase == Phase::Online && core.modes().mouse && !e->modifiers().testFlag(Qt::ShiftModifier);
        if (remote) {
            if (!inputFocused()) {
                e->accept();
                return;
            }
            int steps = angle ? scrollSteps(remoteRemainder, angle, 120)
                              : scrollSteps(pixelRemainder, pixel, qMax(1, qRound(ch)));
            for (int i = 0; i < qAbs(steps); ++i)
                mouseReport(e->position().toPoint(), steps > 0 ? 64 : 65, false);
        } else {
            int lines = pixel ? scrollSteps(pixelRemainder, pixel, qMax(1, qRound(ch)))
                              : scrollSteps(angleRemainder, angle * 3, 120);
            if (lines) {
                core.scroll(lines);
                dirty();
            }
        }
        e->accept();
    }
};
