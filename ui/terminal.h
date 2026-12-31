#pragma once
#include "dialogs.h"
#include "frame.h"
#include "glyph_atlas.h"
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
inline void normalizePasteNewlines(QString &text) {
    text.replace(QStringLiteral("\r\n"), QStringLiteral("\n"));
    text.replace(u'\r', u'\n');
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
    QTimer *pasteReturn = nullptr;
    bool inputFocused() const { return inputTarget && hasFocus() && isActiveWindow(); }
    Frame frame{};
    std::vector<Row> lines;
    Surface *gl = nullptr;
    bool localChange = true, movingGpu = false;
    bool blocked = false, light = false, dragging = false;
    bool rainbow = false, extendedControls = false;
    bool highlightEnabled = true, highlightPreserveColors = false;
    QColor highlightColors[3]{QColor("#f0c674"), QColor("#ff8182"), QColor("#ff5572")};
    qreal cw = 9, ch = 18, baseline = 14, dpr = 1.0;
    int pxCw = 9, pxCh = 18;
    int columns = 80, rows = 24;
    struct CellPos {
        int y = 0;
        int x = 0;
        bool operator==(const CellPos &o) const { return y == o.y && x == o.x; }
        bool operator<(const CellPos &o) const { return y != o.y ? y < o.y : x < o.x; }
    };
    int angleRemainder = 0, pixelRemainder = 0, remoteRemainder = 0;
    bool hasSelection = false;
    CellPos selAnchor{}, selTip{};
    QPoint dragPos;
    int right = 0;
    QKeySequence copyKey, pasteKey;
    QString preedit;
    bool resettingIme = false, committed = false, hadPreedit = false, pasting = false;
    Qt::MouseButton reported = Qt::NoButton;
    mutable std::vector<QPainter::PixmapFragment> glyphFragments;
    qreal gutterWidth() const { return qMax<qreal>(10, qCeil(cw) + 2); }
    qreal leftMargin() const { return 3 + gutterWidth(); }
    int originPxX(qreal scale) const { return qRound(leftMargin() * scale); }
    int originPxY(qreal scale) const { return qRound(6.0 * scale); }
    qreal gridOriginX() const { return originPxX(dpr) / dpr; }
    qreal gridOriginY() const { return originPxY(dpr) / dpr; }
    QRectF cell(int x, int y, int width = 1) const {
        return {(originPxX(dpr) + x * pxCw) / dpr, (originPxY(dpr) + y * pxCh) / dpr,
                (width * pxCw) / dpr, pxCh / dpr};
    }
    QPoint position(QPoint p) const {
        return {qBound(0, qFloor((p.x() - gridOriginX()) / cw), columns - 1),
                qBound(0, qFloor((p.y() - gridOriginY()) / ch), rows - 1)};
    }
    CellPos gridPos(QPoint p, int offset) const {
        auto at = position(p);
        return {at.y() - offset, at.x()};
    }
    void clearSelection() {
        hasSelection = false;
        selAnchor = selTip = {};
    }
    bool selected(const Glyph &g, int offset) const {
        if (!hasSelection)
            return false;
        const CellPos lo = selAnchor < selTip ? selAnchor : selTip;
        const CellPos hi = selAnchor < selTip ? selTip : selAnchor;
        const int gy = g.y - offset;
        const CellPos cellStart{gy, g.x};
        const CellPos cellEnd{gy, g.x + (g.wide ? 1 : 0)};
        return !(cellEnd < lo) && !(hi < cellStart);
    }
    QColor color(uint n) const { return Theme::color(n, light); }
    QColor tagColor(uint level) const {
        const auto &base = highlightColors[level - 1];
        return light ? base.darker(145) : base;
    }
    QColor glyphForeground(const Glyph &g, bool marked, bool highlighted) const {
        if (marked)
            return Qt::white;
        if (highlighted)
            return tagColor(g.highlight);
        if (!rainbow || frame.alt_screen || g.inverse || g.fg != 256 || g.bg != 257)
            return color(g.fg);
        // Bound the extra foreground variants in the shared glyph atlas.
        return QColor::fromRgb(Theme::rainbowPalette[light ? 1 : 0][((g.x + 2 * g.y) / 3) % 12]);
    }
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
        const bool hasClip = !region.isEmpty();
        const QRect clipRect = hasClip ? region.boundingRect().adjusted(-2, -2, 2, 2) : QRect();
        const int curOffset = int(frame.offset);
        const qreal paintDpr = qMax<qreal>(1.0, p.device() ? p.device()->devicePixelRatioF() : dpr);
        const int cellPxW = qFuzzyCompare(paintDpr, dpr) ? pxCw : qMax(1, qRound(cw * paintDpr));
        const int cellPxH = qFuzzyCompare(paintDpr, dpr) ? pxCh : qMax(1, qRound(ch * paintDpr));
        const int pxTop = originPxY(paintDpr);
        const int pxMargin = originPxX(paintDpr);
        const qreal invDpr = 1.0 / paintDpr;
        auto cellVisible = [&](qreal cellLeft, qreal cellRight, qreal rowTop, qreal spanW) {
            if (!hasClip)
                return true;
            if (cellRight < clipRect.left() || cellLeft > clipRect.right())
                return false;
            return region.intersects(
                QRectF(cellLeft, rowTop, spanW, ch).toAlignedRect().adjusted(-2, -2, 2, 2));
        };
        // Pass 1: backgrounds, selection, highlight tints (exact device pixels to prevent
        // subpixel seams on fractional DPI such as 125%/150%/175%), and gutter tags.
        std::vector<std::pair<QRect, QColor>> pxBgs;
        std::vector<std::pair<QRect, QColor>> pxTints;
        struct GutterTag {
            QRectF rect;
            uint tag;
        };
        std::vector<GutterTag> gutterTags;
        for (const auto &row : lines) {
            const int rowPxY = pxTop + int(row.y) * cellPxH;
            const qreal rowTop = rowPxY * invDpr;
            const qreal rowBot = (rowPxY + cellPxH) * invDpr;
            if (hasClip && (rowBot < clipRect.top() || rowTop > clipRect.bottom()))
                continue;
            if (highlightEnabled && row.tag >= 1 && row.tag <= 3) {
                QRectF gutter(2, rowTop, gutterWidth() - 1, rowBot - rowTop);
                if (!hasClip || region.intersects(gutter.toAlignedRect().adjusted(-2, -2, 2, 2)))
                    gutterTags.push_back(GutterTag{gutter, row.tag});
            }
            bool bgOpen = false;
            int bgStartX = 0, bgEndX = 0;
            QColor bgColor;
            auto flushBg = [&] {
                if (bgOpen) {
                    pxBgs.emplace_back(
                        QRect(pxMargin + bgStartX * cellPxW, rowPxY,
                              (bgEndX - bgStartX) * cellPxW, cellPxH),
                        bgColor);
                    bgOpen = false;
                }
            };
            bool tintOpen = false;
            int tintStartX = 0, tintEndX = 0;
            QColor tintColor;
            auto flushTint = [&] {
                if (tintOpen) {
                    pxTints.emplace_back(
                        QRect(pxMargin + tintStartX * cellPxW, rowPxY,
                              (tintEndX - tintStartX) * cellPxW, cellPxH),
                        tintColor);
                    tintOpen = false;
                }
            };
            for (const auto &g : row.cells) {
                const int spanCols = g.wide ? 2 : 1;
                const qreal spanW = spanCols * cellPxW * invDpr;
                const qreal cellLeft = (pxMargin + int(g.x) * cellPxW) * invDpr;
                if (!cellVisible(cellLeft, cellLeft + spanW, rowTop, spanW)) {
                    flushBg();
                    flushTint();
                    continue;
                }
                const bool marked = selected(g, curOffset);
                const bool hasServerColor = g.fg != 256 || g.bg != 257;
                const bool applyHighlight = highlightEnabled && g.highlight >= 1 && g.highlight <= 3 &&
                                            (!highlightPreserveColors || !hasServerColor);
                if (marked) {
                    if (bgOpen && bgEndX == g.x && bgColor == Theme::selection)
                        bgEndX = g.x + spanCols;
                    else {
                        flushBg();
                        bgOpen = true;
                        bgStartX = g.x;
                        bgEndX = g.x + spanCols;
                        bgColor = Theme::selection;
                    }
                    flushTint();
                } else {
                    if (g.bg != 257) {
                        const QColor c = color(g.bg);
                        if (bgOpen && bgEndX == g.x && bgColor == c)
                            bgEndX = g.x + spanCols;
                        else {
                            flushBg();
                            bgOpen = true;
                            bgStartX = g.x;
                            bgEndX = g.x + spanCols;
                            bgColor = c;
                        }
                    } else {
                        flushBg();
                    }
                    if (applyHighlight) {
                        QColor tint = highlightColors[g.highlight - 1];
                        tint.setAlpha(light ? 48 : 54);
                        if (tintOpen && tintEndX == g.x && tintColor == tint)
                            tintEndX = g.x + spanCols;
                        else {
                            flushTint();
                            tintOpen = true;
                            tintStartX = g.x;
                            tintEndX = g.x + spanCols;
                            tintColor = tint;
                        }
                    } else {
                        flushTint();
                    }
                }
            }
            flushBg();
            flushTint();
        }
        if (!pxBgs.empty() || !pxTints.empty()) {
            p.save();
            if (!qFuzzyCompare(paintDpr, 1.0))
                p.scale(invDpr, invDpr);
            for (const auto &[rc, col] : pxBgs)
                p.fillRect(rc, col);
            for (const auto &[rc, col] : pxTints)
                p.fillRect(rc, col);
            p.restore();
        }
        for (const auto &gt : gutterTags) {
            const auto accent = tagColor(gt.tag);
            p.fillRect(QRectF(gt.rect.x(), gt.rect.y() + 2, 2.0, gt.rect.height() - 4), accent);
            p.setPen(accent);
            p.setFont(bold);
            static constexpr const char *symbols[3] = {"!", "×", "‼"};
            p.drawText(gt.rect.adjusted(2, 0, 0, 0), Qt::AlignCenter,
                       QString::fromUtf8(symbols[gt.tag - 1]));
        }
        // Pass 2: batched glyph atlas fragments, non-BMP/combining fallbacks, and underline runs.
        auto &atlas = GlyphAtlas::sharedFor(this, regular, bold, cw, ch, baseline);
        glyphFragments.clear();
        struct FallbackGlyph {
            qreal x, y;
            QColor fg;
            bool bold;
            const Row *row;
            uint32_t start, len;
        };
        struct UnderlineRun {
            QRect pxRect;
            QColor fg;
        };
        std::vector<FallbackGlyph> fallbacks;
        std::vector<UnderlineRun> underlines;
        const int ulThick = qMax(1, qRound(paintDpr));
        for (const auto &row : lines) {
            const int rowPxY = pxTop + int(row.y) * cellPxH;
            const qreal rowTop = rowPxY * invDpr;
            const qreal rowBot = (rowPxY + cellPxH) * invDpr;
            if (hasClip && (rowBot < clipRect.top() || rowTop > clipRect.bottom()))
                continue;
            bool ulOpen = false;
            int ulStartX = 0, ulEndX = 0;
            QColor ulColor;
            auto flushUl = [&] {
                if (ulOpen) {
                    underlines.push_back(UnderlineRun{
                        QRect(pxMargin + ulStartX * cellPxW, rowPxY + cellPxH - ulThick,
                              (ulEndX - ulStartX) * cellPxW, ulThick),
                        ulColor});
                    ulOpen = false;
                }
            };
            for (const auto &g : row.cells) {
                const bool hasVisibleChar =
                    g.len > 0 && !(g.len == 1 && row.text.data()[g.start] == ' ');
                if (!g.underline && !hasVisibleChar) {
                    flushUl();
                    continue;
                }
                const int spanCols = g.wide ? 2 : 1;
                const qreal spanW = spanCols * cellPxW * invDpr;
                const qreal cellLeft = (pxMargin + int(g.x) * cellPxW) * invDpr;
                if (!cellVisible(cellLeft, cellLeft + spanW, rowTop, spanW)) {
                    flushUl();
                    continue;
                }
                const bool marked = selected(g, curOffset);
                const bool hasServerColor = g.fg != 256 || g.bg != 257;
                const bool applyHighlight = highlightEnabled && g.highlight >= 1 && g.highlight <= 3 &&
                                            (!highlightPreserveColors || !hasServerColor);
                const auto fg = glyphForeground(g, marked, applyHighlight);
                if (g.underline) {
                    if (ulOpen && ulEndX == g.x && ulColor == fg)
                        ulEndX = g.x + spanCols;
                    else {
                        flushUl();
                        ulOpen = true;
                        ulStartX = g.x;
                        ulEndX = g.x + spanCols;
                        ulColor = fg;
                    }
                } else {
                    flushUl();
                }
                if (!hasVisibleChar)
                    continue;
                const bool useBold = g.bold || applyHighlight;
                uint32_t cp = 0;
                if (decodeSingleBmpUtf8(row.text.data() + g.start, g.len, cp) && cp > 0x20) {
                    const uint8_t flags = (useBold ? 1u : 0u) | (g.wide ? 2u : 0u);
                    if (atlas.enqueue(p, glyphFragments, GlyphAtlasKey{cp, fg.rgba(), flags},
                                      cellLeft, rowTop))
                        continue;
                }
                fallbacks.push_back(FallbackGlyph{cellLeft, rowTop + baseline, fg, useBold, &row,
                                                  uint32_t(g.start), uint32_t(g.len)});
            }
            flushUl();
        }
        atlas.flush(p, glyphFragments);
        for (const auto &fb : fallbacks) {
            p.setPen(fb.fg);
            p.setFont(fb.bold ? bold : regular);
            p.drawText(QPointF(fb.x, fb.y),
                       QString::fromUtf8(fb.row->text.data() + fb.start, fb.len));
        }
        if (!underlines.empty()) {
            p.save();
            if (!qFuzzyCompare(paintDpr, 1.0))
                p.scale(invDpr, invDpr);
            for (const auto &ul : underlines)
                p.fillRect(ul.pxRect, ul.fg);
            p.restore();
        }
        const QRect pxCaret(pxMargin + int(frame.x) * cellPxW, pxTop + int(frame.y) * cellPxH,
                            cellPxW, cellPxH);
        QRectF caret(pxCaret.x() * invDpr, pxCaret.y() * invDpr, pxCaret.width() * invDpr,
                     pxCaret.height() * invDpr);
        if (phase == Phase::Online && frame.cursor && hasFocus())
            drawCaretBox(p, pxCaret, paintDpr);
        if (!preedit.isEmpty()) {
            p.setFont(regular);
            caret.setWidth(fontMetrics().horizontalAdvance(preedit) + 3);
            p.fillRect(caret, Theme::caret);
            p.setPen(Qt::white);
            p.drawText(caret, Qt::AlignVCenter, preedit);
            p.drawLine(caret.bottomLeft(), caret.bottomRight());
        }
    }
    void drawCaretBox(QPainter &p, const QRect &pxCaret, qreal paintDpr) const {
        const int stroke = qMax(1, qRound(paintDpr));
        const QColor caretColor = color(256);
        p.save();
        if (!qFuzzyCompare(paintDpr, 1.0)) {
            const qreal invDpr = 1.0 / paintDpr;
            p.scale(invDpr, invDpr);
        }
        p.fillRect(QRect(pxCaret.x(), pxCaret.y(), pxCaret.width(), stroke), caretColor);
        p.fillRect(QRect(pxCaret.x(), pxCaret.y() + pxCaret.height() - stroke, pxCaret.width(),
                         stroke),
                   caretColor);
        p.fillRect(QRect(pxCaret.x(), pxCaret.y(), stroke, pxCaret.height()), caretColor);
        p.fillRect(QRect(pxCaret.x() + pxCaret.width() - stroke, pxCaret.y(), stroke,
                         pxCaret.height()),
                   caretColor);
        p.restore();
    }
    void metricsChanged() {
        QFontMetricsF fm(font(), this);
        dpr = qMax<qreal>(1.0, devicePixelRatioF());
        pxCw = qMax(1, qCeil(fm.horizontalAdvance('M') * dpr));
        pxCh = qMax(1, qCeil(fm.height() * dpr));
        cw = pxCw / dpr;
        ch = pxCh / dpr;
        baseline = qCeil(fm.ascent() * dpr) / dpr;
        const int cols = qBound(2, int((width() - gridOriginX() - 6) / cw), 500);
        const int heightInRows = qBound(1, int((height() - gridOriginY() - 6) / ch), 250);
        if (cols != columns || heightInRows != rows) {
            columns = cols;
            rows = heightInRows;
            core.resize(columns, rows);
            dragging = false;
            clearSelection();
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
            "CPU (S/W) · OpenGL initialization failed, software rendering detected or device lost");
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
    QString selectedRow(const Row &row, int offset) const {
        QString text;
        for (const auto &g : row.cells)
            if (selected(g, offset))
                text += glyphText(row, g);
        return text;
    }
    QRegion updateRows(Frame &next) {
        QRegion damage;
        const bool scrolled = next.offset != frame.offset;
        if (next.rows != lines.size()) {
            dragging = false;
            clearSelection();
        } else if (scrolled && dragging) {
            selTip = gridPos(dragPos, int(next.offset));
        }
        lines.resize(next.rows);
        const int curOffset = int(next.offset);
        const CellPos lo = selAnchor < selTip ? selAnchor : selTip;
        const CellPos hi = selAnchor < selTip ? selTip : selAnchor;
        for (auto &row : next.changes) {
            damage += QRectF(0, 6 + row.y * ch, width(), ch).toAlignedRect().adjusted(0, -2, 0, 2);
            auto &old = lines.at(row.y);
            const int gy = row.y - curOffset;
            if (!scrolled && hasSelection && !dragging && gy >= lo.y && gy <= hi.y &&
                selectedRow(old, curOffset) != selectedRow(row, curOffset))
                clearSelection();
            old = std::move(row);
        }
        return damage;
    }
    void copy() {
        const auto text = selectedText();
        if (!text.isEmpty() && !setClipboardText(this, text))
            notice(UiText::tr("Clipboard is busy in another application. Try again."));
    }
    void cancelPasteReturn() {
        if (auto wait = std::exchange(pasteReturn, nullptr)) {
            disconnect(qApp, nullptr, wait, nullptr);
            wait->stop();
            wait->deleteLater();
        }
    }
    void awaitPasteFocus(std::function<void()> submit) {
        // Wayland can close the modal before the compositor restores keyboard focus.
        // Only the first focus transfer can complete this paste; timeout only cancels.
        if (pasteReturn || !inputTarget || !isVisible() || !isEnabled() ||
            qApp->applicationState() != Qt::ApplicationActive || qApp->focusWindow() ||
            qApp->focusWidget() || qApp->activePopupWidget() || modalDialogOpen())
            return;
        auto wait = pasteReturn = new QTimer(this);
        wait->setSingleShot(true);
        constexpr int expiryMs = 500;
        const QDeadlineTimer deadline(expiryMs, Qt::PreciseTimer);
        const QPointer<QWindow> origin(window()->windowHandle());
        connect(wait, &QTimer::timeout, this, &Terminal::cancelPasteReturn);
        connect(qApp, &QGuiApplication::applicationStateChanged, wait,
                [this] { cancelPasteReturn(); });
        // If the window returns without its terminal, a later click is not a restoration.
        connect(qApp, &QGuiApplication::focusWindowChanged, wait, [this] { cancelPasteReturn(); });
        connect(qApp, &QApplication::focusChanged, wait,
                [this, origin, deadline, submit = std::move(submit)](QWidget *, QWidget *to) {
                    cancelPasteReturn();
                    if (to == this && origin && qApp->focusWindow() == origin &&
                        window()->windowHandle() == origin && inputFocused() && isVisible() &&
                        isEnabled() && !deadline.hasExpired() && !modalDialogOpen() &&
                        !qApp->activePopupWidget() && qApp->applicationState() == Qt::ApplicationActive)
                        submit();
                });
        wait->start(expiryMs);
    }
    void submitPaste(Token target, const QString &text) {
        if (sameTarget(id, target) && pasteAllowed(core.state(), target, inputFocused(), true))
            send(pasted(text, core.modes().paste));
    }
    void paste() {
        if (pasting || previewDialog || pasteReturn || !inputFocused() || phase != Phase::Online)
            return;
        QScopedValueRollback<bool> pastingGuard(pasting, true);
        const auto target = id;
        QString text;
        bool tooLarge = false, busy = false;
        if (!readClipboardText(this, text, 65536, &tooLarge, &busy)) {
            if (tooLarge)
                notice(UiText::tr("The pasted text exceeds the input limit."));
            else if (busy)
                notice(UiText::tr("Clipboard is busy in another application. Try again."));
            return;
        }
        normalizePasteNewlines(text);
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
        bool hasControlChars = false;
        for (const QChar ch : text) {
            const ushort code = ch.unicode();
            if ((code < 0x20 && ch != '\n' && ch != '\t') || code == 0x7f ||
                (code >= 0x80 && code <= 0x9f)) {
                hasControlChars = true;
                break;
            }
        }
        if (!commitComposition() || !sameTarget(id, target))
            return;
        if (text.contains('\n') || hasControlChars) {
            QDialog d(this);
            d.setWindowTitle(hasControlChars ? UiText::tr("Confirm paste with control characters")
                                             : UiText::tr("Confirm multiline paste"));
            QVBoxLayout layout(&d);
            auto destRow = new QHBoxLayout;
            destRow->addWidget(new QLabel(UiText::tr("Destination")));
            auto destValue = new QLabel(endpoint);
            destValue->setTextFormat(Qt::PlainText);
            destValue->setTextInteractionFlags(Qt::TextSelectableByMouse);
            destRow->addWidget(destValue, 1);
            layout.addLayout(destRow);
            QPlainTextEdit preview;
            if (hasControlChars) {
                QString visible;
                visible.reserve(text.size() + 16);
                for (const QChar ch : text) {
                    const ushort code = ch.unicode();
                    if (code < 0x20 && ch != '\n' && ch != '\t') {
                        visible += '^';
                        visible += QChar(ushort('@' + code));
                    } else if (code == 0x7f) {
                        visible += "^?";
                    } else if (code >= 0x80 && code <= 0x9f) {
                        visible += QString("\\x%1").arg(code, 2, 16, QChar('0')).toUpper();
                    } else {
                        visible += ch;
                    }
                }
                preview.setPlainText(visible);
            } else {
                preview.setPlainText(text);
            }
            preview.setReadOnly(true);
            preview.setFocusPolicy(Qt::ClickFocus);
            preview.setSizePolicy(QSizePolicy::Expanding, QSizePolicy::Expanding);
            layout.addWidget(&preview, 1);
            auto warning = new QLabel(
                hasControlChars
                    ? UiText::tr("Pasting text containing control characters may interrupt or execute "
                                 "commands.")
                    : UiText::tr("Pasting text containing line breaks may execute commands."));
            warning->setWordWrap(true);
            warning->setSizePolicy(QSizePolicy::Ignored, QSizePolicy::Preferred);
            layout.addWidget(warning);
            auto box = new QDialogButtonBox(QDialogButtonBox::Ok | QDialogButtonBox::Cancel);
            QObject::connect(box, &QDialogButtonBox::accepted, &d, &QDialog::accept);
            QObject::connect(box, &QDialogButtonBox::rejected, &d, &QDialog::reject);
            layout.addWidget(box);
            if (auto cancel = box->button(QDialogButtonBox::Cancel)) {
                cancel->setAutoDefault(false);
                cancel->setDefault(false);
            }
            if (auto ok = box->button(QDialogButtonBox::Ok)) {
                ok->setAutoDefault(true);
                ok->setDefault(true);
                ok->setFocus();
            }
            const QSize base = d.sizeHint();
            QSize targetSize(qRound(base.width() * 2.5), qRound(base.height() * 1.5));
            if (auto scr = screen()) {
                const QSize avail = scr->availableGeometry().size();
                targetSize = targetSize.boundedTo(QSize(qMax(320, avail.width() - 48),
                                                        qMax(240, avail.height() - 48)));
            }
            d.resize(targetSize);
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
            if (!inputFocused() && QGuiApplication::platformName().startsWith("wayland")) {
                awaitPasteFocus([this, target, text] { submitPaste(target, text); });
                return;
            }
        }
        submitPaste(target, text);
    }
    void menu(QPoint point) {
        QMenu m;
        auto c = m.addAction(UiText::tr("Copy")), v = m.addAction(UiText::tr("Paste"));
        c->setEnabled(hasSelection);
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
    bool rainbowMode() const { return rainbow; }
    void setRainbowMode(bool enabled) {
        if (rainbow != enabled) {
            rainbow = enabled;
            dirty();
        }
    }
    void setInputTarget(bool active) {
        inputTarget = active;
        if (!active) {
            cancelPasteReturn();
            if (previewDialog)
                previewDialog->reject();
        }
    }
    bool hasSelectedText() const { return hasSelection; }
    QString selectedTextLimited(int maxLines, int maxBytes) const {
        if (!hasSelection || maxLines <= 0 || maxBytes <= 0)
            return {};
        const CellPos lo = selAnchor < selTip ? selAnchor : selTip;
        const CellPos hi = selAnchor < selTip ? selTip : selAnchor;
        const int offset = int(frame.offset);
        const int visStart = lo.y + offset;
        const int visEnd = hi.y + offset;
        if (visStart >= 0 && visEnd >= visStart && visEnd < int(lines.size())) {
            QString out;
            int count = 0;
            int bytes = 0;
            for (int y = visStart; y <= visEnd && count < maxLines && bytes < maxBytes; ++y) {
                if (count > 0) {
                    if (bytes + 1 > maxBytes)
                        break;
                    out.append('\n');
                    ++bytes;
                }
                const QString rowText = selectedRow(lines[y], offset);
                const int rowBytes = rowText.toUtf8().size();
                if (bytes + rowBytes > maxBytes) {
                    QByteArray utf8 = rowText.toUtf8();
                    int cut = maxBytes - bytes;
                    while (cut > 0 && (static_cast<unsigned char>(utf8[cut]) & 0xC0) == 0x80)
                        --cut;
                    out.append(QString::fromUtf8(utf8.constData(), cut));
                    break;
                }
                out.append(rowText);
                bytes += rowBytes;
                ++count;
            }
            return out;
        }
        return qs(core.selected_text_limited(lo.y, lo.x, hi.y, hi.x, quint32(maxLines),
                                             quint32(maxBytes)));
    }
    QString selectedText() const {
        if (!hasSelection)
            return {};
        const CellPos lo = selAnchor < selTip ? selAnchor : selTip;
        const CellPos hi = selAnchor < selTip ? selTip : selAnchor;
        const int offset = int(frame.offset);
        const int visStart = lo.y + offset;
        const int visEnd = hi.y + offset;
        if (visStart >= 0 && visEnd >= visStart && visEnd < int(lines.size())) {
            QStringList selectedLines;
            for (int y = visStart; y <= visEnd; ++y)
                selectedLines.append(selectedRow(lines[y], offset));
            return selectedLines.join('\n');
        }
        return qs(core.selected_text(lo.y, lo.x, hi.y, hi.x));
    }
    bool checkClipboard();
    bool wantsCopyChord() const {
        QKeyEvent key(QEvent::KeyPress, Qt::Key_C, Qt::ControlModifier | Qt::ShiftModifier, {}, false);
        return clipboardAction(key) != ClipboardAction::None;
    }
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
        bool all = localChange || next.offset != frame.offset || hasSelection ||
                   next.alt_screen != frame.alt_screen || !preedit.isEmpty() || hadPreedit;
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
        if (hasFocus() && (cursorMoved || !preedit.isEmpty() || hadPreedit || all))
            QGuiApplication::inputMethod()->update(Qt::ImCursorRectangle);
    }
    QString endpoint, renderer = UiText::tr("CPU (S/W)");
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
            const auto text = view->textCursor().selectedText().replace(QChar(0x2029), '\n');
            if (!text.isEmpty() && !setClipboardText(view, text))
                notice(UiText::tr("Clipboard is busy in another application. Try again."));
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
    ~Terminal() override {
        cancelPasteReturn();
        dropSurface();
    }
    void dirty(bool local = true, bool schedule = true) {
        localChange |= local;
        pending = true;
        if (schedule && scheduleFrame && isVisible())
            scheduleFrame();
    }
    static QFont terminalFont(const QJsonObject &cfg) {
        auto f = QFontDatabase::systemFont(QFontDatabase::FixedFont);
        const auto installed = QFontDatabase::families();
        const auto primary = cfg["font"].toString();
        auto fallback = cfg["fallback_font"].toString();
        if (fallback == QStringLiteral("Pretendard Variable") && !installed.contains(fallback) &&
            installed.contains(QStringLiteral("RP Sans")))
            fallback = QStringLiteral("RP Sans");
        const bool validPrimary =
            installed.contains(primary) && !primary.startsWith(QStringLiteral("Symbols Nerd Font"));
        QStringList families{validPrimary ? primary : Theme::systemMonoFamily()};
        if (!families.contains(fallback) && installed.contains(fallback))
            families.append(fallback);
        const auto symbols = Theme::symbolFallbackFamily();
        if (!families.contains(symbols) && installed.contains(symbols))
            families.append(symbols);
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
        extendedControls = cfg["extended_controls"].toBool();
        copyKey = shortcut(cfg, "copy");
        pasteKey = shortcut(cfg, "paste");
        setFont(terminalFont(cfg));
        if (!gpuRequested(cfg)) {
            blocked = false;
            dropSurface();
            renderer = UiText::tr("CPU (S/W)");
        } else if (!blocked && !gl)
            enableGpu();
        else if (gl)
            renderer =
                gl->displayed ? UiText::tr("OpenGL (frame displayed)") : UiText::tr("Checking OpenGL");
        else if (blocked)
            renderer = UiText::tr("CPU (S/W) · Turn GPU off and back on to retry");
        metricsChanged();
    }
    void transition(const State &s) {
        if (!sameTarget(id, s.id) || s.phase != Phase::Online) {
            cancelPasteReturn();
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
            clearSelection();
            angleRemainder = pixelRemainder = remoteRemainder = 0;
            frame = Frame{};
            lines.clear();
        }
        id = s.id;
        phase = s.phase;
        dirty();
    }
    void prepareMove() {
        cancelPasteReturn();
        movingGpu = gl != nullptr;
        if (movingGpu)
            dropSurface(true);
    }
    void finishMove() {
        if (std::exchange(movingGpu, false))
            enableGpu();
        metricsChanged();
    }
    void refreshMetrics() { metricsChanged(); }
    void simulateFailure() { fallback(); }

  protected:
    void resizeEvent(QResizeEvent *) override { metricsChanged(); }
    void showEvent(QShowEvent *) override {
        if (!qFuzzyCompare(dpr, qMax<qreal>(1.0, devicePixelRatioF())))
            metricsChanged();
        else
            dirty();
    }
    void hideEvent(QHideEvent *e) override {
        cancelPasteReturn();
        QWidget::hideEvent(e);
    }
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
        if (e->type() == QEvent::DevicePixelRatioChange ||
            (e->type() == QEvent::ParentChange &&
             !qFuzzyCompare(dpr, qMax<qreal>(1.0, devicePixelRatioF()))))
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
        if (extendedControls)
            if (const auto mapped = extendedKeypadKey(k, e->modifiers())) {
                e->accept();
                send(QByteArray(1, mapped));
                return;
            }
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
            } else if (right == 1 || (right == 2 && !hasSelection))
                paste();
            else if (right == 2)
                copy();
        } else if (e->button() == Qt::LeftButton) {
            dragging = true;
            dragPos = e->pos();
            selAnchor = selTip = gridPos(dragPos, int(frame.offset));
            hasSelection = true;
            dirty();
        }
    }
    void mouseMoveEvent(QMouseEvent *e) override {
        if (dragging) {
            dragPos = e->pos();
            selTip = gridPos(dragPos, int(frame.offset));
            dirty();
        }
    }
    void mouseReleaseEvent(QMouseEvent *e) override {
        if (dragging) {
            dragPos = e->pos();
            selTip = gridPos(dragPos, int(frame.offset));
            dragging = false;
            if (selAnchor == selTip)
                clearSelection();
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
                if (dragging)
                    dragPos = e->position().toPoint();
                core.scroll(lines);
                dirty();
            }
        }
        e->accept();
    }
};
