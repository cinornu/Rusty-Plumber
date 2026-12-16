#pragma once
#include "dialogs.h"
#include "frame.h"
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
    std::vector<rust::Vec<Glyph>> lines;
    Surface *gl = nullptr;
    bool localChange = true, movingGpu = false;
    bool blocked = false, light = false, dragging = false;
    int cw = 9, ch = 18, baseline = 14, columns = 80, rows = 24;
    int anchor = -1, tip = -1, right = 0;
    QKeySequence copyKey, pasteKey;
    QString preedit;
    QRect cell(int x, int y, int width = 1) const { return {6 + x * cw, 6 + y * ch, width * cw, ch}; }
    QPoint position(QPoint p) const {
        return {qBound(0, (p.x() - 6) / cw, columns - 1), qBound(0, (p.y() - 6) / ch, rows - 1)};
    }
    int index(QPoint p) const {
        auto at = position(p);
        return at.y() * columns + at.x();
    }
    bool selected(const Glyph &g) const {
        int i = g.y * columns + g.x;
        return i + (g.wide ? 1 : 0) >= qMin(anchor, tip) && i <= qMax(anchor, tip);
    }
    QColor color(uint n) const {
        if (n > 0xffffff)
            return QColor::fromRgb(n);
        if (n < 16)
            return QColor::fromRgb(Theme::ansi[n]);
        if (n < 232) {
            auto c = [](int i) { return i ? 55 + i * 40 : 0; };
            int v = n - 16;
            return QColor(c(v / 36), c(v / 6 % 6), c(v % 6));
        }
        if (n < 256) {
            int v = 8 + (n - 232) * 10;
            return QColor(v, v, v);
        }
        return (n == 257) == light ? Theme::paper : Theme::ink;
    }
    void draw(QPainter &p, const QRegion &region = {}) {
        ++paints;
        p.fillRect(rect(), color(257));
        p.setPen(color(256));
        if (phase == Phase::Idle) {
            p.drawText(rect(), Qt::AlignCenter, UiText::tr("Select Connect to start an SSH session"));
            return;
        }
        QFont regular = font(), bold = regular;
        bold.setBold(true);
        for (auto &lineCells : lines)
            for (auto &g : lineCells) {
                auto r = cell(g.x, g.y, g.wide ? 2 : 1);
                if (!region.isEmpty() && !region.intersects(r))
                    continue;
                bool marked = selected(g);
                if (marked || g.bg != 257)
                    p.fillRect(r, marked ? Theme::selection : color(g.bg));
                if (!g.underline && g.text.size() == 1 && g.text.data()[0] == ' ')
                    continue;
                p.setPen(marked ? Qt::white : color(g.fg));
                p.setFont(g.bold ? bold : regular);
                p.drawText(r.x(), r.y() + baseline, qs(g.text));
                if (g.underline)
                    p.drawLine(r.bottomLeft(), r.bottomRight());
            }
        auto caret = cell(frame.x, frame.y);
        if (phase == Phase::Online && frame.cursor && hasFocus()) {
            p.setPen(color(256));
            p.drawRect(caret.adjusted(0, 0, -1, -1));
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
        QFontMetrics fm(font());
        cw = qMax(1, fm.horizontalAdvance('M'));
        ch = fm.height() + 2;
        baseline = fm.ascent() + 1;
        const int cols = qBound(2, (width() - 12) / cw, 500);
        const int heightInRows = qBound(1, (height() - 12) / ch, 250);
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
    void send(QByteArray data) {
        if (phase != Phase::Online || !inputFocused() || data.isEmpty())
            return;
        if (data.size() > 65536) {
            notice(UiText::tr("Input is limited to 64 KiB at a time."));
            return;
        }
        rust::Vec<uint8_t> bytes;
        bytes.reserve(data.size());
        for (unsigned char c : data)
            bytes.push_back(c);
        if (!core.input(id, std::move(bytes)))
            notice(UiText::tr("The connection changed or the input queue is full."));
        else if (frame.offset) {
            core.scroll(-100000);
            dirty();
        }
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
        return ClipboardAction::None;
    }
    QString selectedRow(const rust::Vec<Glyph> &cells) const {
        QString text;
        for (const auto &g : cells)
            if (selected(g))
                text += qs(g.text);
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
            damage += QRect(0, 6 + row.y * ch, width(), ch);
            auto &old = lines.at(row.y);
            if (anchor >= 0 && !dragging && row.y >= qMin(anchor, tip) / columns &&
                row.y <= qMax(anchor, tip) / columns && selectedRow(old) != selectedRow(row.cells))
                anchor = tip = -1;
            old = std::move(row.cells);
        }
        return damage;
    }
    void copy() {
        if (anchor < 0)
            return;
        QStringList selectedLines;
        for (int y = qMin(anchor, tip) / columns;
             y <= qMax(anchor, tip) / columns && y < int(lines.size()); ++y)
            selectedLines.append(selectedRow(lines[y]));
        const auto text = selectedLines.join('\n');
        if (!text.isEmpty())
            QApplication::clipboard()->setText(text);
    }
    void paste() {
        if (!inputFocused() || phase != Phase::Online)
            return;
        const auto target = id;
        const auto text = QApplication::clipboard()->text();
        if (text.size() > 65536) {
            notice(UiText::tr("The pasted text exceeds the input limit."));
            return;
        }
        if (text.isEmpty())
            return;
        if (text.contains(QChar(27)) || text.contains(QChar(0))) {
            notice(UiText::tr("Paste blocked because it contains ESC or NUL."));
            return;
        }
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
    void mouseReport(QPoint pos, int code, bool release) {
        auto at = position(pos) + QPoint(1, 1);
        if (core.modes().sgr)
            send(QString("\x1b[<%1;%2;%3%4")
                     .arg(code)
                     .arg(at.x())
                     .arg(at.y())
                     .arg(release ? "m" : "M")
                     .toLatin1());
        else if (at.x() < 224 && at.y() < 224)
            send(QByteArray("\x1b[M") + char(32 + (release ? 3 : code)) + char(32 + at.x()) +
                 char(32 + at.y()));
    }

  public:
    std::function<void()> scheduleFrame, activated;
    bool inputTarget = false;
    bool checkClipboard();
    void flushFrame() {
        if (!pending || !isVisible() || window()->isMinimized())
            return;
        pending = false;
        ++requests;
        auto next = core.frame();
        bool all = localChange || next.offset != frame.offset || anchor >= 0 || !preedit.isEmpty();
        localChange = false;
        const auto damage = updateRows(next);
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
    void apply(const QJsonObject &cfg) {
        light = cfg["light"].toBool();
        right = cfg["right"].toInt();
        copyKey = shortcut(cfg, "copy");
        pasteKey = shortcut(cfg, "paste");
        auto f = QFontDatabase::systemFont(QFontDatabase::FixedFont);
        const auto installed = QFontDatabase::families();
        const auto primary = cfg["font"].toString();
        const auto fallback = cfg["fallback_font"].toString();
        QStringList families{installed.contains(primary) ? primary : f.family()};
        if (!families.contains(fallback) && installed.contains(fallback))
            families.append(fallback);
        f.setFamilies(families);
        f.setPointSize(cfg["size"].toInt());
        setFont(f);
        if (!cfg["gpu"].toBool()) {
            dropSurface();
            renderer = "CPU Raster";
        } else if (!blocked && !gl)
            enableGpu();
        else if (gl)
            renderer =
                gl->displayed ? UiText::tr("OpenGL (frame displayed)") : UiText::tr("Checking OpenGL");
        else if (blocked)
            renderer = UiText::tr("CPU Raster · GPU retries disabled for this run");
        metricsChanged();
    }
    void transition(const State &s) {
        if (!sameTarget(id, s.id) || s.phase != Phase::Online) {
            if (previewDialog)
                previewDialog->reject();
            preedit.clear();
            dragging = false;
            if (hasFocus())
                QGuiApplication::inputMethod()->reset();
        }
        if (!sameTarget(id, s.id)) {
            anchor = tip = -1;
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
        preedit.clear();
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
        if (phase != Phase::Online || !inputFocused())
            return;
        preedit = e->preeditString();
        send(e->commitString().toUtf8());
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
        if (e->type() == QEvent::KeyPress && static_cast<QKeyEvent *>(e)->key() == Qt::Key_Tab) {
            keyPressEvent(static_cast<QKeyEvent *>(e));
            return true;
        }
        return QWidget::event(e);
    }
    void keyPressEvent(QKeyEvent *e) override {
        if (phase == Phase::Closed && !e->isAutoRepeat() && closedAction &&
            !(e->modifiers() & (Qt::ControlModifier | Qt::AltModifier | Qt::MetaModifier)) &&
            (e->key() == Qt::Key_R || e->key() == Qt::Key_S || e->key() == Qt::Key_Return ||
             e->key() == Qt::Key_Enter)) {
            closedAction(e->key());
            return;
        }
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
        if (phase != Phase::Online || !preedit.isEmpty())
            return;
        const int k = e->key();
        QByteArray bytes;
        if (k == Qt::Key_Return || k == Qt::Key_Enter)
            bytes = "\r";
        else if (k == Qt::Key_Backspace)
            bytes = "\x7f";
        else if (k == Qt::Key_Escape)
            bytes = "\x1b";
        else if (k == Qt::Key_Tab)
            bytes = "\t";
        else if (k == Qt::Key_Delete)
            bytes = "\x1b[3~";
        else if (k == Qt::Key_PageUp || k == Qt::Key_PageDown)
            bytes = k == Qt::Key_PageUp ? "\x1b[5~" : "\x1b[6~";
        else if (k >= Qt::Key_Left && k <= Qt::Key_Down)
            bytes = QByteArray(core.modes().app_cursor ? "\x1bO" : "\x1b[") + "DACB"[k - Qt::Key_Left];
        else if (k == Qt::Key_Home || k == Qt::Key_End)
            bytes = k == Qt::Key_Home ? "\x1b[H" : "\x1b[F";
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
        if (!shift && phase == Phase::Online && core.modes().mouse) {
            mouseReport(e->pos(),
                        e->button() == Qt::RightButton    ? 2
                        : e->button() == Qt::MiddleButton ? 1
                                                          : 0,
                        false);
            return;
        }
        if (e->button() == Qt::RightButton) {
            if (shift || right == 0)
                menu(e->globalPosition().toPoint());
            else if (right == 1 || (right == 2 && anchor < 0))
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
        } else if (!(e->modifiers() & Qt::ShiftModifier) && phase == Phase::Online && core.modes().mouse)
            mouseReport(e->pos(),
                        e->button() == Qt::RightButton    ? 2
                        : e->button() == Qt::MiddleButton ? 1
                                                          : 0,
                        true);
    }
    void wheelEvent(QWheelEvent *e) override {
        if (phase == Phase::Online && core.modes().mouse && !(e->modifiers() & Qt::ShiftModifier))
            mouseReport(e->position().toPoint(), e->angleDelta().y() > 0 ? 64 : 65, false);
        else {
            core.scroll(e->angleDelta().y() / 120 * 3);
            dirty();
        }
    }
};
