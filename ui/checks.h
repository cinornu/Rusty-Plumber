#pragma once
#ifndef Q_OS_WIN
#include <future>
#include <sys/socket.h>
#include <sys/un.h>
#include <unistd.h>
#endif
inline bool uiCheckFailed(int line) {
    std::fprintf(stderr, "UI check failed at %d\n", line);
    return false;
}
inline bool checkFirstFont(const QJsonObject &saved, const QString &expected, int line) {
    const bool complete = saved["complete"].toBool();
    const auto actual = saved["font"].toString();
    if (complete && actual == expected)
        return true;
    auto label = [](QString name) {
        return name.left(80).replace(QRegularExpression("[^\\p{L}\\p{N} ._-]"), "_").toUtf8();
    };
    std::fprintf(stderr, "First font: complete=%d expected=[%s] actual=[%s]\n",
                 int(complete), label(expected).constData(), label(actual).constData());
    return uiCheckFailed(line);
}
inline void settleActivation(QWidget &window) {
    if (!QGuiApplication::platformName().startsWith("wayland") || window.isActiveWindow())
        return;
    QEventLoop loop;
    QObject::connect(window.windowHandle(), &QWindow::activeChanged, &loop, &QEventLoop::quit);
    QTimer::singleShot(1200, &loop, &QEventLoop::quit);
    loop.exec();
}
inline bool wheelKeepsTab(QTabBar *bar) {
    const int selected = bar->currentIndex();
    if (bar->count() < 2 || selected < 0)
        return false;
    const auto point = bar->tabRect(selected).center();
    for (auto delta : {QPoint(0, 120), QPoint(0, -120), QPoint(120, 0), QPoint(-120, 0)}) {
        QWheelEvent wheel(point, bar->mapToGlobal(point), {}, delta, Qt::NoButton, Qt::NoModifier,
                          Qt::NoScrollPhase, false);
        wheel.ignore();
        QApplication::sendEvent(bar, &wheel);
        if (!wheel.isAccepted() || bar->currentIndex() != selected)
            return false;
    }
    return true;
}
class DialogCheck final : public QObject {
    bool eventFilter(QObject *, QEvent *) override;

  public:
    std::function<void(QDialog *)> inspect;
    DialogCheck() { qApp->installEventFilter(this); }
};
inline bool DialogCheck::eventFilter(QObject *obj, QEvent *event) {
    if (inspect && event->type() == QEvent::Show) {
        auto dialog = qobject_cast<QDialog *>(obj);
        if (dialog && dialog->isModal()) {
            auto check = std::exchange(inspect, {});
            QTimer::singleShot(0, dialog, [dialog, check] {
                std::fprintf(stderr, "Checking %s\n", qPrintable(dialog->windowTitle()));
                check(dialog);
            });
            QTimer::singleShot(
                dialog->property("accountDialog").toBool() || dialog->property("aiDialog").toBool()
                    ? 15000
                    : 2500,
                dialog, &QDialog::reject);
        }
    }
    return false;
}
inline bool Terminal::checkClipboard() {
    const auto ctrlShift = Qt::ControlModifier | Qt::ShiftModifier;
    auto accepts = [&](Qt::Key key, Qt::KeyboardModifiers mods, ClipboardAction action) {
        QKeyEvent e(QEvent::ShortcutOverride, key, mods);
        e.ignore();
        QApplication::sendEvent(this, &e);
        return clipboardAction(e) == action && e.isAccepted() == (action != ClipboardAction::None);
    };
    if (!accepts(Qt::Key_C, ctrlShift, ClipboardAction::Copy) ||
        !accepts(Qt::Key_C, Qt::ControlModifier, ClipboardAction::None) ||
        !accepts(Qt::Key_V, ctrlShift, ClipboardAction::Paste) ||
        !accepts(Qt::Key_Insert, Qt::ShiftModifier, ClipboardAction::Paste) ||
        !accepts(Qt::Key_Insert, Qt::ShiftModifier | Qt::KeypadModifier, ClipboardAction::Paste))
        return false;
    static constexpr int aliases[] = {Qt::Key_End, Qt::Key_Down, Qt::Key_PageDown, Qt::Key_Left,
                                      Qt::Key_Clear, Qt::Key_Right, Qt::Key_Home, Qt::Key_Up,
                                      Qt::Key_PageUp};
    for (int i = 0; i < 9; ++i) {
        const auto expected = "bjnh.lyku"[i];
        if (extendedKeypadKey(Qt::Key_1 + i, Qt::KeypadModifier) != expected ||
            extendedKeypadKey(aliases[i], Qt::KeypadModifier) != expected ||
            extendedKeypadKey(Qt::Key_1 + i, Qt::NoModifier) ||
            extendedKeypadKey(aliases[i], Qt::NoModifier) ||
            extendedKeypadKey(Qt::Key_1 + i, Qt::KeypadModifier | Qt::ControlModifier))
            return false;
    }
    if (extendedKeypadKey(Qt::Key_0, Qt::KeypadModifier) ||
        extendedKeypadKey(Qt::Key_Insert, Qt::KeypadModifier) ||
        extendedKeypadKey(Qt::Key_Period, Qt::KeypadModifier) ||
        extendedKeypadKey(Qt::Key_Enter, Qt::KeypadModifier))
        return false;
    if (QGuiApplication::platformName().startsWith("wayland")) {
        setInputTarget(true);
        show();
        setFocus();
        settleActivation(*this);
        enum class Resume { Original, Switch, Reconnect, Move };
        int deferred = 0;
        for (auto scenario : {Resume::Original, Resume::Switch, Resume::Reconnect, Resume::Move}) {
            if (!inputFocused())
                return false;
            QDialog modal(this);
            QPushButton ok("OK", &modal);
            connect(&ok, &QPushButton::clicked, &modal, &QDialog::accept);
            QTimer::singleShot(0, &modal, [&] {
                settleActivation(modal);
                ok.click();
            });
            if (modal.exec() != QDialog::Accepted)
                return false;
            if (inputFocused())
                continue; // The compositor already restored focus synchronously.
            ++deferred;
            int calls = 0;
            awaitPasteFocus([&] { ++calls; });
            if (!pasteReturn)
                return false;
            if (scenario == Resume::Switch) {
                setInputTarget(false);
                setInputTarget(true);
            } else if (scenario == Resume::Reconnect) {
                auto changed = core.state();
                ++changed.id.attempt;
                transition(changed);
                transition(core.state());
            } else if (scenario == Resume::Move) {
                prepareMove();
                finishMove();
            }
            settleActivation(*this);
            if (pasteReturn || !inputFocused() || calls != (scenario == Resume::Original ? 1 : 0)) {
                cancelPasteReturn();
                return false;
            }
        }
        std::fprintf(stderr, "Wayland paste focus: %d deferred, %d synchronous\n", deferred, 4 - deferred);
        setInputTarget(false);
        hide();
    }
    if (QGuiApplication::platformName() != "offscreen")
        return true;
    auto output = [&](const QString &text, int bytes) {
        Frame next{};
        next.rows = 1;
        next.bytes = bytes;
        Row row{};
        Glyph glyph{};
        row.text = rs(text);
        glyph.len = row.text.size();
        glyph.wide = true;
        row.cells.push_back(std::move(glyph));
        next.changes.push_back(std::move(row));
        updateRows(next);
        frame = std::move(next);
    };
    output("한", 3);
    hasSelection = true;
    selAnchor = {0, 0};
    selTip = {0, 1};
    output("한", 6);
    // Scrolling must preserve the active selection (and extend tip while dragging).
    {
        Frame scrolled{};
        scrolled.rows = 1;
        scrolled.offset = 3;
        scrolled.bytes = 6;
        Row row{};
        Glyph glyph{};
        row.text = rs("한");
        glyph.len = row.text.size();
        glyph.wide = true;
        row.cells.push_back(std::move(glyph));
        scrolled.changes.push_back(std::move(row));
        updateRows(scrolled);
        frame = std::move(scrolled);
        if (!hasSelection || selAnchor.y != 0 || selTip.y != 0)
            return false;
        dragging = true;
        dragPos = cell(1, 0).center().toPoint();
        Frame scrolledBack{};
        scrolledBack.rows = 1;
        scrolledBack.offset = 0;
        scrolledBack.bytes = 6;
        Row row2{};
        Glyph glyph2{};
        row2.text = rs("한");
        glyph2.len = row2.text.size();
        glyph2.wide = true;
        row2.cells.push_back(std::move(glyph2));
        scrolledBack.changes.push_back(std::move(row2));
        updateRows(scrolledBack);
        frame = std::move(scrolledBack);
        dragging = false;
        if (!hasSelection || selAnchor.y != 0 || selTip.y != 0 || selTip.x != 1)
            return false;
    }
    QKeyEvent copyEvent(QEvent::KeyPress, Qt::Key_C, ctrlShift);
    QApplication::sendEvent(this, &copyEvent);
    bool copied = QApplication::clipboard()->text() == "한";
    QApplication::clipboard()->clear();
    copied &= dispatchCopyChord(this, false) && QApplication::clipboard()->text() == "한";
    QApplication::clipboard()->clear();
    QKeyEvent alternate(QEvent::KeyPress, Qt::Key_Insert, Qt::ControlModifier);
    QApplication::sendEvent(this, &alternate);
    copied &= QApplication::clipboard()->text() == "한";
    QApplication::clipboard()->clear();
    output("글", 9);
    if (!copied || hasSelection)
        return false;
    // F6/T09: compact fixed left margin, coordinate round-trip, highlight toggle, and cursor bounds.
    const qreal marginBefore = leftMargin();
    if (!qFuzzyCompare(marginBefore, 3 + gutterWidth()) || marginBefore > qCeil(cw) + 10)
        return false;
    const auto cellCenter = cell(0, 0).center().toPoint();
    if (position(cellCenter) != QPoint(0, 0))
        return false;
    {
        QImage img(width(), height(), QImage::Format_ARGB32_Premultiplied);
        img.fill(Qt::transparent);
        const auto savedPhase = phase;
        const auto savedCursor = frame.cursor;
        const auto savedX = frame.x;
        const auto savedY = frame.y;
        phase = Phase::Online;
        frame.cursor = true;
        frame.x = 2;
        frame.y = 2;
        QPainter p(&img);
        draw(p);
        p.end();
        const auto caretRect = cell(frame.x, frame.y);
        const int aboveY = int(std::floor(caretRect.top())) - 1;
        const int midX = int(std::floor(caretRect.center().x()));
        const QColor bg = color(257);
        phase = savedPhase;
        frame.cursor = savedCursor;
        frame.x = savedX;
        frame.y = savedY;
        if (aboveY >= 0 && aboveY < img.height() && midX >= 0 && midX < img.width() &&
            img.pixelColor(midX, aboveY) != bg)
            return false;
    }
    // Regression check for fractional DPI (150% / 125%) 1px horizontal seams when detached
    // at an odd logical widget Y offset (reproducing 4K 150% full-screen colored TUI).
    {
        const auto savedPhase = phase;
        const auto savedLight = light;
        const auto savedDpr = dpr;
        const auto savedPxCw = pxCw;
        const auto savedPxCh = pxCh;
        const auto savedCw = cw;
        const auto savedCh = ch;
        const auto savedBaseline = baseline;
        const auto savedLines = std::move(lines);
        phase = Phase::Online;
        light = false;
        lines.clear();
        lines.resize(75);
        for (int y = 0; y < 75; ++y) {
            Row r;
            r.y = y;
            r.text = rs("        ");
            for (int x = 0; x < 8; ++x) {
                Glyph g{};
                g.x = x;
                g.y = y;
                g.start = x;
                g.len = 1;
                g.fg = 7;
                g.bg = 4; // ANSI blue (#528ae1)
                r.cells.push_back(g);
            }
            lines[y] = std::move(r);
        }
        const QColor expectedBlue = Theme::color(4, false);
        const QColor expectedCaret = Theme::color(256, false);
        const auto savedFrame = frame;
        bool seamlessOk = true;
        for (const auto &[scale, tileH, tileW] :
             std::initializer_list<std::tuple<qreal, int, int>>{{1.5, 26, 13}, {1.25, 22, 11}}) {
            dpr = scale;
            pxCh = tileH;
            pxCw = tileW;
            ch = pxCh / dpr;
            cw = pxCw / dpr;
            baseline = qCeil(14.0 * dpr) / dpr;
            const int oddWidgetY = 45;
            const int imgH = qCeil((oddWidgetY + 20 + 75 * ch) * scale);
            QImage img(400, imgH, QImage::Format_ARGB32_Premultiplied);
            img.setDevicePixelRatio(scale);
            img.fill(Theme::ink);
            QPainter p(&img);
            p.translate(0, oddWidgetY);
            draw(p);
            p.end();
            const int pxStartY = qRound(oddWidgetY * scale) + originPxY(scale);
            const int pxEndY = pxStartY + 75 * pxCh;
            const int sampleX = originPxX(scale) + 2 * pxCw;
            if (img.pixelColor(sampleX, pxStartY - 1) == expectedBlue ||
                img.pixelColor(sampleX, pxEndY) == expectedBlue) {
                seamlessOk = false;
                break;
            }
            for (int py = pxStartY; py < pxEndY; ++py) {
                if (img.pixelColor(sampleX, py) != expectedBlue) {
                    seamlessOk = false;
                    break;
                }
            }
            if (!seamlessOk)
                break;
            // Verify cell rect, IME micro-focus rect, caret border, and mouse hit-testing
            // share the exact snapped physical pixel grid origin at fractional DPI.
            frame.x = 2;
            frame.y = 3;
            frame.cursor = true;
            const QRectF c = cell(2, 3);
            const qreal expectX = (originPxX(scale) + 2 * pxCw) / scale;
            const qreal expectY = (originPxY(scale) + 3 * pxCh) / scale;
            if (!qFuzzyCompare(c.x(), expectX) || !qFuzzyCompare(c.y(), expectY) ||
                inputMethodQuery(Qt::ImCursorRectangle).toRectF() != c) {
                seamlessOk = false;
                break;
            }
            const QPoint inside(qCeil(c.left()), qCeil(c.top()));
            const QPoint prevCell(qFloor(c.left()) - 1, qFloor(c.top()) - 1);
            if (position(inside) != QPoint(2, 3) || position(prevCell) != QPoint(1, 2)) {
                seamlessOk = false;
                break;
            }
            QImage caretImg(400, 300, QImage::Format_ARGB32_Premultiplied);
            caretImg.setDevicePixelRatio(scale);
            caretImg.fill(Theme::ink);
            QPainter cp(&caretImg);
            draw(cp);
            const QRect pxCaret(originPxX(scale) + 2 * pxCw, originPxY(scale) + 3 * pxCh, pxCw,
                                pxCh);
            drawCaretBox(cp, pxCaret, scale);
            cp.end();
            if (caretImg.pixelColor(pxCaret.left(), pxCaret.top()) != expectedCaret ||
                caretImg.pixelColor(pxCaret.right(), pxCaret.bottom()) != expectedCaret ||
                caretImg.pixelColor(pxCaret.left() - 1, pxCaret.top()) != expectedBlue ||
                caretImg.pixelColor(pxCaret.right() + 1, pxCaret.bottom()) != expectedBlue ||
                caretImg.pixelColor(pxCaret.left(), pxCaret.top() - 1) != expectedBlue ||
                caretImg.pixelColor(pxCaret.right(), pxCaret.bottom() + 1) != expectedBlue) {
                seamlessOk = false;
                break;
            }
        }
        frame = savedFrame;
        lines = std::move(savedLines);
        phase = savedPhase;
        light = savedLight;
        dpr = savedDpr;
        pxCw = savedPxCw;
        pxCh = savedPxCh;
        cw = savedCw;
        ch = savedCh;
        baseline = savedBaseline;
        if (!seamlessOk)
            return false;
    }
    hasSelection = true;
    selAnchor = {0, 0};
    selTip = {0, 1};
    const int colsBefore = columns;
    QJsonObject hcfg;
    hcfg["font"] = font().family();
    hcfg["size"] = font().pointSize() > 0 ? font().pointSize() : 10;
    hcfg["highlight_enabled"] = false;
    apply(hcfg);
    bool highlightOk = !highlightEnabled && columns == colsBefore &&
                       qFuzzyCompare(leftMargin(), marginBefore) && hasSelection &&
                       selAnchor == CellPos{0, 0} && selTip == CellPos{0, 1};
    hcfg["highlight_enabled"] = true;
    hcfg["highlight_preserve_colors"] = true;
    apply(hcfg);
    highlightOk &= highlightEnabled && highlightPreserveColors && columns == colsBefore &&
                   qFuzzyCompare(leftMargin(), marginBefore) && hasSelection &&
                   selAnchor == CellPos{0, 0} && selTip == CellPos{0, 1};
    hcfg["highlight_preserve_colors"] = false;
    hcfg["extended_controls"] = true;
    apply(hcfg);
    highlightOk &= highlightEnabled && !highlightPreserveColors && columns == colsBefore &&
                   qFuzzyCompare(leftMargin(), marginBefore) && hasSelection &&
                   selAnchor == CellPos{0, 0} && selTip == CellPos{0, 1};
    clearSelection();
    {
        Glyph g{};
        g.fg = 256;
        g.bg = 257;
        if (!extendedControls || rainbowMode() || glyphForeground(g, false, false) != color(256))
            return false;
        setRainbowMode(true);
        QSet<QRgb> palette;
        for (int offset = 0; offset < 72; ++offset) {
            g.x = offset;
            palette.insert(glyphForeground(g, false, false).rgba());
        }
        g.x = 2;
        const auto first = glyphForeground(g, false, false);
        g.y = 1;
        g.highlight = 2;
        if (palette.size() != 12 || first == glyphForeground(g, false, false) ||
            glyphForeground(g, false, true) != tagColor(2) ||
            glyphForeground(g, true, true) != QColor(Qt::white))
            return false;
        g.highlight = 0;
        g.fg = 1;
        if (glyphForeground(g, false, false) != color(1))
            return false;
        g.fg = 256;
        g.bg = 4;
        if (glyphForeground(g, false, false) != color(256))
            return false;
        g.bg = 257;
        g.inverse = true;
        if (glyphForeground(g, false, false) != color(256))
            return false;
        g.inverse = false;
        QScopedValueRollback<bool> alt(frame.alt_screen, true);
        if (glyphForeground(g, false, false) != color(256))
            return false;
        setRainbowMode(false);
    }
    // Phase 1-2: glyph atlas UTF-8 decoding, pixel output, cache reuse, and batched render timing.
    {
        uint32_t cp = 0;
        if (!decodeSingleBmpUtf8("A", 1, cp) || cp != 'A' ||
            !decodeSingleBmpUtf8("\xC3\xA9", 2, cp) || cp != 0x00E9 ||
            !decodeSingleBmpUtf8("\xED\x95\x9C", 3, cp) || cp != 0xD55C ||
            decodeSingleBmpUtf8("\xF0\x9F\x98\x80", 4, cp) ||
            decodeSingleBmpUtf8("e\xCC\x81", 3, cp) ||
            decodeSingleBmpUtf8("", 0, cp))
            return false;
        const auto savedLines = lines;
        const auto savedFrame = frame;
        const auto savedPhase = phase;
        phase = Phase::Online;
        const int benchRows = 60, benchCols = 120;
        Frame bench{};
        bench.rows = benchRows;
        bench.cursor = true;
        bench.x = 0;
        bench.y = 0;
        for (int y = 0; y < benchRows; ++y) {
            Row r{};
            r.y = y;
            r.tag = (y % 15 == 0) ? 2 : 0;
            std::string lineStr;
            for (int x = 0; x < benchCols; ++x) {
                Glyph g{};
                g.x = x;
                g.y = y;
                g.start = lineStr.size();
                // Row 2 has clean isolated probe cells: (5,2)='M', (10,2)='한', (15,2)=' ' (no cursor/bg/underline/highlight).
                if (y == 2) {
                    if (x == 5) {
                        lineStr.push_back('M');
                        g.len = 1;
                    } else if (x == 10) {
                        lineStr += "\xED\x95\x9C";
                        g.len = 3;
                        g.wide = true;
                        g.fg = 256;
                        g.bg = 257;
                        r.cells.push_back(g);
                        ++x;
                        continue;
                    } else {
                        lineStr.push_back(' ');
                        g.len = 1;
                    }
                    g.fg = 256;
                    g.bg = 257;
                    r.cells.push_back(g);
                    continue;
                }
                // Row 3 tests M1: continuous ANSI blue background (4) with highlight transition (ERROR -> normal).
                if (y == 3 && x < 12) {
                    lineStr.push_back(' ');
                    g.len = 1;
                    g.fg = 256;
                    g.bg = 4;
                    g.highlight = (x < 5) ? 2 : 0;
                    r.cells.push_back(g);
                    continue;
                }
                char c = char('!' + ((x + y) % 90));
                lineStr.push_back(c);
                g.len = 1;
                g.fg = (x % 16 == 0) ? 1 : 256;
                g.bg = (y % 10 == 0 && x < 20) ? 4 : 257;
                g.bold = (x % 12 == 0);
                g.underline = (y == 1 && x < 10);
                g.highlight = (y % 15 == 0 && x < 8) ? 2 : 0;
                r.cells.push_back(g);
            }
            r.text = rust::String(lineStr);
            bench.changes.push_back(std::move(r));
        }
        lines.clear();
        updateRows(bench);
        frame = std::move(bench);
        const qreal dpr = qMax<qreal>(1.0, devicePixelRatioF());
        const int logW = qMax(width(), int(leftMargin() + benchCols * cw + 16));
        const int logH = qMax(height(), int(12 + benchRows * ch + 16));
        QImage canvas(qCeil(logW * dpr), qCeil(logH * dpr), QImage::Format_ARGB32_Premultiplied);
        canvas.setDevicePixelRatio(dpr);
        const auto regular = font();
        auto bold = regular;
        bold.setBold(true);
        auto &atlasRef = GlyphAtlas::sharedFor(this, regular, bold, cw, ch, baseline);
        // Warmup pass populates atlas slots.
        {
            QPainter p(&canvas);
            draw(p);
        }
        const uint64_t rasterBefore = atlasRef.rasterizeCount();
        const uint64_t hitsBefore = atlasRef.hitCount();
        const auto t0 = std::chrono::steady_clock::now();
        constexpr int kFrames = 5;
        for (int i = 0; i < kFrames; ++i) {
            QPainter p(&canvas);
            draw(p);
        }
        const auto elapsedUs = std::chrono::duration_cast<std::chrono::microseconds>(
                                   std::chrono::steady_clock::now() - t0)
                                   .count();
        const uint64_t rasterAfter = atlasRef.rasterizeCount();
        const uint64_t hitsAfter = atlasRef.hitCount();
        std::fprintf(stderr, "BENCH terminal 120x60 avg=%.2f ms (cached=%d, hits=+%llu, raster=+%llu)\n",
                     double(elapsedUs) / (1000.0 * kFrames), atlasRef.cachedCount(),
                     static_cast<unsigned long long>(hitsAfter - hitsBefore),
                     static_cast<unsigned long long>(rasterAfter - rasterBefore));
        // Verify rendered ink strictly inside isolated ASCII (5,2) and Korean (10,2), no ink in space (15,2),
        // and M1 highlight tint visible over continuous ANSI blue background on (2,3) vs plain blue (8,3).
        const QColor bg = color(257);
        auto hasInteriorInk = [&](const QRectF &rc) {
            const int x0 = qBound(0, int(std::ceil(rc.left() * dpr)) + 1, canvas.width() - 1);
            const int x1 = qBound(0, int(std::floor(rc.right() * dpr)) - 1, canvas.width() - 1);
            const int y0 = qBound(0, int(std::ceil(rc.top() * dpr)) + 1, canvas.height() - 1);
            const int y1 = qBound(0, int(std::floor(rc.bottom() * dpr)) - 1, canvas.height() - 1);
            for (int py = y0; py <= y1; ++py)
                for (int px = x0; px <= x1; ++px)
                    if (canvas.pixelColor(px, py) != bg)
                        return true;
            return false;
        };
        auto centerColor = [&](const QRectF &rc) {
            const int px = qBound(0, int(std::floor(rc.center().x() * dpr)), canvas.width() - 1);
            const int py = qBound(0, int(std::floor(rc.center().y() * dpr)), canvas.height() - 1);
            return canvas.pixelColor(px, py);
        };
        const QColor tintedBlue = centerColor(cell(2, 3, 1));
        const QColor plainBlue = centerColor(cell(8, 3, 1));
        const bool tintOverBgOk = plainBlue == color(4) && tintedBlue != plainBlue;
        // Verify overflow negative cache ignores 24-bit foreground color and enforces the 4,096 cap.
        bool overflowCapOk = true;
        {
            GlyphAtlas tinyAtlas;
            tinyAtlas.configure(this, regular, bold, 1.0, 1.0, 0.5);
            std::vector<QPainter::PixmapFragment> probeFrags;
            QPainter probePainter(&canvas);
            for (int c = 0; c < 64; ++c) {
                const QRgb rgb = qRgb((c * 37) & 255, (c * 73) & 255, (c * 131) & 255);
                if (tinyAtlas.enqueue(probePainter, probeFrags, GlyphAtlasKey{'M', rgb, 0}, 0, 0))
                    overflowCapOk = false;
            }
            overflowCapOk &= tinyAtlas.cachedCount() == 0 && tinyAtlas.overflowCount() == 1;
            int distinctInserted = 1;
            for (uint32_t cp = 0xAC00;
                 cp <= 0xD7A3 && distinctInserted <= GlyphAtlas::maxOverflowCount(); ++cp) {
                if (!tinyAtlas.enqueue(probePainter, probeFrags, GlyphAtlasKey{cp, qRgb(255, 255, 255), 0},
                                       0, 0))
                    ++distinctInserted;
            }
            overflowCapOk &= distinctInserted == GlyphAtlas::maxOverflowCount() + 1 &&
                             tinyAtlas.cachedCount() == 0 && tinyAtlas.overflowCount() == 1 &&
                             tinyAtlas.overflowCount() <= GlyphAtlas::maxOverflowCount();
        }
        const bool atlasOk = atlasRef.cachedCount() > 0 && rasterAfter == rasterBefore &&
                             hitsAfter > hitsBefore && hasInteriorInk(cell(5, 2, 1)) &&
                             hasInteriorInk(cell(10, 2, 2)) && !hasInteriorInk(cell(15, 2, 1)) &&
                             tintOverBgOk && overflowCapOk;
        lines = savedLines;
        frame = savedFrame;
        phase = savedPhase;
        if (!atlasOk)
            return false;
    }
    return highlightOk;
}
inline bool Window::check() {
    DialogCheck dialogs;
    int wheel = 0;
    if (scrollSteps(wheel, 60, 120) || scrollSteps(wheel, 60, 120) != 1 ||
        scrollSteps(wheel, -240, 120) != -2 || terminalKey(Qt::Key_F1, {}, false) != "\x1bOP" ||
        terminalKey(Qt::Key_F12, Qt::ShiftModifier, false) != "\x1b[24;2~" ||
        terminalKey(Qt::Key_Insert, {}, false) != "\x1b[2~" ||
        terminalKey(Qt::Key_Left, Qt::ControlModifier, true) != "\x1b[1;5D" ||
        terminalKey(Qt::Key_Home, {}, true) != "\x1bOH" ||
        terminalKey(Qt::Key_Backtab, {}, false) != "\x1b[Z" || !validArt("  /\\\n  <한>") ||
        validArt(QString(65537, 'a')) || validArt("\x1b[2J") || !validArt("\x1b[31mA\x1b[0m") ||
        windowFlags().testFlag(Qt::FramelessWindowHint))
        return uiCheckFailed(__LINE__);
    {
        QDialog d;
        d.resize(320, 160);
        d.ensurePolished();
        QPushButton button("ok", &d);
        button.setGeometry(120, 4, 60, 24);
        QLabel label("Heading", &d);
        label.setGeometry(10, 4, 80, 24);
        if (!WorkspaceStyle::dragArea(&d, {5, 5}) || !WorkspaceStyle::dragArea(&d, {30, 14}) ||
            WorkspaceStyle::dragArea(&d, {145, 14}) || WorkspaceStyle::dragArea(&d, {10, 42}))
            return uiCheckFailed(__LINE__);
        label.setTextInteractionFlags(Qt::TextSelectableByMouse);
        if (WorkspaceStyle::dragArea(&d, {30, 14}))
            return uiCheckFailed(__LINE__);
        WelcomeArt sample;
        sample.setTextFormat(Qt::PlainText);
        sample.apply("\x1b[38;2;217;79;112m⣿⣿\x1b[0m$3<test>");
        if (sample.text() != "⣿⣿<test>" || sample.textFormat() != Qt::PlainText)
            return uiCheckFailed(__LINE__);
        auto image = sample.grab().toImage();
        bool rose = false;
        for (int y = 0; y < image.height(); ++y)
            for (int x = 0; x < image.width(); ++x)
                rose |= image.pixelColor(x, y) == QColor("#d94f70");
        if (!rose)
            return uiCheckFailed(__LINE__);
        if (ui.tabs->count() != 1 || !hasHomeTab() || homeOffset() != 1 ||
            ui.tabs->tabData(0).toString() != "home" ||
            ui.tabs->tabButton(0, QTabBar::RightSide) != nullptr || !onHomeTab() || current())
            return uiCheckFailed(__LINE__);
        QImage original(640, 320, QImage::Format_RGBA8888);
        original.fill(QColor(12, 34, 56, 128));
        const auto source = desk.root + "/sample.png";
        if (!original.save(source))
            return uiCheckFailed(__LINE__);
        auto encoded = loadWelcomeImage(source);
        if (encoded.isEmpty() || !welcomePixmap("bad").isNull())
            return uiCheckFailed(__LINE__);
        auto &settings = desk.config;
        settings["welcome_image"] = encoded;
        settings["welcome_art"] = "ASCII";
        for (bool picture : {true, false}) {
            settings["show_image"] = picture;
            ++desk.settings;
            sync();
            qApp->processEvents();
            auto center = artwork->mapTo(artView->viewport(), artwork->rect().center());
            bool artOk = false;
            if constexpr (kWelcomeImageEnabled) {
                artOk = picture ? artwork->pixmap().size() == QSize(256, 128) &&
                                      artwork->pixmap().toImage().pixelColor(0, 0).alpha() != 128
                                : artwork->text() == "ASCII" && artwork->pixmap().isNull();
            } else {
                artOk = artwork->text() == "ASCII" && artwork->pixmap().isNull();
            }
            if (prompt->text() != ">_" || !prompt->isVisible() || !artwork->isVisible() ||
                (center - artView->viewport()->rect().center()).manhattanLength() > 2 ||
                artView->geometry().bottom() >= prompt->geometry().top() || !artOk)
                return uiCheckFailed(__LINE__);
        }
        settings["welcome_image"] = "";
        settings["welcome_art"] = "";
        ++desk.settings;
        sync();
        if (!artwork->isHidden() || prompt->text() != ">_")
            return uiCheckFailed(__LINE__);
        bool openedNew = false;
        dialogs.inspect = [&](QDialog *d) {
            openedNew = d->windowTitle() == UiText::tr("New SSH connection");
            d->reject();
        };
        prompt->click();
        if (!openedNew)
            return uiCheckFailed(__LINE__);
        const auto path = qEnvironmentVariable("RP_TEST_ART");
        if (!path.isEmpty()) {
            QPlainTextEdit editor;
            if (!loadArtFile(path, editor))
                return uiCheckFailed(__LINE__);
            sample.apply(editor.toPlainText());
            if (sample.text().isEmpty() || sample.text().contains(QChar(27)))
                return uiCheckFailed(__LINE__);
            std::fprintf(stderr, "PASS art file, %lld lines, %d x %d\n",
                         static_cast<long long>(sample.text().trimmed().count('\n') + 1), sample.width(),
                         sample.height());
            const auto output = qEnvironmentVariable("RP_TEST_ART_PREVIEW");
            if (!output.isEmpty()) {
                QFile picture(output);
                if (sample.width() * devicePixelRatioF() > 4096 ||
                    sample.height() * devicePixelRatioF() > 4096 ||
                    !picture.open(QIODevice::WriteOnly | QIODevice::NewOnly) ||
                    !sample.grab().save(&picture, "PNG"))
                    return uiCheckFailed(__LINE__);
            }
        }
    }
    if (qEnvironmentVariable("QT_SCALE_FACTOR", "1") == "1") {
        auto &access = desk.accounts;
        if (!vaultStatus->isHidden() || !vaultSeparator->isHidden())
            return uiCheckFailed(__LINE__);
        bool checked = false;
        dialogs.inspect = [&](QDialog *d) {
            auto next = d->findChild<QLineEdit *>("newMaster");
            auto repeat = d->findChild<QLineEdit *>("repeatMaster");
            auto box = d->findChild<QDialogButtonBox *>();
            if (!next || !repeat || !box || next->echoMode() != QLineEdit::NoEcho ||
                repeat->echoMode() != QLineEdit::NoEcho) {
                d->reject();
                return;
            }
            next->setText("synthetic master");
            repeat->setText("wrong");
            box->button(QDialogButtonBox::Ok)->click();
            checked = d->isVisible() && !access.vault->initialized();
            repeat->setText("synthetic master");
            box->button(QDialogButtonBox::Ok)->click();
        };
        if (!access.unlock(this) || !checked || !access.vault->initialized())
            return uiCheckFailed(__LINE__);
        access.lock();
        renderStatus();
        if (access.vault->unlocked() || vaultStatus->isHidden() ||
            vaultStatus->text() != UiText::tr("Locked · Unlock"))
            return uiCheckFailed(__LINE__);
        for (bool signIn : {false, true}) {
            checked = false;
            dialogs.inspect = [&](QDialog *d) {
                auto input = d->findChild<QLineEdit *>("currentMaster");
                auto promptLbl = d->findChild<QLabel *>("masterPrompt");
                auto statusLbl = d->findChild<QLabel *>("masterStatus");
                auto reset = d->findChild<QPushButton *>("resetMaster");
                auto box = d->findChild<QDialogButtonBox *>();
                if (!input || !promptLbl || !statusLbl || !reset || !box ||
                    d->windowTitle() != "잠금 해제" ||
                    promptLbl->text() != "마스터 비밀번호를 입력해야 잠금을 해제할 수 있습니다." ||
                    input->accessibleName() != "비밀번호" ||
                    input->echoMode() != QLineEdit::NoEcho || !reset->isVisible()) {
                    d->reject();
                    return;
                }
                if (!signIn) {
                    box->button(QDialogButtonBox::Ok)->click();
                    if (statusLbl->text() != "비밀번호를 다시 한번 확인해주세요.") {
                        d->reject();
                        return;
                    }
                }
                checked = true;
                input->setText("synthetic master");
                box->button(signIn ? QDialogButtonBox::Ok : QDialogButtonBox::Cancel)->click();
            };
            const bool unlocked = access.unlock(this);
            if (!checked || unlocked != signIn || access.vault->unlocked() != signIn ||
                !access.vault->initialized())
                return uiCheckFailed(__LINE__);
        }
        renderStatus();
        const auto unlockedLabel = UiText::tr("Unlocked · Lock");
        if (vaultStatus->isHidden() || vaultSeparator->isHidden() ||
            vaultRightSeparator->isHidden() ||
            vaultSeparator->frameShape() != QFrame::VLine ||
            vaultRightSeparator->frameShape() != QFrame::VLine ||
            vaultStatus->toolButtonStyle() != Qt::ToolButtonIconOnly || vaultStatus->icon().isNull() ||
            vaultStatus->text() != unlockedLabel || vaultStatus->accessibleName() != unlockedLabel)
            return uiCheckFailed(__LINE__);
        const auto unlockedIcon = vaultStatus->icon().pixmap(16, 16).toImage();
        vaultStatus->click();
        const auto lockedLabel = UiText::tr("Locked · Unlock");
        if (access.vault->unlocked() || vaultStatus->isHidden() || vaultSeparator->isHidden() ||
            vaultSeparator->frameShape() != QFrame::VLine ||
            vaultStatus->toolButtonStyle() != Qt::ToolButtonIconOnly || vaultStatus->icon().isNull() ||
            vaultStatus->text() != lockedLabel || vaultStatus->accessibleName() != lockedLabel ||
            vaultStatus->icon().pixmap(16, 16).toImage() == unlockedIcon)
            return uiCheckFailed(__LINE__);
        for (bool unlock : {false, true}) {
            checked = false;
            dialogs.inspect = [&](QDialog *d) {
                auto input = d->findChild<QLineEdit *>("currentMaster");
                auto box = d->findChild<QDialogButtonBox *>();
                checked = input && box && input->echoMode() == QLineEdit::NoEcho;
                if (!checked || !unlock) {
                    d->reject();
                    return;
                }
                input->setText("synthetic master");
                box->button(QDialogButtonBox::Ok)->click();
            };
            vaultStatus->click();
            if (!checked || access.vault->unlocked() != unlock || vaultSeparator->isHidden())
                return uiCheckFailed(__LINE__);
        }
        access.setMinutes(1);
        dialogs.inspect = [&](QDialog *d) {
            auto list = d->findChild<QTreeWidget *>();
            auto timer = access.findChild<QTimer *>("accountIdle");
            checked = list && !list->topLevelItemCount() && timer && timer->isActive() &&
                      timer->interval() == 60000;
            if (checked)
                timer->start(1);
            else
                d->reject();
        };
        access.manage(this);
        access.setMinutes(0);
        if (!checked || access.vault->unlocked())
            return uiCheckFailed(__LINE__);
        dialogs.inspect = [&](QDialog *d) {
            auto input = d->findChild<QLineEdit *>("currentMaster");
            auto reset = d->findChild<QPushButton *>("resetMaster");
            auto yes = d->findChild<QPushButton *>("resetYes");
            auto no = d->findChild<QPushButton *>("resetNo");
            auto question = d->findChild<QLabel *>("resetQuestion");
            if (!input || !reset || !yes || !no || !question || !reset->isVisible()) {
                checked = false;
                d->reject();
                return;
            }
            input->setText("synthetic master");
            reset->click();
            checked = !input->isVisible() && question->isVisible() &&
                      question->text() == "정말로 초기화하시겠습니까?" && yes->text() == "YES" &&
                      no->text() == "NO" && no->isDefault() && !yes->autoDefault();
            QKeyEvent enter(QEvent::KeyPress, Qt::Key_Return, Qt::NoModifier);
            QApplication::sendEvent(d, &enter);
            checked &= input->isVisible() && input->text().isEmpty() && access.vault->initialized();
            reset->click();
            no->click();
            checked &= input->isVisible() && access.vault->initialized();
            reset->click();
            yes->click();
        };
        if (access.unlock(this) || !checked || access.vault->initialized())
            return uiCheckFailed(__LINE__);
        // Verify top-level menu bar structure (Session, View, Security, Settings, Help) and
        // Security/Settings submenu contents after moving Settings/AI/MCP and keeping Change/Delete
        // master password in Settings only.
        {
            const auto topActions = menuBar()->actions();
            QStringList topTitles;
            for (auto *a : topActions)
                topTitles << a->text();
            if (topTitles != QStringList{"세션", "보기", "보안", "설정", "도움말"})
                return uiCheckFailed(__LINE__);
            auto *viewMenu = topActions.at(1)->menu();
            auto *secMenu = findChild<QMenu *>("securityMenu");
            auto *setMenu = findChild<QMenu *>("settingsMenu");
            auto *prefsAct = findChild<QAction *>("preferences");
            auto *aiAct = findChild<QAction *>("aiSharingMenu");
            auto *mcpAct = findChild<QAction *>("aiMcpMenu");
            if (!viewMenu || !secMenu || !setMenu || !prefsAct || !aiAct || !mcpAct ||
                viewMenu->actions().contains(prefsAct) ||
                findChild<QAction *>("changeMasterMenu") ||
                findChild<QAction *>("deleteMasterMenu"))
                return uiCheckFailed(__LINE__);
            QStringList secItems, setItems;
            for (auto *a : secMenu->actions())
                if (!a->isSeparator())
                    secItems << a->text();
            for (auto *a : setMenu->actions())
                if (!a->isSeparator())
                    setItems << a->text();
            if (secItems != QStringList{"호스트 키 관리", "SSH 계정 관리"} ||
                setItems != QStringList{"설정", "AI 공유", "MCP JSON 설정…"})
                return uiCheckFailed(__LINE__);
            // Create temporary master password, verify deleteMasterPassword NO keeps vault and YES resets it.
            dialogs.inspect = [&](QDialog *d) {
                auto next = d->findChild<QLineEdit *>("newMaster");
                auto repeat = d->findChild<QLineEdit *>("repeatMaster");
                auto box = d->findChild<QDialogButtonBox *>();
                if (!next || !repeat || !box) {
                    d->reject();
                    return;
                }
                next->setText("temp master");
                repeat->setText("temp master");
                box->button(QDialogButtonBox::Ok)->click();
            };
            if (!access.unlock(this) || !access.vault->initialized())
                return uiCheckFailed(__LINE__);
            bool sawDeleteDialog = false;
            dialogs.inspect = [&](QDialog *d) {
                auto q = d->findChild<QLabel *>("resetQuestion");
                auto yes = d->findChild<QPushButton *>("resetYes");
                auto no = d->findChild<QPushButton *>("resetNo");
                sawDeleteDialog = d->windowTitle() == "마스터 비밀번호 삭제" && q && yes && no &&
                                  q->text() == "정말로 초기화하시겠습니까?" && no->isDefault() &&
                                  !yes->autoDefault();
                if (no)
                    no->click();
                else
                    d->reject();
            };
            access.deleteMasterPassword(this);
            if (!sawDeleteDialog || !access.vault->initialized())
                return uiCheckFailed(__LINE__);
            dialogs.inspect = [&](QDialog *d) {
                if (auto yes = d->findChild<QPushButton *>("resetYes"))
                    yes->click();
                else
                    d->reject();
            };
            access.deleteMasterPassword(this);
            if (access.vault->initialized())
                return uiCheckFailed(__LINE__);
        }
    }
    {
        const auto hosts = desk.root + "/hosts";
        if (!QDir().mkpath(hosts))
            return uiCheckFailed(__LINE__);
        const auto digest =
            QCryptographicHash::hash("key.example:2222", QCryptographicHash::Sha256).toHex();
        const auto path = hosts + "/" + QString::fromLatin1(digest);
        const auto fp =
            QByteArray("SHA256:") + QByteArray(32, 'q').toBase64(QByteArray::OmitTrailingEquals);
        QFile key(path), metadata(path + ".json");
        if (!key.open(QIODevice::WriteOnly | QIODevice::NewOnly) || key.write(fp) != fp.size() ||
            !metadata.open(QIODevice::WriteOnly | QIODevice::NewOnly) ||
            metadata.write(R"({"host":"key.example","port":2222})") < 0)
            return uiCheckFailed(__LINE__);
        key.close();
        metadata.close();
        auto action = findChild<QAction *>("hostKeys");
        if (!action)
            return uiCheckFailed(__LINE__);
        bool checked = false;
        dialogs.inspect = [&](QDialog *d) {
            auto list = d->findChild<QTreeWidget *>("trustedHosts");
            auto value = d->findChild<QLineEdit *>("hostFingerprint");
            auto lookup = d->findChild<QPushButton *>("lookupHostKey");
            auto remove = d->findChild<QPushButton *>("forgetHostKey");
            auto port = d->findChild<QSpinBox *>("keyPort");
            auto worker = d->findChild<QFutureWatcherBase *>();
            if (!list || !lookup || !remove || !value || !port || !worker) {
                d->reject();
                return;
            }
            if (!lookup->isEnabled()) {
                QEventLoop loop;
                connect(worker, &QFutureWatcherBase::finished, &loop, &QEventLoop::quit);
                QTimer::singleShot(1200, &loop, &QEventLoop::quit);
                loop.exec();
            }
            if (list->topLevelItemCount() != 1) {
                d->reject();
                return;
            }
            list->setCurrentItem(list->topLevelItem(0));
            checked = value->text().toLatin1() == fp && value->isReadOnly() && port->value() == 2222 &&
                      remove->isEnabled() && lookup->text() == "조회" &&
                      remove->text() == "호스트 키 삭제" &&
                      list->headerItem()->text(1) == "SHA-256 지문";
            port->setValue(22);
            checked &= !remove->isEnabled() && value->text().isEmpty();
            port->setValue(2222);
            lookup->click();
            checked &= value->text().toLatin1() == fp;
            for (auto button : {QMessageBox::No, QMessageBox::Yes}) {
                dialogs.inspect = [&, button](QDialog *dialog) {
                    auto confirm = qobject_cast<QMessageBox *>(dialog);
                    if (!confirm) {
                        checked = false;
                        dialog->reject();
                        return;
                    }
                    checked &= confirm->text().contains("[key.example:2222]") &&
                               confirm->text().contains(QString::fromLatin1(fp)) &&
                               confirm->text().contains("이 호스트 키를 삭제할까요?") &&
                               confirm->informativeText().contains("기존 세션과 저장 계정은 유지") &&
                               confirm->defaultButton() == confirm->button(QMessageBox::No);
                    confirm->button(button)->click();
                };
                remove->click();
                checked &= key.exists() == (button == QMessageBox::No) &&
                           metadata.exists() == (button == QMessageBox::No);
            }
            d->reject();
        };
        action->trigger();
        if (!checked || key.exists())
            return uiCheckFailed(__LINE__);
    }
    bool noticesChecked = false;
    auto about = findChild<QAction *>("about");
    if (!about)
        return uiCheckFailed(__LINE__);
    // Verify Help -> Quick guide overlay tutorial, Esc & soft-red close button, and tutorial_seen persistence.
    {
        auto *emptyFilesPane = ui.files->widget(0);
        auto *emptyFilesTitle =
            emptyFilesPane ? emptyFilesPane->findChild<QLabel *>("location") : nullptr;
        auto *emptyFilesHint =
            emptyFilesPane ? emptyFilesPane->findChild<QLabel *>("emptyHint") : nullptr;
        if (!emptyFilesTitle || emptyFilesTitle->text() != "SFTP 연결 대기" || !emptyFilesHint ||
            emptyFilesHint->text() != "SFTP 접속 시 파일 목록이 출력됩니다.")
            return uiCheckFailed(__LINE__);
        auto helpTut = findChild<QAction *>("helpTutorial");
        if (!helpTut || helpTut->text() != "사용 안내")
            return uiCheckFailed(__LINE__);
        helpTut->trigger();
        qApp->processEvents();
        if (!tutorial || !tutorial->isVisible())
            return uiCheckFailed(__LINE__);
        auto *tTitle = tutorial->findChild<QLabel *>("tutorialHeaderTitle");
        auto *tBadge = tutorial->findChild<QLabel *>("tutorialPageBadge");
        auto *tSub = tutorial->findChild<QLabel *>("tutorialHeaderSub");
        auto *tPrev = tutorial->findChild<QPushButton *>("tutorialPrevButton");
        auto *tNext = tutorial->findChild<QPushButton *>("tutorialNextButton");
        auto *tClose = tutorial->findChild<QPushButton *>("tutorialCloseButton");
        if (!tTitle || !tBadge || !tSub || !tPrev || !tNext || !tClose ||
            tTitle->text() != "Rusty Plumber 사용 안내" || tBadge->text() != "1 / 2" ||
            tSub->text() != "←/→ 페이지 이동 · ESC로 종료" || tPrev->isVisible() ||
            !tNext->isVisible() || tPrev->text() != "‹ 이전" || tNext->text() != "다음 ›" ||
            tClose->text() != "종료하기" || tutorial->page() != 0)
            return uiCheckFailed(__LINE__);
        // Background mouse click must NOT close the overlay.
        QMouseEvent bgClick(QEvent::MouseButtonPress, QPointF(20, 20),
                            tutorial->mapToGlobal(QPointF(20, 20)), Qt::LeftButton, Qt::LeftButton,
                            Qt::NoModifier);
        QApplication::sendEvent(tutorial, &bgClick);
        if (!tutorial || !tutorial->isVisible())
            return uiCheckFailed(__LINE__);
        // Tab must not move focus outside the overlay, and ShortcutOverride must be accepted.
        QKeyEvent tabKey(QEvent::KeyPress, Qt::Key_Tab, Qt::NoModifier);
        QApplication::sendEvent(tutorial, &tabKey);
        if (!tutorial || !tutorial->isVisible())
            return uiCheckFailed(__LINE__);
        if (QWidget *fw = QApplication::focusWidget(); fw && !tutorial->isAncestorOf(fw) && fw != tutorial)
            return uiCheckFailed(__LINE__);
        QKeyEvent shortcutCheck(QEvent::ShortcutOverride, Qt::Key_N, Qt::ControlModifier);
        QApplication::sendEvent(tutorial, &shortcutCheck);
        if (!shortcutCheck.isAccepted() || !tutorial || !tutorial->isVisible())
            return uiCheckFailed(__LINE__);
        // Painting on a moved window must keep all anchors window-local (not shifted by window pos).
        const QPoint savedPos = pos();
        move(320, 180);
        qApp->processEvents();
        const auto anchors = tutorial->debugAnchors();
        const QRect expectedSftp(ui.files->mapTo(this, QPoint(0, 0)), ui.files->size());
        if (anchors.secTab.top() >= 60.0 || anchors.secTab.left() >= 300.0 ||
            anchors.setTab.top() >= 60.0 ||
            std::abs(anchors.sftp.left() - (expectedSftp.left() + 2.0)) > 2.0 ||
            std::abs(anchors.sftp.top() - (expectedSftp.top() + 2.0)) > 2.0 ||
            !rect().contains(anchors.lockCenter.toPoint()))
            return uiCheckFailed(__LINE__);
        // Page switching via Next/Prev buttons and keyboard (arrow + PageUp/PageDown) with focus retention.
        if (tPrev->focusPolicy() != Qt::NoFocus || tNext->focusPolicy() != Qt::NoFocus)
            return uiCheckFailed(__LINE__);
        tNext->click();
        qApp->processEvents();
        if (tutorial->page() != 1 || tBadge->text() != "2 / 2" || !tPrev->isVisible() ||
            tNext->isVisible())
            return uiCheckFailed(__LINE__);
        tutorial->grab();
        QWidget *focusTarget = QApplication::focusWidget() ? QApplication::focusWidget() : tutorial.data();
        QKeyEvent pageUpKey(QEvent::KeyPress, Qt::Key_PageUp, Qt::NoModifier);
        QApplication::sendEvent(focusTarget, &pageUpKey);
        qApp->processEvents();
        if (tutorial->page() != 0 || tBadge->text() != "1 / 2" || tPrev->isVisible() ||
            !tNext->isVisible())
            return uiCheckFailed(__LINE__);
        QKeyEvent pageDownKey(QEvent::KeyPress, Qt::Key_PageDown, Qt::NoModifier);
        QApplication::sendEvent(focusTarget, &pageDownKey);
        qApp->processEvents();
        if (tutorial->page() != 1 || tBadge->text() != "2 / 2" || !tPrev->isVisible() ||
            tNext->isVisible())
            return uiCheckFailed(__LINE__);
        QKeyEvent leftKey(QEvent::KeyPress, Qt::Key_Left, Qt::NoModifier);
        QApplication::sendEvent(tutorial, &leftKey);
        qApp->processEvents();
        if (tutorial->page() != 0 || tBadge->text() != "1 / 2" || tPrev->isVisible() ||
            !tNext->isVisible())
            return uiCheckFailed(__LINE__);
        QKeyEvent rightKey(QEvent::KeyPress, Qt::Key_Right, Qt::NoModifier);
        QApplication::sendEvent(tutorial, &rightKey);
        qApp->processEvents();
        if (tutorial->page() != 1 || tBadge->text() != "2 / 2" || !tPrev->isVisible() ||
            tNext->isVisible())
            return uiCheckFailed(__LINE__);
        // Bottom-docked toolbar must not invert qBound or crash on Page 2.
        addToolBar(Qt::BottomToolBarArea, ui.tools);
        qApp->processEvents();
        tutorial->grab();
        addToolBar(Qt::TopToolBarArea, ui.tools);
        qApp->processEvents();
        tPrev->click();
        qApp->processEvents();
        if (tutorial->page() != 0 || tBadge->text() != "1 / 2")
            return uiCheckFailed(__LINE__);
        move(savedPos);
        qApp->processEvents();
        // Painting on a small window size must not assert/crash or clip Close button (both pages).
        const QSize savedWinSize = size();
        resize(360, 320);
        qApp->processEvents();
        auto *smallClose = tutorial->findChild<QPushButton *>("tutorialCloseButton");
        if (!smallClose)
            return uiCheckFailed(__LINE__);
        const QPoint closeRight = smallClose->mapTo(tutorial, QPoint(smallClose->width() - 1, 0));
        if (closeRight.x() >= tutorial->width())
            return uiCheckFailed(__LINE__);
        tutorial->grab();
        tutorial->setPage(1);
        qApp->processEvents();
        tutorial->grab();
        tutorial->setPage(0);
        resize(savedWinSize);
        qApp->processEvents();
        // Language switch EN <-> KO retranslates empty SFTP header/hint and tutorial header.
        desk.languages.select("en");
        captions.refresh();
        tutorial->retranslate();
        qApp->processEvents();
        auto *emptyFilesEn = ui.files->findChild<QWidget *>("emptyFilesPane");
        auto *emptySftpLocEn = emptyFilesEn ? emptyFilesEn->findChild<QLabel *>("location") : nullptr;
        auto *emptySftpHintEn = emptyFilesEn ? emptyFilesEn->findChild<QLabel *>("emptyHint") : nullptr;
        if (!emptySftpLocEn || emptySftpLocEn->text() != "SFTP · Waiting for connection" ||
            !emptySftpHintEn ||
            emptySftpHintEn->text() != "File list will appear when SFTP is connected." ||
            tNext->text() != "Next ›")
            return uiCheckFailed(__LINE__);
        desk.languages.select("ko");
        captions.refresh();
        tutorial->retranslate();
        qApp->processEvents();
        if (emptySftpLocEn->text() != "SFTP 연결 대기" || tNext->text() != "다음 ›")
            return uiCheckFailed(__LINE__);
        // Esc closes the overlay.
        QKeyEvent esc(QEvent::KeyPress, Qt::Key_Escape, Qt::NoModifier);
        QApplication::sendEvent(focusTarget, &esc);
        QCoreApplication::sendPostedEvents(nullptr, QEvent::DeferredDelete);
        if (tutorial)
            return uiCheckFailed(__LINE__);
        // First-run markSeen=true persists tutorial_seen=true when closed via Close button.
        desk.config["tutorial_seen"] = false;
        showTutorial(true);
        qApp->processEvents();
        if (!tutorial || !tutorial->isVisible())
            return uiCheckFailed(__LINE__);
        auto *closeBtn = tutorial->findChild<QPushButton *>("tutorialCloseButton");
        if (!closeBtn)
            return uiCheckFailed(__LINE__);
        closeBtn->click();
        QCoreApplication::sendPostedEvents(nullptr, QEvent::DeferredDelete);
        const auto reloaded =
            QJsonDocument::fromJson(qs(load_settings(rs(desk.root))).toUtf8()).object();
        if (tutorial || !desk.config["tutorial_seen"].toBool(false) ||
            !reloaded["tutorial_seen"].toBool(false))
            return uiCheckFailed(__LINE__);
    }
    dialogs.inspect = [&](QDialog *d) {
        auto icon = d->findChild<QLabel *>("aboutIcon");
        auto title = d->findChild<QLabel *>("aboutTitle");
        auto summary = d->findChild<QLabel *>("aboutSummary");
        auto licenseTag = d->findChild<QLabel *>("aboutLicense");
        auto licenseBtn = d->findChild<QPushButton *>("aboutLicenses");
        auto licensePane = d->findChild<QWidget *>("aboutLicensePane");
        auto tabs = d->findChild<QTabWidget *>();
        if (icon && !icon->pixmap().isNull() && title &&
            title->text() == QStringLiteral("Rusty Plumber v") + qApp->applicationVersion() &&
            summary && summary->text() == QStringLiteral("Rust와 russh로 구성된 실용적인 SSH 클라이언트") &&
            licenseTag && licenseTag->text() == QStringLiteral("GPL-3.0-only") && licenseBtn &&
            licensePane && !licensePane->isVisible() && tabs && tabs->count() == 6) {
            const int compactWidth = d->width();
            licenseBtn->click();
            const bool expandedOk = licensePane->isVisible() && d->width() > compactWidth;
            licenseBtn->click();
            const bool collapsedOk = !licensePane->isVisible() && d->width() == compactWidth;
            licenseBtn->click();
            const auto text = [tabs](int i) {
                return static_cast<QPlainTextEdit *>(tabs->widget(i))->toPlainText();
            };
            noticesChecked = expandedOk && collapsedOk && wheelKeepsTab(tabs->tabBar()) &&
                             tabs->tabText(0) == "GPL-3.0-only" &&
                             text(0).contains("Version 3, 29 June 2007") &&
                             text(1).contains("russh-sftp ") && text(1).contains("LICENSE-BoringSSL") &&
#ifdef QT_STATIC
                             text(2).contains("statically linked under the GNU") &&
                             text(2).contains("HarfBuzz-NG 15.1.0") &&
                             text(2).contains("FreeType 2 2.15.0") &&
                             text(2).contains("PCRE2 10.49") &&
                             text(2).contains("libjpeg-turbo 3.2.1") &&
                             text(2).contains("libpng 1.6.59") &&
                             text(2).contains("zlib 1.4") &&
                             text(2).contains("Version 3, 29 June 2007") &&
#else
                             text(2).contains("LESSER GENERAL PUBLIC LICENSE") &&
#endif
                             !text(2).contains("Concurrent") &&
                             tabs->tabText(3) == "Yeomil Mono 1.1.2 · OFL 1.1" &&
                             text(3).contains("Taehoon Kwon") &&
                             text(3).contains("SIL OPEN FONT LICENSE") &&
                             text(4).contains("Kil Hyung-jin") &&
                             text(4).contains("SIL OPEN FONT LICENSE") &&
                             tabs->tabText(5) == "Nerd Fonts Symbols Only 3.5.1" &&
                             text(5).contains("Ryan L McIntyre") &&
                             text(5).contains("The MIT License") &&
                             text(5).contains("https://creativecommons.org/licenses/by/4.0/");
        }
        d->accept();
    };
    about->trigger();
    if (!noticesChecked)
        return uiCheckFailed(__LINE__);
    {
        QFile staticNotices(":/licenses/Qt-static-thirdparty.txt");
        if (!staticNotices.open(QIODevice::ReadOnly))
            return uiCheckFailed(__LINE__);
        const QString staticBody = QString::fromUtf8(staticNotices.readAll());
        for (const char *needle : {"HarfBuzz-NG 15.1.0", "FreeType 2 2.15.0", "PCRE2 10.49",
                                   "libjpeg-turbo 3.2.1", "libpng 1.6.59", "zlib 1.4"}) {
            if (!staticBody.contains(QLatin1String(needle)))
                return uiCheckFailed(__LINE__);
        }
    }
    {
        QImage src(16, 16, QImage::Format_RGB32);
        src.fill(QColor(0x30, 0x70, 0xb0));
        QByteArray jpegBytes;
        QBuffer buf(&jpegBytes);
        if (!buf.open(QIODevice::WriteOnly) || !src.save(&buf, "JPEG", 90) ||
            !jpegBytes.startsWith("\xFF\xD8"))
            return uiCheckFailed(__LINE__);
        const QImage decoded = QImage::fromData(jpegBytes, "JPEG");
        if (decoded.isNull() || decoded.size() != src.size())
            return uiCheckFailed(__LINE__);
    }
#ifdef QT_STATIC
    if (QFile::exists(":/qt-i18n/qtbase_ko.qm") &&
        QCoreApplication::translate("QPlatformTheme", "OK") != QStringLiteral("확인"))
        return uiCheckFailed(__LINE__);
#endif
    ExitSummary summaryCheck;
    summaryCheck.count(Phase::Idle, false);
    summaryCheck.count(Phase::Closed, true);
    if (summaryCheck.active || summaryCheck.transfers || !summaryCheck.question().contains("기록"))
        return uiCheckFailed(__LINE__);
    summaryCheck.count(Phase::Online, true);
    if (summaryCheck.question() != "현재 1개의 세션이 연결 중입니다. 종료하시겠습니까?")
        return uiCheckFailed(__LINE__);
    summaryCheck.count(Phase::Connecting, false);
    summaryCheck.count(Phase::HostKey, false);
    summaryCheck.count(Phase::Login, false);
    if (summaryCheck.transfers != 1 ||
        summaryCheck.question() != "현재 4개의 세션이 연결 중입니다. 종료하시겠습니까?")
        return uiCheckFailed(__LINE__);
    if (qApp->windowIcon().pixmap(32).isNull() || capacity(0) != "0 B" || capacity(1023) != "1023 B" ||
        capacity(1024) != "1.0 KiB" || capacity(1536) != "1.5 KiB" ||
        capacity(1ULL << 20) != "1.0 MiB" || capacity(1ULL << 30) != "1.0 GiB" ||
        capacity(1ULL << 40) != "1.0 TiB" || capacity(1ULL << 50) != "1024.0 TiB" ||
        capacity(UINT64_MAX) != "16777216.0 TiB")
        return uiCheckFailed(__LINE__);
    auto &config = desk.config;
    if (gpuWindowSurface || !wheelKeepsTab(ui.book->tabBar()))
        return uiCheckFailed(__LINE__);
    if (qEnvironmentVariableIntValue("RP_TEST_GL") == 1) {
        QScopedValueRollback<QJsonObject> restore(config);
        config["gpu"] = true;
        Window probe(desk);
        probe.show();
        qApp->processEvents();
        const auto nativeId = probe.winId();
        auto page = new Page(desk.root, "test-gpu", 22, config);
        probe.adopt(page);
        qApp->processEvents();
        SignIn login(page, page->address());
        QTimer::singleShot(0, &login, &QDialog::reject);
        login.exec();
        qApp->processEvents();
        if (!probe.isVisible() || !probe.isEnabled() || probe.winId() != nativeId ||
            !probe.windowFlags().testFlag(Qt::WindowMinimizeButtonHint) ||
            QApplication::activeModalWidget())
            return uiCheckFailed(__LINE__);
#ifdef Q_OS_WIN
        if (QGuiApplication::platformName() == "windows") {
            const auto hwnd = reinterpret_cast<HWND>(nativeId);
            if (!IsWindowEnabled(hwnd) || !(GetWindowLongPtrW(hwnd, GWL_STYLE) & WS_MINIMIZEBOX))
                return uiCheckFailed(__LINE__);
        }
#endif
        std::fprintf(stderr, "PASS first GPU tab, window identity and minimize controls\n");
    }
    auto first = new Page(desk.root, "test-a", 22, config);
    auto second = new Page(desk.root, "192.0.2.1", 2222, config);
    adopt(first);
    adopt(second);
    if (!hasHomeTab() || homeOffset() != 1 || ui.tabs->tabData(0).toString() != "home" ||
        ui.tabs->tabButton(0, QTabBar::RightSide) != nullptr || ui.tabs->count() != 3 ||
        ui.tabs->currentIndex() != tabIndexForPage(second) || current() != second)
        return uiCheckFailed(__LINE__);
    ui.tabs->setCurrentIndex(0);
    if (!onHomeTab() || current() || ui.pages->currentIndex() != 0)
        return uiCheckFailed(__LINE__);
    ui.tabs->setCurrentIndex(tabIndexForPage(second));
    if (onHomeTab() || current() != second)
        return uiCheckFailed(__LINE__);
    {
        auto doubleClickTab = [&](int index) {
            const auto pos = ui.tabs->tabRect(index).center();
            QMouseEvent event(QEvent::MouseButtonDblClick, pos, ui.tabs->mapToGlobal(pos),
                              Qt::LeftButton, Qt::LeftButton, Qt::NoModifier);
            QApplication::sendEvent(ui.tabs, &event);
        };
        doubleClickTab(tabIndexForPage(second));
        if (desk.rainbow || !rainbowStatus->isHidden() || first->term->rainbowMode() ||
            second->term->rainbowMode() || ui.tabs->tabToolTip(0).isEmpty())
            return uiCheckFailed(__LINE__);
        Window detached(desk);
        detached.setFloating(true);
        auto existing = new Page(desk.root, "test-detached", 22, config);
        detached.adopt(existing);
        doubleClickTab(0);
        QTextDocument rainbowText;
        rainbowText.setHtml(rainbowStatus->text());
        if (!desk.rainbow || rainbowStatus->isHidden() || detached.rainbowStatus->isHidden() ||
            rainbowStatus->textFormat() != Qt::RichText ||
            rainbowStatus->accessibleName() != "RAINBOW MODE" || rainbowText.toPlainText() != "RAINBOW MODE" ||
            !first->term->rainbowMode() || !second->term->rainbowMode() || !existing->term->rainbowMode())
            return uiCheckFailed(__LINE__);
        const auto rainbowImage = rainbowStatus->grab().toImage();
        const auto &palette = Theme::rainbowPalette[0];
        QSet<QRgb> remainingColors(std::begin(palette), std::end(palette));
        for (int y = 0; y < rainbowImage.height(); ++y)
            for (int x = 0; x < rainbowImage.width(); ++x)
                remainingColors.remove(rainbowImage.pixel(x, y) & 0xffffff);
        if (int(std::size(palette)) - remainingColors.size() < 4)
            return uiCheckFailed(__LINE__);
        auto added = new Page(desk.root, "test-added", 22, config);
        detached.adopt(added);
        if (!added->term->rainbowMode())
            return uiCheckFailed(__LINE__);
        doubleClickTab(0);
        if (desk.rainbow || !rainbowStatus->isHidden() || !detached.rainbowStatus->isHidden() ||
            first->term->rainbowMode() || second->term->rainbowMode() ||
            existing->term->rainbowMode() || added->term->rainbowMode())
            return uiCheckFailed(__LINE__);
        ui.tabs->setCurrentIndex(tabIndexForPage(second));
    }
    State rejected{{1, 1}, Phase::Closed, rs("TCP connection refused"), false, true};
    second->showFailure(rejected);
    if (second->failure->isHidden() || !second->failure->text().contains("접속 실패") ||
        !second->failure->text().contains("TCP 연결을 거부") ||
        !second->failure->text().contains(second->address()))
        return uiCheckFailed(__LINE__);
    second->showFailure(second->core->state());
    if (!second->failure->isHidden() || !second->failure->text().isEmpty())
        return uiCheckFailed(__LINE__);
#ifdef Q_OS_WIN
    for (auto widget : QList<QWidget *>{this, ui.tabs, ui.history, second->term,
                                        second->files->findChild<QTreeWidget *>("remote")})
        if (!widget || !(widget->font().styleStrategy() & QFont::NoSubpixelAntialias))
            return uiCheckFailed(__LINE__);
#endif
    if (!wheelKeepsTab(ui.tabs) || current() != second || ui.files->currentWidget() != second->files)
        return uiCheckFailed(__LINE__);
    if (siteAddress("2001:db8::1", 2200) != "[[2001:db8::1]:2200]" ||
        endpointText("192.0.2.1", 22) != "192.0.2.1:22" ||
        closeQuestion(second) != "[192.0.2.1:2222]\n세션 로그를 저장하지 않고 종료할까요?" ||
        first->address() != "[test-a:22]" || first->fileAddress() != "test-a:22" ||
        second->fileAddress() != "192.0.2.1:2222" ||
        !ui.tabs->tabText(tabIndexForPage(first)).startsWith("[test-a:22] · ") ||
        !ui.tabs->tabText(tabIndexForPage(second)).startsWith("[192.0.2.1:2222] · "))
        return uiCheckFailed(__LINE__);
    {
        Page resolved(desk.root, "localhost", 1, desk.config);
        resolved.core->start(rs("localhost"), 1, false, {});
        QElapsedTimer waitIp;
        waitIp.start();
        while (waitIp.elapsed() < 2000 && qs(resolved.core->peer_ip()).isEmpty())
            QCoreApplication::processEvents(QEventLoop::AllEvents, 10);
        const auto peerIp = qs(resolved.core->peer_ip());
        if (peerIp.isEmpty() || peerIp == "localhost" || resolved.fileAddress() != "localhost:1")
            return uiCheckFailed(__LINE__);
        resolved.core->stop(resolved.core->state().id);
    }
    bool asked = false;
    dialogs.inspect = [&](QDialog *dialog) {
        auto question = qobject_cast<QMessageBox *>(dialog);
        asked = question && question->text() == closeQuestion(second) &&
                question->windowFlags().testFlag(Qt::FramelessWindowHint);
        dialog->reject();
    };
    closeTab(1);
    if (!asked || pages.size() != 2)
        return uiCheckFailed(__LINE__);
    auto term = second->term;
    if (qEnvironmentVariableIntValue("RP_TEST_PING") == 1) {
        auto info = new SessionInspection(this, "localhost", 22, true);
        QEventLoop loop;
        auto process = info->findChild<QProcess *>();
        auto latency = info->findChild<QLabel *>("latency");
        connect(process, &QProcess::finished, &loop, [&] {
            if (latency->text().endsWith(" ms"))
                loop.quit();
        });
        QTimer::singleShot(3500, &loop, &QEventLoop::quit);
        info->updateSession("연결됨", "127.0.0.1", "demo");
        info->show();
        loop.exec();
        const auto ping = latency->text();
        std::fprintf(stderr, "Loopback ping %s\n", qPrintable(ping));
        if (!ping.endsWith(" ms"))
            return uiCheckFailed(__LINE__);
        qApp->processEvents();
        if (info->findChild<QLabel *>("latency")->width() < info->fontMetrics().horizontalAdvance(ping))
            return uiCheckFailed(__LINE__);
        info->updateSession("대기", {}, {});
        if (latency->text().endsWith(" ms"))
            return uiCheckFailed(__LINE__);
        for (auto address : {"127.0.0.1", "127.0.0.2"}) {
            info->updateSession("연결 중", "127.0.0.1", {});
            info->updateSession("대기", {}, {});
            info->updateSession("연결 중", address, {});
            QTimer::singleShot(3500, &loop, &QEventLoop::quit);
            loop.exec();
            if (process->arguments().last() != address || !latency->text().endsWith(" ms"))
                return uiCheckFailed(__LINE__);
            info->updateSession("대기", {}, {});
        }
        info->close();
    }
    const auto linuxPing = parsePingReply("64 bytes from ::1: icmp_seq=1 ttl=64 time=0.042 ms");
    const auto windowsPing = parsePingReply("Reply from 127.0.0.1: bytes=32 time<1ms TTL=128");
    const auto localizedPing = parsePingReply("192.0.2.2의 응답: 바이트=32 시간=100ms TTL=64");
    if (!linuxPing || linuxPing->ms != 0.042 || !windowsPing || windowsPing->display() != "<1 ms" ||
        !localizedPing || localizedPing->ms != 100 || localizedPing->color() == linuxPing->color() ||
        PingReply{250, false}.color() == localizedPing->color() ||
        parsePingReply("Request timed out.\nMinimum = 0ms, Maximum = 0ms, Average = 0ms") ||
        parsePingReply("Reply from 192.0.2.1: Destination host unreachable."))
        return uiCheckFailed(__LINE__);
    auto menuAction = [](QMenu &menu, QString name) -> QAction * {
        for (auto action : menu.actions())
            if (action->text() == name)
                return action;
        return nullptr;
    };
    QMenu firstMenu;
    populateTabMenu(firstMenu, first);
    for (const auto name :
         {"세션 닫기", "재접속", "연결 상태 점검", "탭 복제", "탭 색상 지정", "세션 정보"})
        if (!menuAction(firstMenu, name))
            return uiCheckFailed(__LINE__);
    menuAction(firstMenu, "세션 정보")->trigger();
    if (!first->inspection || second->inspection || current() != second ||
        first->inspection->windowTitle() != "세션 정보" || first->inspection->isModal())
        return uiCheckFailed(__LINE__);
    first->inspection->close();
    menuAction(firstMenu, "연결 상태 점검")->trigger();
    if (first->inspection->windowTitle() != "연결 상태 점검")
        return uiCheckFailed(__LINE__);
    first->inspection->close();
    auto colors = menuAction(firstMenu, "탭 색상 지정")->menu();
    colors->actions().first()->trigger();
    if (!first->tabColor.isValid() ||
        ui.tabs->tabData(tabIndexForPage(first)).value<QColor>() != first->tabColor ||
        second->tabColor.isValid() || current() != second)
        return uiCheckFailed(__LINE__);
    colors->actions().last()->trigger();
    if (first->tabColor.isValid())
        return uiCheckFailed(__LINE__);
    QMenu secondMenu;
    populateTabMenu(secondMenu, second);
    auto tabsBefore = ui.tabs->grab().toImage();
    menuAction(secondMenu, "탭 색상 지정")->menu()->actions().at(5)->trigger();
    auto category = second->tabColor;
    if (!category.isValid() || tabsBefore == ui.tabs->grab().toImage())
        return uiCheckFailed(__LINE__);
    const auto expectedMono = Theme::initialMonoFamily();
    // Verify legacy font reset for settings.toml versions <= 0.1.2 (and no-op for >= 0.1.3 or incomplete).
    {
        if (UiText::tr("Some previous settings will be reset.") !=
            QStringLiteral("일부 이전 설정 값들을 초기화합니다."))
            return uiCheckFailed(__LINE__);
        if (!isVersionAtMost012("") || !isVersionAtMost012("0.1.0") || !isVersionAtMost012("0.1.1") ||
            !isVersionAtMost012("0.1.2") || !isVersionAtMost012("v0.1.2") ||
            !isVersionAtMost012("0.1.2-beta.1") || isVersionAtMost012("0.1.3") ||
            isVersionAtMost012("0.1.4") || isVersionAtMost012("1.0.0") ||
            isVersionAtMost012("invalid"))
            return uiCheckFailed(__LINE__);
        QTemporaryDir migDir;
        if (!migDir.isValid())
            return uiCheckFailed(__LINE__);
        const QString migRoot = migDir.path();
        QFile sf(migRoot + "/settings.toml");
        if (!sf.open(QIODevice::WriteOnly | QIODevice::Truncate))
            return uiCheckFailed(__LINE__);
        sf.write("schema = 1\napp_version = \"0.1.2\"\ncomplete = true\n"
                 "font = \"OldFont\"\nfallback_font = \"Pretendard Variable\"\nsize = 15\n");
        sf.close();
        auto migCfg = QJsonDocument::fromJson(qs(load_settings(rs(migRoot))).toUtf8()).object();
        if (!migrateLegacyFontSettings(migRoot, migCfg) ||
            migCfg["font"].toString() != expectedMono ||
            !migCfg["fallback_font"].toString().isEmpty() || migCfg["size"].toInt() != 10)
            return uiCheckFailed(__LINE__);
        auto reloadedMig =
            QJsonDocument::fromJson(qs(load_settings(rs(migRoot))).toUtf8()).object();
        if (reloadedMig["font"].toString() != expectedMono ||
            !reloadedMig["fallback_font"].toString().isEmpty() ||
            reloadedMig["size"].toInt() != 10 ||
            migrateLegacyFontSettings(migRoot, reloadedMig))
            return uiCheckFailed(__LINE__);
        QJsonObject modernCfg = reloadedMig;
        modernCfg["app_version"] = "0.1.3";
        modernCfg["font"] = "CustomFont";
        modernCfg["fallback_font"] = "RP Sans";
        modernCfg["size"] = 14;
        if (migrateLegacyFontSettings(migRoot, modernCfg) ||
            modernCfg["font"].toString() != "CustomFont" ||
            modernCfg["fallback_font"].toString() != "RP Sans" || modernCfg["size"].toInt() != 14)
            return uiCheckFailed(__LINE__);
    }
    if (expectedMono != QStringLiteral("Yeomil Mono") ||
        !Theme::isSelectableMonoFamily(QStringLiteral("Yeomil Mono")) ||
        ui.book->count() != 2 || pages.size() != 2 || current() != second ||
        ui.tabs->font().family() != "RP Sans" || ui.tabs->font().pointSize() != 11 ||
        term->font().pointSize() != 10 || term->font().family() != expectedMono) {
        return uiCheckFailed(__LINE__);
    }
    // Verify first-run setup persists initialMonoFamily on both defaults and explicit OK,
    // and missing saved font afterwards falls back to OS monospace (never re-auto-select D2Coding).
    {
        QComboBox filtered;
        filtered.addItem("Other Mono");
        selectMonoFont(filtered, "System Mono", "System Mono");
        if (filtered.currentText() != "System Mono")
            return uiCheckFailed(__LINE__);
        selectMonoFont(filtered, "Other Mono", "System Mono");
        if (filtered.currentText() != "Other Mono" || filtered.count() != 2)
            return uiCheckFailed(__LINE__);
        selectMonoFont(filtered, "Missing Mono", "System Mono");
        if (filtered.currentText() != "System Mono")
            return uiCheckFailed(__LINE__);
        QTemporaryDir firstDefaultsDir, firstOkDir;
        if (!firstDefaultsDir.isValid() || !firstOkDir.isValid())
            return uiCheckFailed(__LINE__);
        auto defCfg =
            QJsonDocument::fromJson(qs(load_settings(rs(firstDefaultsDir.path()))).toUtf8()).object();
        dialogs.inspect = [&](QDialog *d) { d->done(2); };
        if (!configure(this, firstDefaultsDir.path(), defCfg, {}))
            return uiCheckFailed(__LINE__);
        auto reloadedDef =
            QJsonDocument::fromJson(qs(load_settings(rs(firstDefaultsDir.path()))).toUtf8()).object();
        if (!checkFirstFont(reloadedDef, Theme::initialMonoFamily(), __LINE__))
            return false;

        auto okCfg =
            QJsonDocument::fromJson(qs(load_settings(rs(firstOkDir.path()))).toUtf8()).object();
        dialogs.inspect = [&](QDialog *d) { d->accept(); };
        if (!configure(this, firstOkDir.path(), okCfg, {}))
            return uiCheckFailed(__LINE__);
        auto reloadedOk =
            QJsonDocument::fromJson(qs(load_settings(rs(firstOkDir.path()))).toUtf8()).object();
        if (!checkFirstFont(reloadedOk, Theme::initialMonoFamily(), __LINE__))
            return false;

        for (int result : {2, 1}) {
            QTemporaryDir missingDir;
            if (!missingDir.isValid())
                return uiCheckFailed(__LINE__);
            auto missing = reloadedOk;
            missing["complete"] = false;
            missing["font"] = "Missing Font Sample XYZ";
            dialogs.inspect = [result](QDialog *d) { d->done(result); };
            if (!configure(this, missingDir.path(), missing, {}))
                return uiCheckFailed(__LINE__);
            const auto saved =
                QJsonDocument::fromJson(qs(load_settings(rs(missingDir.path()))).toUtf8()).object();
            if (!checkFirstFont(saved, Theme::systemMonoFamily(), __LINE__))
                return false;
        }
        auto missingFontCfg = reloadedOk;
        missingFontCfg["font"] = "Missing Font Sample XYZ";
        missingFontCfg["fallback_font"] = "";
        if (Terminal::terminalFont(missingFontCfg).family() != Theme::systemMonoFamily())
            return uiCheckFailed(__LINE__);
    }
    if (ui.outer->orientation() != Qt::Horizontal || ui.left->orientation() != Qt::Vertical ||
        ui.outer->widget(0) != ui.left || !ui.left->widget(0)->isAncestorOf(ui.history) ||
        ui.left->widget(1) != ui.files || !ui.outer->widget(1)->isAncestorOf(ui.tabs) ||
        !ui.outer->widget(1)->isAncestorOf(term) || !menuBar()->actions().size() ||
        !findChild<QToolBar *>()) {
        return uiCheckFailed(__LINE__);
    }
    const QString sample = "Error ERROR\n모두 정상\n한글 error.\nERRORX\n";
    if (matchingLines(sample, "error", Qt::CaseInsensitive) !=
            QStringList{"Error ERROR", "한글 error.", "ERRORX"} ||
        matchingLines(sample, "error", Qt::CaseSensitive) != QStringList{"한글 error."} ||
        matchingLines(sample, "한글 ERROR.", Qt::CaseInsensitive) != QStringList{"한글 error."} ||
        !matchingLines(sample, "error.*", Qt::CaseInsensitive).isEmpty() ||
        !matchingLines(sample, "", Qt::CaseInsensitive).isEmpty() || search->isEnabled() ||
        search->shortcut() != QKeySequence("Ctrl+Shift+F"))
        return uiCheckFailed(__LINE__);
    for (auto label : statusBar()->findChildren<QLabel *>())
        if (label->text().contains("FPS") || label->text().contains("Raster") ||
            label->text().contains("OpenGL"))
            return uiCheckFailed(__LINE__);
    bool settingsShown = false;
    dialogs.inspect = [&](QDialog *d) {
        auto tabs = d->findChild<QTabWidget *>();
        auto fps = d->findChild<QComboBox *>("fps");
        auto storageMode = d->findChild<QLabel *>("storageMode");
        auto settingsPath = d->findChild<QLabel *>("settingsPath");
        auto dataPath = d->findChild<QLabel *>("dataPath");
        auto updateMode = d->findChild<QComboBox *>("updateMode");
        auto updateInfo = d->findChild<QLabel *>("updateStatus");
        auto checkUpdateNow = d->findChild<QPushButton *>("checkUpdateNow");
        if (!tabs || !fps || !wheelKeepsTab(tabs->tabBar()) || !storageMode ||
            storageMode->text().isEmpty() || !settingsPath ||
            !settingsPath->text().endsWith("settings.toml") || !dataPath ||
            dataPath->text().isEmpty() || !updateMode || updateMode->count() != 3 ||
            updateMode->currentIndex() != 0 || updateMode->currentData().toInt() != 1 ||
            !updateInfo || !checkUpdateNow) {
            d->reject();
            return;
        }
        QStringList titles;
        for (int i = 0; i < tabs->count(); ++i)
            titles << tabs->tabText(i);
        tabs->setCurrentIndex(2);
        QStringList fields;
        for (auto label : d->findChildren<QLabel *>())
            fields.append(label->text());
        auto editor = d->findChild<QKeySequenceEdit *>("copyShortcut");
        auto extended = tabs->widget(4)->findChild<QCheckBox *>("extendedControls");
        auto record = tabs->widget(1)->findChild<QCheckBox *>("recordHistory");
        auto lockMinutes = tabs->widget(1)->findChild<QSpinBox *>("lockMinutes");
        auto settingsChangeMaster = tabs->widget(1)->findChild<QPushButton *>("settingsChangeMaster");
        auto settingsDeleteMaster = tabs->widget(1)->findChild<QPushButton *>("settingsDeleteMaster");
        auto versionUpdateMode = tabs->widget(6)->findChild<QComboBox *>("updateMode");
        auto versionUpdateInfo = tabs->widget(6)->findChild<QLabel *>("updateStatus");
        auto lines = d->findChild<QSpinBox *>("historyLines");
        auto memory = d->findChild<QSpinBox *>("memoryWarningMiB");
        auto recover = d->findChild<QCheckBox *>("recoverOutput");
        auto workspace = d->findChild<QComboBox *>("workspaceMode");
        if (!recover || recover->isChecked() || recover->isEnabled() || !workspace ||
            !versionUpdateMode || !versionUpdateInfo) {
            d->reject();
            return;
        }
        workspace->setCurrentIndex(3);
        if (!recover->isEnabled()) {
            d->reject();
            return;
        }
        auto archive = d->findChild<QSpinBox *>("archiveMiB");
        tabs->setCurrentIndex(5);
        if (d->findChild<QCheckBox *>("aiApiEnabled")) {
            d->reject();
            return;
        }
        auto logEnabled = d->findChild<QCheckBox *>("logEnabled");
        auto logDir = d->findChild<QLineEdit *>("logDir");
        auto chooseLogDir = d->findChild<QPushButton *>("chooseLogDir");
        auto logBufferMiB = d->findChild<QSpinBox *>("logBufferMiB");
        auto logFlushSecs = d->findChild<QComboBox *>("logFlushSecs");
        const bool logDefaultsOk =
            logEnabled && !logEnabled->isChecked() && logDir && !logDir->isEnabled() &&
            chooseLogDir && !chooseLogDir->isEnabled() && logBufferMiB &&
            !logBufferMiB->isEnabled() && logBufferMiB->value() == 1 &&
            logBufferMiB->minimum() == 1 && logBufferMiB->maximum() == 32 && logFlushSecs &&
            !logFlushSecs->isEnabled() && logFlushSecs->currentData().toInt() == 10 &&
            logFlushSecs->findData(0) >= 0;
        if (!logDefaultsOk) {
            d->reject();
            return;
        }
        logEnabled->setChecked(true);
        const bool logToggledOnOk = logDir->isEnabled() && chooseLogDir->isEnabled() &&
                                    logBufferMiB->isEnabled() && logFlushSecs->isEnabled();
        logEnabled->setChecked(false);
        const bool logToggledOffOk = !logDir->isEnabled() && !chooseLogDir->isEnabled() &&
                                     !logBufferMiB->isEnabled() && !logFlushSecs->isEnabled();
        if (!logToggledOnOk || !logToggledOffOk) {
            d->reject();
            return;
        }
        tabs->setCurrentIndex(4);
        if (editor)
            editor->clear();
        settingsShown =
            record && record->isChecked() && lockMinutes && lockMinutes->value() == 0 &&
            lockMinutes->maximum() == 1440 && editor && dispatchCopyChord(editor, false) &&
            editor->keySequence() == QKeySequence("Ctrl+Shift+C") && lines && lines->value() == 2048 &&
            lines->maximum() == 8192 && archive && archive->value() == 4 && archive->maximum() == 16 &&
            memory && memory->value() == 1024 && memory->minimum() == 64 && memory->maximum() == 65536 &&
            d->windowFlags().testFlag(Qt::FramelessWindowHint) && fields.contains("OpenGL") &&
            fields.contains("GPU") && fields.contains("Test GPU") && fields.contains("프레임 제한") &&
            fields.contains("설정 파일 경로") && fields.contains("유휴 시 자동 잠금") &&
            fields.contains("마스터 비밀번호") && fields.contains("렌더러") &&
            record->text() == "로그인에 성공한 세션만 자동 로그인 등록" &&
            settingsChangeMaster && settingsChangeMaster->text() == "변경" &&
            settingsDeleteMaster && settingsDeleteMaster->text() == "삭제" &&
            titles == QStringList{"일반", "보안", "성능", "모양", "조작", "로그", "버전"} &&
            extended && !extended->isChecked() && extended->text() == "Rogue 모드" &&
            d->findChild<QLabel *>("rogueModeNote") &&
            d->findChild<QLabel *>("rogueModeNote")->text() ==
                QStringLiteral("넘패드의 입력을 전통적인 Rogue의 방향키 조작으로 전환합니다.") &&
            fps->itemText(0) == "30 (절전)" && fps->currentText() == "60 (균형)" &&
            fps->currentData().toInt() == 60 && fps->itemText(2) == "120";
        d->reject();
    };
    if (configure(this, desk.root, config, "OpenGL", "Test GPU", {}, &*desk.updater) ||
        !settingsShown)
        return uiCheckFailed(__LINE__);
    {
        auto updBar = statusBar()->findChild<QToolButton *>("updateStatusBar");
        if (!updBar || !updBar->isHidden())
            return uiCheckFailed(__LINE__);
        if (!desk.updater->check_updates(true, true))
            return uiCheckFailed(__LINE__);
        const auto updSt = desk.updater->status();
        if (updSt.configured || updSt.can_self_install || updSt.detail.empty())
            return uiCheckFailed(__LINE__);
        if (translatedMessage(qs(updSt.detail)) !=
                "이 개발 빌드에는 릴리스 업데이트 채널이 설정되어 있지 않습니다." ||
            translatedMessage("HTTPS update request returned HTTP 404") !=
                "HTTPS 업데이트 요청이 HTTP 404 오류를 반환했습니다" ||
            !translatedMessage(
                 "Version v0.1.1 previously failed to install (Update package SHA-256 verification failed); automatic re-install is blocked.")
                 .contains("SHA-256 무결성 검증에 실패했습니다"))
            return uiCheckFailed(__LINE__);
    }
    if (QFileInfo::exists(desk.root + "/logs"))
        return uiCheckFailed(__LINE__);
    {
        auto logLabel = statusBar()->findChild<QLabel *>("logStatus");
        auto activePage = current();
        if (!logLabel || !activePage || !logLabel->isHidden())
            return uiCheckFailed(__LINE__);
        auto logCfg = desk.config;
        logCfg["log_enabled"] = true;
        logCfg["log_dir"] = desk.root + "/test-logs";
        logCfg["log_buffer_mib"] = 1;
        logCfg["log_flush_secs"] = 0;
        activePage->applyLogConfig(logCfg);
        activePage->core->set_log_paused(true);
        renderStatus();
        const bool pausedVisible = !logLabel->isHidden();
        activePage->core->set_log_paused(false);
        renderStatus();
        const bool activeVisible = !logLabel->isHidden();
        activePage->applyLogConfig(desk.config);
        renderStatus();
        const bool offHidden = logLabel->isHidden();
        if (!pausedVisible || !activeVisible || !offHidden || logFlushTimer.isActive())
            return uiCheckFailed(__LINE__);
        // Verify logFlushTimer tracks log_enabled && log_flush_secs > 0.
        auto savedCfg = desk.config;
        desk.config["log_enabled"] = true;
        desk.config["log_flush_secs"] = 10;
        updateLogTimer();
        const bool timerOn = logFlushTimer.isActive();
        desk.config["log_flush_secs"] = 0;
        updateLogTimer();
        const bool timerOffZero = !logFlushTimer.isActive();
        desk.config = savedCfg;
        updateLogTimer();
        if (!timerOn || !timerOffZero || logFlushTimer.isActive())
            return uiCheckFailed(__LINE__);
    }
    auto keyCore = new_core(rs(desk.root));
    Terminal keyTest(*keyCore);
    keyTest.apply(config);
    if (!keyTest.checkClipboard())
        return uiCheckFailed(__LINE__);
    if (QGuiApplication::platformName() == "offscreen") {
        bool confirmed = false;
        keyTest.setInputTarget(true);
        keyTest.phase = Phase::Online;
        keyTest.show();
        keyTest.activateWindow();
        keyTest.setFocus();
        qApp->processEvents();
        QString note;
        keyTest.notice = [&](QString text) { note = text; };
        QInputMethodEvent composing("한", {});
        QApplication::sendEvent(&keyTest, &composing);
        QKeyEvent tabPress(QEvent::KeyPress, Qt::Key_Tab, Qt::NoModifier);
        QApplication::sendEvent(&keyTest, &tabPress);
        if (!note.contains("조합"))
            return uiCheckFailed(__LINE__);
        note.clear();
        QApplication::clipboard()->setText("test");
        QKeyEvent pasteWhileComposing(QEvent::KeyPress, Qt::Key_Insert, Qt::ShiftModifier);
        QApplication::sendEvent(&keyTest, &pasteWhileComposing);
        if (!note.contains("조합"))
            return uiCheckFailed(__LINE__);
        keyTest.clearFocus();
        keyTest.setFocus();
        keyTest.notice = {};
        dialogs.inspect = [&](QDialog *d) {
            auto preview = d->findChild<QPlainTextEdit *>();
            auto box = d->findChild<QDialogButtonBox *>();
            auto ok = box ? box->button(QDialogButtonBox::Ok) : nullptr;
            auto cancel = box ? box->button(QDialogButtonBox::Cancel) : nullptr;
            bool hasWarning = false;
            for (auto label : d->findChildren<QLabel *>())
                if (label->text().contains("줄바꿈 문자가 포함된 텍스트를 붙여넣을 시"))
                    hasWarning = true;
            const QSize base = d->sizeHint();
            QSize expected(qRound(base.width() * 2.5), qRound(base.height() * 1.5));
            if (auto scr = d->screen()) {
                const QSize avail = scr->availableGeometry().size();
                expected = expected.boundedTo(
                    QSize(qMax(320, avail.width() - 48), qMax(240, avail.height() - 48)));
            }
            confirmed = preview && preview->isReadOnly() &&
                        preview->toPlainText() == "first\nsecond\n" && ok && ok->isDefault() &&
                        (!cancel || !cancel->isDefault()) && hasWarning &&
                        d->width() >= expected.width() - 2 && d->height() >= expected.height() - 2;
            d->reject();
        };
        QApplication::clipboard()->setText("first\nsecond\n");
        QKeyEvent pasteEvent(QEvent::KeyPress, Qt::Key_Insert, Qt::ShiftModifier);
        QApplication::sendEvent(&keyTest, &pasteEvent);
        QApplication::clipboard()->clear();
        keyTest.hide();
        activateWindow();
        term->setFocus();
        qApp->processEvents();
        if (!confirmed || keyTest.previewDialog)
            return uiCheckFailed(__LINE__);
    }
    if (!softwareGpu("Mesa llvmpipe") || !softwareGpu("Microsoft Basic Render Driver") ||
        softwareGpu("Example GPU"))
        return uiCheckFailed(__LINE__);
    if (!QFontDatabase::families().contains("RP Sans"))
        return uiCheckFailed(__LINE__);
    {
        bool hasRegular = false, hasBold = false;
        for (const auto &style : QFontDatabase::styles("RP Sans")) {
            const int w = QFontDatabase::weight("RP Sans", style);
            if (w == QFont::Normal)
                hasRegular = true;
            if (w == QFont::Bold)
                hasBold = true;
        }
        if (!hasRegular || !hasBold)
            return uiCheckFailed(__LINE__);
    }
    auto fallbackConfig = config;
    const auto symbolFamily = Theme::symbolFallbackFamily();
    fallbackConfig["fallback_font"] = "RP Sans";
    term->apply(fallbackConfig);
    const QFont withUserFallback = term->font();
    if (withUserFallback.families() != QStringList{expectedMono, "RP Sans", symbolFamily})
        return uiCheckFailed(__LINE__);
    {
        const bool hasLegacyPretendard =
            QFontDatabase::families().contains("Pretendard Variable") &&
            !QFontDatabase::isPrivateFamily("Pretendard Variable");
        const QString expectedLegacy =
            hasLegacyPretendard ? QStringLiteral("Pretendard Variable") : QStringLiteral("RP Sans");
        fallbackConfig["fallback_font"] = "Pretendard Variable";
        term->apply(fallbackConfig);
        if (term->font().families() != QStringList{expectedMono, expectedLegacy, symbolFamily})
            return uiCheckFailed(__LINE__);
        auto legacyCfg = desk.config;
        legacyCfg["complete"] = true;
        legacyCfg["fallback_font"] = "Pretendard Variable";
        bool legacyDialogOk = false;
        dialogs.inspect = [&](QDialog *d) {
            auto box = d->findChild<QComboBox *>("fallbackFont");
            legacyDialogOk = box && box->currentData().toString() == expectedLegacy;
            d->accept();
        };
        if (!configure(this, desk.root, legacyCfg, {}) || !legacyDialogOk ||
            legacyCfg["fallback_font"].toString() != expectedLegacy)
            return uiCheckFailed(__LINE__);
    }
    fallbackConfig["fallback_font"] = "Unavailable sample family xyz";
    term->apply(fallbackConfig);
    const QFont withoutUserFallback = term->font();
    if (withoutUserFallback.families() != QStringList{expectedMono, symbolFamily})
        return uiCheckFailed(__LINE__);
    {
        QFont boldA = withUserFallback, boldB = withoutUserFallback;
        boldA.setBold(true);
        boldB.setBold(true);
        auto &atlasA = GlyphAtlas::sharedFor(term, withUserFallback, boldA, 8.0, 16.0, 12.0);
        auto &atlasB = GlyphAtlas::sharedFor(term, withoutUserFallback, boldB, 8.0, 16.0, 12.0);
        if (&atlasA == &atlasB)
            return uiCheckFailed(__LINE__);
    }
    {
        auto directSymbolCfg = config;
        directSymbolCfg["font"] = symbolFamily;
        directSymbolCfg["fallback_font"] = "";
        if (Terminal::terminalFont(directSymbolCfg).families() !=
            QStringList{Theme::systemMonoFamily(), symbolFamily})
            return uiCheckFailed(__LINE__);
    }
    if (Theme::isSelectableMonoFamily(symbolFamily) ||
        Theme::isSelectableMonoFamily("Symbols Nerd Font") ||
        !Theme::isSelectableMonoFamily("CaskaydiaMono Nerd Font Mono") ||
        Theme::isSelectableMonoFamily("CaskaydiaMono Nerd Font Propo"))
        return uiCheckFailed(__LINE__);
    {
        auto renderGlyph = [&](const QString &glyph) {
            QImage img(40, 40, QImage::Format_ARGB32_Premultiplied);
            img.fill(Qt::black);
            QPainter gp(&img);
            gp.setPen(Qt::white);
            gp.setFont(term->font());
            gp.drawText(QRect(0, 0, 40, 40), Qt::AlignCenter, glyph);
            return img;
        };
        const QImage blank = renderGlyph(QStringLiteral(" "));
        const QImage folder = renderGlyph(QString::fromUtf8("\xee\x97\xbf"));
        const QImage ssh = renderGlyph(QString::fromUtf8("\xf3\xb0\xa2\xac"));
        const QImage missing = renderGlyph(QString::fromUtf8("\xee\xbf\xbf"));
        if (folder == blank || ssh == blank || folder == ssh || folder == missing || ssh == missing)
            return uiCheckFailed(__LINE__);
        QFont boldTerm = term->font();
        boldTerm.setBold(true);
        auto &atlas = GlyphAtlas::sharedFor(term, term->font(), boldTerm, 12.0, 24.0, 18.0);
        QImage atlasImg(48, 32, QImage::Format_ARGB32_Premultiplied);
        atlasImg.fill(Qt::black);
        QPainter ap(&atlasImg);
        std::vector<QPainter::PixmapFragment> frags;
        const bool enqueued =
            atlas.enqueue(ap, frags, GlyphAtlasKey{0xE5FFu, QColor(Qt::white).rgba(), 0}, 4.0, 4.0);
        if (enqueued) {
            atlas.flush(ap, frags);
            QImage emptyImg(48, 32, QImage::Format_ARGB32_Premultiplied);
            emptyImg.fill(Qt::black);
            if (atlasImg == emptyImg)
                return uiCheckFailed(__LINE__);
        }
    }
    term->apply(config);
    auto gpuConfig = config;
    gpuConfig["gpu"] = true;
    const auto forced = qApp->property("forceCpu");
    qApp->setProperty("forceCpu", true);
    const bool bypass = gpuRequested(gpuConfig);
    qApp->setProperty("forceCpu", forced);
    if (bypass)
        return uiCheckFailed(__LINE__);
    bool noSession = false;
    dialogs.inspect = [&](QDialog *d) {
        if (auto tabs = d->findChild<QTabWidget *>())
            tabs->setCurrentIndex(2);
        QStringList labels;
        for (auto label : d->findChildren<QLabel *>())
            labels.append(label->text());
        noSession = labels.contains("GPU") && !labels.contains("사용 안 함") &&
                    labels.join(' ').contains("OpenGL");
        d->reject();
    };
    if (configure(this, desk.root, gpuConfig, {}) || !noSession)
        return uiCheckFailed(__LINE__);
    bool highlightUiOk = false;
    auto highlightCfg = config;
    dialogs.inspect = [&](QDialog *d) {
        if (auto tabs = d->findChild<QTabWidget *>())
            tabs->setCurrentIndex(3);
        auto enabled = d->findChild<QCheckBox *>("highlightEnabled");
        auto preserve = d->findChild<QCheckBox *>("highlightPreserveColors");
        auto warn = d->findChild<QLineEdit *>("highlightWarn");
        auto err = d->findChild<QLineEdit *>("highlightError");
        auto crit = d->findChild<QLineEdit *>("highlightCritical");
        auto warnColor = d->findChild<QPushButton *>("highlightWarnColor");
        auto errColor = d->findChild<QPushButton *>("highlightErrorColor");
        auto critColor = d->findChild<QPushButton *>("highlightCriticalColor");
        auto reset = d->findChild<QPushButton *>("resetHighlight");
        if (enabled && preserve && warn && err && crit && warnColor && errColor && critColor &&
            reset && enabled->isChecked() && !preserve->isChecked() && preserve->isEnabled() &&
            warn->text() == "CAUTION, WARN, WARNING, 주의, 경고" &&
            err->text() == "ERROR, FAILED, 오류, 실패" &&
            crit->text() == "CRITICAL, FATAL, 심각, 치명적" && warnColor->text() == "#f0c674" &&
            errColor->text() == "#ff8182" && critColor->text() == "#ff5572") {
            enabled->setChecked(false);
            const bool disabledOk = !preserve->isEnabled() && !warn->isEnabled() &&
                                    !err->isEnabled() && !crit->isEnabled() &&
                                    !warnColor->isEnabled() && !errColor->isEnabled() &&
                                    !critColor->isEnabled() && reset->isEnabled();
            warn->setText("changed");
            reset->click();
            highlightUiOk = disabledOk && enabled->isChecked() && !preserve->isChecked() &&
                            preserve->isEnabled() && warn->isEnabled() && err->isEnabled() &&
                            crit->isEnabled() && warnColor->isEnabled() && errColor->isEnabled() &&
                            critColor->isEnabled() &&
                            warn->text() == "CAUTION, WARN, WARNING, 주의, 경고" &&
                            warnColor->text() == "#f0c674";
        }
        d->reject();
    };
    if (configure(this, desk.root, highlightCfg, {}) || !highlightUiOk)
        return uiCheckFailed(__LINE__);
    auto selectLanguage = [&](const QString &code) {
        auto prefs = findChild<QAction *>("preferences");
        if (!prefs)
            return uiCheckFailed(__LINE__);
        dialogs.inspect = [&](QDialog *d) {
            auto box = d->findChild<QComboBox *>("language");
            auto fallback = d->findChild<QComboBox *>("fallbackFont");
            if (!box || box->findData(code) < 0 || !fallback ||
                fallback->findData("RP Sans") < 0) {
                d->reject();
                return;
            }
            if (auto tabs = d->findChild<QTabWidget *>())
                tabs->setCurrentIndex(3);
            auto welcomeType = d->findChild<QComboBox *>("welcomeType");
            auto editArt = d->findChild<QPushButton *>("editArt");
            auto record = d->findChild<QCheckBox *>("recordHistory");
            if (!welcomeType || welcomeType->isEnabled() != kWelcomeImageEnabled ||
                (!kWelcomeImageEnabled && welcomeType->currentIndex() != 0) || !editArt || !record ||
                record->isChecked() != (code == "en")) {
                d->reject();
                return;
            }
            dialogs.inspect = [&](QDialog *editor) {
                if (auto text = editor->findChild<QPlainTextEdit *>("artText"))
                    text->setPlainText(code == "en" ? "   <test>\n  /--/" : "");
                editor->accept();
            };
            editArt->click();
            record->setChecked(code != "en");
            fallback->setCurrentIndex(code == "en" ? fallback->findData("RP Sans") : 0);
            box->setCurrentIndex(box->findData(code));
            d->accept();
        };
        prefs->trigger();
        sync();
        auto stored = QJsonDocument::fromJson(qs(load_settings(rs(desk.root))).toUtf8()).object();
        return QFileInfo::exists(QDir(desk.root).filePath("settings.toml")) &&
               !QFileInfo::exists(QDir(desk.root).filePath("logs")) && prompt->text() == ">_" &&
               artwork->text() == (code == "en" ? "   <test>\n  /--/" : "") &&
               stored["language"].toString() == code &&
               stored["record_history"].toBool() == (code != "en") &&
               stored["fallback_font"].toString() == (code == "en" ? "RP Sans" : "");
    };
    auto fileToolsMatch = [](FilePanel *files, const QStringList &tips) {
        auto bar = files->findChild<QToolBar *>("fileActions");
        const Tool icons[] = {Tool::Home, Tool::Up, Tool::Refresh, Tool::Upload, Tool::Download};
        if (!bar || tips.size() != qsizetype(std::size(icons)))
            return false;
        const auto actions = bar->actions();
        if (actions.size() != tips.size())
            return false;
        for (int i = 0; i < actions.size(); ++i) {
            auto button = qobject_cast<QToolButton *>(bar->widgetForAction(actions.at(i)));
            if (!button || button->toolButtonStyle() != Qt::ToolButtonIconOnly ||
                button->toolTip() != tips.at(i) || button->icon().isNull() ||
                button->icon().pixmap(16).toImage() != toolIcon(icons[i]).pixmap(16).toImage())
                return false;
        }
        return true;
    };
    auto identity = second->core.operator->();
    if (!selectLanguage("en") ||
        !fileToolsMatch(second->files, {"Home", "Up", "Refresh", "Upload file", "Download"}) ||
        summaryCheck.question() != "There are currently 4 active sessions. Exit?" ||
        ui.tabs->tabText(0) != "Home" || ui.book->tabText(0) != "History" ||
        search->text() != "Search session" ||
        menuBar()->actions().first()->text() != "Session" || ui.dock->text() != "Dock" ||
        second->files->findChild<QTreeWidget *>()->headerItem()->text(1) != "Size" ||
        second->files->findChild<QLineEdit *>("remotePath")->placeholderText() != "Remote folder" ||
        second->footer->findChild<QLabel *>()->text() != "Disconnected." ||
        translatedMessage("Authentication error") != "Authentication error" || !selectLanguage("ko") ||
        ui.tabs->tabText(0) != "홈" || ui.book->tabText(0) != "접속 기록" ||
        search->text() != "세션 검색" ||
        translatedMessage("Authentication error") != "인증 오류" ||
        current()->core.operator->() != identity)
        return uiCheckFailed(__LINE__);
    QAction probe;
    QLabel display;
    int delivered = 0;
    connect(&probe, &QAction::triggered, &display, [&] {
        display.setText(QString::number(default_fps()));
        if (QThread::currentThread() == qApp->thread())
            ++delivered;
    });
    probe.trigger();
    if (delivered != 1 || display.text() != "60") {
        return uiCheckFailed(__LINE__);
    }
    State visit{};
    visit.id = {42, 1};
    if (first->shouldRecord(visit, true))
        return uiCheckFailed(__LINE__);
    visit.reached_shell = true;
    if (first->shouldRecord(visit, false) || first->shouldRecord(visit, true))
        return uiCheckFailed(__LINE__);
    ++visit.id.attempt;
    if (!first->shouldRecord(visit, true) || first->shouldRecord(visit, true))
        return uiCheckFailed(__LINE__);
    dialogs.inspect = [&](QDialog *d) {
        auto input = d->findChild<QLineEdit *>("siteAlias");
        auto host = d->findChild<QLineEdit *>("favoriteHost");
        if (!input || !host) {
            d->reject();
            return;
        }
        host->setText("example.org");
        input->setText("  개발  ");
        d->accept();
    };
    editSite();
    if (!ui.favorites->count()) {
        QEventLoop loop;
        connect(ui.favorites->model(), &QAbstractItemModel::rowsInserted, &loop, &QEventLoop::quit);
        QTimer::singleShot(1200, &loop, &QEventLoop::quit);
        loop.exec();
    }
    if (ui.book->currentWidget() != ui.favorites || ui.favorites->count() != 1 || ui.history->count() ||
        ui.favorites->item(0)->text() != "개발\n[example.org:22]")
        return uiCheckFailed(__LINE__);
    ui.book->setCurrentIndex(0);
    bool aliasChecked = false, clearChecked = false;
    dialogs.inspect = [&](QDialog *d) {
        auto input = d->findChild<QLineEdit *>("siteAlias");
        aliasChecked = input && input->text() == "개발" && input->maxLength() == 64 &&
                       d->findChildren<QLineEdit *>().size() == 1;
        d->reject();
    };
    editSite("192.0.2.1", 2222, "개발");
    dialogs.inspect = [&](QDialog *d) {
        auto box = qobject_cast<QMessageBox *>(d);
        clearChecked = box && box->defaultButton() == box->button(QMessageBox::No);
        d->reject();
    };
    clearHistory();
    if (!aliasChecked || !clearChecked)
        return uiCheckFailed(__LINE__);
    Sites sampleSites;
    for (int port : {22, 2222}) {
        Site site;
        site.host = rs("192.0.2.1");
        site.port = port;
        site.seen = QDateTime(QDate(2026, 12, 15), QTime(9, 5)).toSecsSinceEpoch();
        site.favorite = port == 2222;
        if (site.favorite)
            site.alias = rs("개발");
        sampleSites.entries.push_back(std::move(site));
    }
    showSites(sampleSites);
    if (ui.history->count() != 2 || ui.favorites->count() != 1 ||
        ui.history->sizeHintForRow(1) <= ui.history->sizeHintForRow(0) ||
        ui.history->item(0)->text() != "[192.0.2.1:22] 12-15 09:05" ||
        ui.history->item(1)->text() != "개발\n[192.0.2.1:2222] 12-15 09:05" ||
        ui.favorites->item(0)->text() != "개발\n[192.0.2.1:2222]" ||
        !ui.tabs->tabText(tabIndexForPage(second)).startsWith("[192.0.2.1:2222] · ") ||
        ui.history->item(1)->data(Qt::UserRole + 1).toInt() != 2222 ||
        ui.history->item(0)->icon().pixmap(16).toImage() !=
            toolIcon(Tool::Session).pixmap(16).toImage() ||
        ui.history->item(1)->icon().pixmap(16).toImage() != toolIcon(Tool::Star).pixmap(16).toImage())
        return uiCheckFailed(__LINE__);
    ui.history->setCurrentRow(0);
    auto horizontal = ui.outer->sizes(), vertical = ui.left->sizes();
    ui.outer->setSizes({435, 640});
    ui.left->setSizes({325, 300});
    if (ui.outer->sizes() == horizontal || ui.left->sizes() == vertical) {
        return uiCheckFailed(__LINE__);
    }
    if (ui.history->currentRow() != 0 || ui.tabs->currentIndex() != tabIndexForPage(second)) {
        return uiCheckFailed(__LINE__);
    }
    for (auto splitter : {ui.outer, ui.left}) {
        auto handle = splitter->handle(1);
        const bool horizontal = splitter->orientation() == Qt::Horizontal;
        if (splitter->handleWidth() != 1 || (horizontal ? handle->width() : handle->height()) <= 1)
            return uiCheckFailed(__LINE__);
        if (splitter->devicePixelRatioF() == 1) {
            const auto center = handle->geometry().center();
            const auto delta = horizontal ? QPoint(1, 0) : QPoint(0, 1);
            const auto strip = splitter->grab(QRect(center - delta, center + delta)).toImage();
            const QColor divider("#d2d7dd");
            if (strip.pixelColor(delta) != divider || strip.pixelColor(0, 0) == divider ||
                strip.pixelColor(delta * 2) == divider)
                return uiCheckFailed(__LINE__);
        }
    }
    if (config["gpu"].toBool() || default_fps() != 60 || config["fps"].toInt() != 60 ||
        term->renderer != UiText::tr("CPU (S/W)")) {
        return uiCheckFailed(__LINE__);
    }
    FrameGate gate;
    gate.visible = true;
    int count = 0;
    for (qint64 now = 0; now < 60000000000LL; now += 16666667) {
        gate.dirty = true;
        if (gate.take(now))
            ++count;
        gate.dirty = true;
        if (gate.take(now + 16666666)) {
            return uiCheckFailed(__LINE__);
        }
    }
    if (count != 3600) {
        return uiCheckFailed(__LINE__);
    }
    gate.visible = false;
    if (gate.take(61000000000LL)) {
        return uiCheckFailed(__LINE__);
    }
    gate.visible = true;
    if (!gate.take(62000000000LL) || gate.take(63000000000LL)) {
        return uiCheckFailed(__LINE__);
    }
    SecretEdit edit;
    if (!edit.inputMethodHints().testFlag(Qt::ImhSensitiveData))
        return uiCheckFailed(__LINE__);
    edit.insert("fake");
    int firstMask = edit.maskCount();
    edit.insert("2");
    if (edit.text() != "fake2" || firstMask < 8 || firstMask > 16 || firstMask == edit.maskCount()) {
        return uiCheckFailed(__LINE__);
    }
    edit.setSelection(1, 2);
    edit.backspace();
    if (edit.text() != "fe2" || edit.maskCount() < 8) {
        return uiCheckFailed(__LINE__);
    }
    edit.selectAll();
    edit.backspace();
    if (edit.maskCount() || !edit.text().isEmpty()) {
        return uiCheckFailed(__LINE__);
    }
    {
        SignIn signIn(this, "[server.example:22]");
        auto dest = signIn.findChild<QLabel *>("signInDestination");
        auto user = signIn.findChild<QLineEdit *>("username");
        auto secret = signIn.findChild<QLineEdit *>("secret");
        auto remember = signIn.findChild<QCheckBox *>("rememberLogin");
        auto automatic = signIn.findChild<QCheckBox *>("autoLogin");
        auto submit = signIn.findChild<QDialogButtonBox *>()->button(QDialogButtonBox::Ok);
        auto unlock = signIn.findChild<QToolButton *>("unlockAccounts");
        auto accToggle = signIn.findChild<QToolButton *>("savedAccountsToggle");
        auto accPanel = signIn.findChild<QFrame *>("savedAccountsPanel");
        auto addBtn = signIn.findChild<QPushButton *>("addSavedAccount");
        auto savedLoginBtn = signIn.findChild<QPushButton *>("savedAccountSignIn");
        // Duplicate SSH key controls must not exist in the ID/PW sign-in dialog.
        if (signIn.findChild<QPushButton *>("keyMode") ||
            signIn.findChild<QPlainTextEdit *>("keyBody") ||
            signIn.findChild<QPushButton *>("pasteKey"))
            return uiCheckFailed(__LINE__);
        if (!dest || dest->text() != "server.example:22" || !remember || !automatic ||
            remember->isChecked() || automatic->isEnabled() || !unlock || !accToggle || !accPanel ||
            !addBtn || !savedLoginBtn || !user || !secret || submit->isEnabled() ||
            secret->echoMode() != QLineEdit::NoEcho || secret->accessibleName() != "비밀번호")
            return uiCheckFailed(__LINE__);
        auto signInForm = signIn.findChild<QFormLayout *>("signInForm");
        auto signInChecks = signIn.findChild<QVBoxLayout *>("signInChecks");
        if (!signInForm || signInForm->horizontalSpacing() != 5 ||
            signInForm->verticalSpacing() != 5 || !signInChecks || signInChecks->spacing() != 5)
            return uiCheckFailed(__LINE__);
        // Locked state: padlock icon visible, > toggle hidden
        signIn.show();
        QApplication::processEvents();
        signIn.setSavedAccountsForTest({}, true);
        QApplication::processEvents();
        if (!unlock->isVisible() || unlock->icon().isNull() || accToggle->isVisible() ||
            accPanel->isVisible())
            return uiCheckFailed(__LINE__);
        for (const bool isKey : {false, true}) {
            signIn.setSavedAccountsForTest({{"single", isKey}}, false);
            if (unlock->isVisible() || !accToggle->isVisible() || accPanel->isVisible())
                return uiCheckFailed(__LINE__);
            accToggle->click();
            if (!accPanel->isVisible() || !savedLoginBtn->isEnabled())
                return uiCheckFailed(__LINE__);
            accToggle->click();
        }
        // Unlocked with 2+ saved accounts: padlock hidden, > toggle visible and expandable
        signIn.setSavedAccountsForTest({{"root", true}, {"ubuntu", false}}, false);
        QApplication::processEvents();
        if (unlock->isVisible() || !accToggle->isVisible() || accToggle->text() != ">" ||
            accPanel->isVisible())
            return uiCheckFailed(__LINE__);
        const int signInCollapsedW = signIn.width();
        accToggle->click();
        QApplication::processEvents();
        if (accToggle->text() != "<" || !accPanel->isVisible() ||
            signIn.width() <= signInCollapsedW + 200 || !addBtn->isVisible() ||
            !savedLoginBtn->isEnabled())
            return uiCheckFailed(__LINE__);
        accToggle->click();
        QApplication::processEvents();
        if (accToggle->text() != ">" || accPanel->isVisible())
            return uiCheckFailed(__LINE__);
        signIn.hide();

        remember->click();
        automatic->click();
        if (!automatic->isChecked())
            return uiCheckFailed(__LINE__);
        user->setText("demo");
        if (submit->isEnabled())
            return uiCheckFailed(__LINE__);
        secret->setText("sample password");
        if (!submit->isEnabled())
            return uiCheckFailed(__LINE__);

        // Verify KeyBody / KeyEye security guarantees inside NewSessionDialog's SSH key panel.
        NewSessionDialog keyCheck(this);
        auto toggle = keyCheck.findChild<QToolButton *>("sshKeyToggle");
        auto body = keyCheck.findChild<QPlainTextEdit *>("newSessionKeyBody");
        auto eye = keyCheck.findChild<QToolButton *>("newSessionKeyEye");
        if (!toggle || !body || !eye)
            return uiCheckFailed(__LINE__);
        keyCheck.show();
        QApplication::processEvents();
        toggle->click();
        QApplication::processEvents();
        const QString sampleKey = "synthetic\nkey body";
        body->setPlainText(sampleKey);
        if (body->toPlainText() != sampleKey || eye->isChecked() || !eye->isEnabled())
            return uiCheckFailed(__LINE__);
        auto *keyAccess = QAccessible::queryAccessibleInterface(body);
        if (!keyAccess || keyAccess->textInterface() || keyAccess->editableTextInterface() ||
            keyAccess->valueInterface() || !keyAccess->text(QAccessible::Value).isEmpty())
            return uiCheckFailed(__LINE__);
        if (QGuiApplication::platformName() == "offscreen") {
            // A UTF-8 byte limit must also apply to the editor's standard paste path.
            QApplication::clipboard()->setText(QString(KeyBody::maxPasteBytes / 2 + 1, QChar(0x00e9)));
            body->selectAll();
            body->paste();
            if (body->toPlainText() != sampleKey)
                return uiCheckFailed(__LINE__);
            QApplication::clipboard()->setText(sampleKey);
            body->paste();
            if (body->toPlainText() != sampleKey)
                return uiCheckFailed(__LINE__);
            QApplication::clipboard()->clear();
        }
        const auto masked = body->grab().toImage();
        if (QGuiApplication::platformName() == "offscreen") {
            body->selectAll();
            body->copy();
            if (QApplication::clipboard()->text() == sampleKey)
                return uiCheckFailed(__LINE__);
            QApplication::clipboard()->clear();
            body->moveCursor(QTextCursor::End);
        }
        eye->click();
        if (!eye->isChecked() || body->grab().toImage() == masked || body->toPlainText() != sampleKey)
            return uiCheckFailed(__LINE__);
        eye->click();
        if (eye->isChecked() || body->grab().toImage() != masked)
            return uiCheckFailed(__LINE__);
        keyCheck.hide();
    }
    Token id{1, 3};
    State s{id, Phase::Online, {}, true, false};
    if (!pasteAllowed(s, id, true, true) || pasteAllowed(s, {2, 3}, true, true) ||
        pasteAllowed(s, {1, 2}, true, true) || pasteAllowed(s, id, false, true) ||
        pasteAllowed(s, id, true, false)) {
        return uiCheckFailed(__LINE__);
    }
    s.phase = Phase::Closed;
    if (pasteAllowed(s, id, true, true)) {
        return uiCheckFailed(__LINE__);
    }
    if (pasted("x\r\n", true) != "\x1b[200~x\r\n\x1b[201~") {
        return uiCheckFailed(__LINE__);
    }
    for (auto text : {QStringLiteral("한\r\n둘\r\n\r\n셋\r\n"), QStringLiteral("한\n둘\n\n셋\n"),
                      QStringLiteral("한\r둘\r\r셋\r"), QStringLiteral("한\r\n둘\r\r\n셋\n")}) {
        normalizePasteNewlines(text);
        const auto expected = QStringLiteral("한\n둘\n\n셋\n").toUtf8();
        if (pasted(text, false) != expected ||
            pasted(text, true) != "\x1b[200~" + expected + "\x1b[201~")
            return uiCheckFailed(__LINE__);
    }
    auto twoLines = QStringLiteral("  first  \r\n\tsecond");
    normalizePasteNewlines(twoLines);
    if (pasted(twoLines, false) != "  first  \n\tsecond")
        return uiCheckFailed(__LINE__);
    const auto homeTool = toolIcon(Tool::Home);
    if (homeTool.cacheKey() != toolIcon(Tool::Home).cacheKey())
        return uiCheckFailed(__LINE__);
    const auto homeIcon = homeTool.pixmap(QSize(16, 16), 1.0).toImage();
    if (homeIcon.pixelColor(8, 2).red() < 230 || homeIcon.pixelColor(3, 11).green() < 230 ||
        homeIcon.pixelColor(6, 9).blue() <= homeIcon.pixelColor(6, 9).red())
        return uiCheckFailed(__LINE__);
    activateWindow();
    qApp->processEvents();
    settleActivation(*this);
    // Tab right-click menu must no longer contain split items.
    {
        QMenu tabMenu;
        populateTabMenu(tabMenu, first);
        for (const char *removed :
             {"좌우 분할", "상하 분할", "분할 영역 추가", "분할 방향 전환", "분할 해제"}) {
            if (menuAction(tabMenu, QString::fromUtf8(removed)))
                return uiCheckFailed(__LINE__);
        }
    }
    auto *splitBtn = ui.tools->findChild<QWidget *>("splitView");
    if (!splitBtn || splitAction->text() != "창 분할")
        return uiCheckFailed(__LINE__);
    focusPage(first);
    splitAction->trigger();
    if (!splitPicker || !splitPicker->isVisible() ||
        splitPicker->findChildren<QAbstractButton *>().size() != 6)
        return uiCheckFailed(__LINE__);
    auto *h2Card = splitPicker->findChild<QAbstractButton *>("splitPreset_h2");
    if (!h2Card)
        return uiCheckFailed(__LINE__);
    h2Card->click();
    auto group = first->group();
    auto h2Empties = collectEmptyPanes(group);
    if (!group || group->orientation() != Qt::Horizontal || h2Empties.size() != 1 ||
        splitAction->text() != "분할 해제" || !ui.tabs->shouldDeferSwitch(tabIndexForPage(second)))
        return uiCheckFailed(__LINE__);
    {
        auto *ep = h2Empties.first();
        auto *epTitle = ep->findChild<QLabel *>("emptyPaneTitle");
        auto *epHint = ep->findChild<QLabel *>("emptyPaneHint");
        auto *epBtn = ep->findChild<QPushButton *>("connectEmptyPane");
        if (!epTitle || epTitle->text() != "빈 패널" || !epHint ||
            epHint->text() != "세션 탭을 끌어넣거나, 새 세션을 접속해주세요." || !epBtn ||
            epBtn->text() != "새 세션")
            return uiCheckFailed(__LINE__);
    }
    ui.tabs->moveTabToSlot(tabIndexForPage(second), h2Empties.first());
    QCoreApplication::sendPostedEvents(nullptr, QEvent::DeferredDelete);
    activateWindow();
    qApp->processEvents();
    settleActivation(*this);
    focusPage(first);
    if (!group || group != second->group() || group->orientation() != Qt::Horizontal ||
        !collectEmptyPanes(group).isEmpty() || !first->isVisible() || !second->isVisible() ||
        current() != first || !first->heading->text().contains("[test-a:22]") ||
        !second->heading->isVisible() || ui.files->currentWidget() != first->files)
        return uiCheckFailed(__LINE__);
    qApp->processEvents();
    group->setSizes({3 * group->width() / 5, 2 * group->width() / 5});
    const auto ratio = group->sizes();
    if (ratio[0] <= ratio[1])
        return uiCheckFailed(__LINE__);
    Panel transfer;
    transfer.revision = 10;
    transfer.path = rs("/demo/a");
    transfer.transfer = transfer.busy = true;
    first->files->displayPanel(transfer);
    QDialog preview;
    preview.setResult(QDialog::Accepted);
    first->term->previewDialog = &preview;
    const QPointF click(20, 20);
    for (auto type : {QEvent::MouseButtonPress, QEvent::MouseButtonRelease}) {
        QMouseEvent event(type, click, second->term->mapToGlobal(click), Qt::LeftButton,
                          type == QEvent::MouseButtonPress ? Qt::LeftButton : Qt::NoButton,
                          Qt::NoModifier);
        QApplication::sendEvent(second->term, &event);
    }
    first->term->previewDialog = nullptr;
    if (current() != second || !second->term->hasFocus() || first->term->hasFocus() ||
        !second->term->inputTarget || first->term->inputTarget ||
        preview.result() != QDialog::Rejected || !status->toolTip().startsWith(second->address()) ||
        ui.files->currentWidget() != second->files || !first->files->transferring ||
        !ui.tabs->tabText(tabIndexForPage(first)).endsWith(" ↕") || group->sizes() != ratio) {
        qWarning() << "Split selection, active window, focus, input, preview, sizes:"
                   << (current() == second) << isActiveWindow() << second->term->hasFocus()
                   << second->term->inputTarget << preview.result() << group->sizes() << ratio;
        return uiCheckFailed(__LINE__);
    }
    first->heading->setFocus();
    if (current() != first || !first->term->hasFocus() || ui.files->currentWidget() != first->files ||
        first->files->findChild<QLineEdit *>("remotePath")->text() != "/demo/a")
        return uiCheckFailed(__LINE__);
    first->files->reset();
    const auto leftFrames = first->term->requests, rightFrames = second->term->requests;
    first->term->dirty();
    first->term->dirty();
    second->term->dirty();
    frameTimer.stop();
    frames.next = 0;
    dispatchFrames();
    if (first->term->requests != leftFrames + 1 || second->term->requests != rightFrames + 1 ||
        frames.dirty || splitAction->text() != "분할 해제")
        return uiCheckFailed(__LINE__);
    focusPage(second);
    // Triggering toolbar Unsplit button dissolves split and reverts button text to "창 분할".
    splitAction->trigger();
    if (current() != second || first->group() || second->group() || !second->heading->isHidden() ||
        first->isVisible() || !second->isVisible() || splitAction->text() != "창 분할")
        return uiCheckFailed(__LINE__);
    const auto hiddenFrames = first->term->requests;
    first->term->dirty();
    second->term->dirty();
    frameTimer.stop();
    frames.next = 0;
    dispatchFrames();
    if (first->term->requests != hiddenFrames || second->term->requests != rightFrames + 2)
        return uiCheckFailed(__LINE__);
    // An idle screen update uses the available frame slot without a zero-timer tick.
    frames.next = 0;
    const auto idleFrames = second->term->requests;
    second->core->append_notice(second->core->state().id, rs("idle screen update"));
    sync();
    if (frameTimer.isActive() || second->term->requests != idleFrames + 1 || frames.dirty)
        return uiCheckFailed(__LINE__);
    auto third = new Page(desk.root, first->host, first->port, config);
    adopt(third);
    splitPage(second, first, Qt::Vertical);
    splitPage(first, third, Qt::Vertical);
    if (!second->group() || second->group()->orientation() != Qt::Vertical ||
        !third->group() || third->group() != first->group() || third->group()->count() != 3 ||
        splitAction->text() != "분할 해제")
        return uiCheckFailed(__LINE__);
    third->term->setFocus();
    if (current() != third || ui.files->currentWidget() != third->files ||
        first->heading->text() == third->heading->text())
        return uiCheckFailed(__LINE__);
    third->core->stop(third->term->id);
    sync();
    if (!third->footer->isVisible() || first->footer->isVisible())
        return uiCheckFailed(__LINE__);
    QKeyEvent closeThird(QEvent::KeyPress, Qt::Key_Return, Qt::NoModifier);
    QApplication::sendEvent(third->term, &closeThird);
    QCoreApplication::sendPostedEvents(this, QEvent::MetaCall);
    if (pages.size() != 2 || !first->group() || first->group()->count() != 2)
        return uiCheckFailed(__LINE__);
    // Verify nested 2x2 grid, safe recovery capture, closing empty pane, and returning to 2-pane split.
    {
        applySplitPreset(SplitPreset::Grid2x2);
        auto *gridGroup = currentSplitGroup();
        auto gridEmpties = collectEmptyPanes(gridGroup);
        if (!gridGroup || detectSplitPreset(gridGroup) != SplitPreset::Grid2x2 ||
            first->group() != gridGroup || second->group() != gridGroup || gridEmpties.size() != 2 ||
            splitAction->text() != "분할 해제")
            return uiCheckFailed(__LINE__);
        const auto snapshot = desk.capture();
        if (snapshot.isEmpty())
            return uiCheckFailed(__LINE__);
        removeEmptyPane(gridEmpties.first());
        QCoreApplication::sendPostedEvents(nullptr, QEvent::DeferredDelete);
        if (collectEmptyPanes(currentSplitGroup()).size() != 1)
            return uiCheckFailed(__LINE__);

        applySplitPreset(SplitPreset::Vertical2);
        if (!first->group() || first->group() != second->group() ||
            first->group()->orientation() != Qt::Vertical)
            return uiCheckFailed(__LINE__);
    }
    focusPage(second);
    const bool testGL = qEnvironmentVariableIntValue("RP_TEST_GL") == 1;
    auto checkDevice = [term] {
        auto surface = term->findChild<QOpenGLWidget *>();
        if (!surface)
            return uiCheckFailed(__LINE__);
        QEventLoop loop;
        QObject::connect(surface, &QOpenGLWidget::frameSwapped, &loop, &QEventLoop::quit);
        QTimer::singleShot(2500, &loop, &QEventLoop::quit);
        surface->update();
        loop.exec();
        std::fprintf(stderr, "Renderer %s / %s\n", qPrintable(term->renderer),
                     qPrintable(term->gpuDevice()));
        return term->renderer.startsWith("OpenGL (") && !term->gpuDevice().isEmpty() &&
               term->gpuDevice() != "확인 중";
    };
    if (testGL) {
        term->apply(gpuConfig);
        if (!checkDevice())
            return uiCheckFailed(__LINE__);
    }
    auto address = second->core.operator->();
    auto position = ui.tabs->mapToGlobal(QPoint(25, 50));
    ui.tabs->preview(tabIndexForPage(second), true);
    if (second->isVisible() || second->files->isVisible())
        return uiCheckFailed(__LINE__);
    ui.tabs->preview(tabIndexForPage(second), false);
    if (!second->isVisible() || !second->files->isVisible())
        return uiCheckFailed(__LINE__);
    QPointer<Window> detached = detach(1, position);
    if (!detached || detached == this || current() != first || detached->current() != second ||
        first->group() || second->group() || !first->heading->isHidden() ||
        detached->hasHomeTab() || detached->homeOffset() != 0 ||
        !detached->ui.tabs->tabText(0).startsWith("[192.0.2.1:2222] · ") ||
        detached->ui.tabs->tabData(0).value<QColor>() != category || !detached->floating ||
        detached->ui.left->isVisible() || detached->ui.tools->isVisible() ||
        detached->statusBar()->isVisible() || !detached->ui.dock->isVisible() ||
        detached->current()->core.operator->() != address ||
        detached->ui.files->currentWidget() != second->files ||
        ui.files->currentWidget() != first->files) {
        return uiCheckFailed(__LINE__);
    }
    menuAction(secondMenu, "탭 색상 지정")->menu()->actions().last()->trigger();
    if (second->tabColor != category)
        return uiCheckFailed(__LINE__);
    if (testGL && !checkDevice())
        return uiCheckFailed(__LINE__);
    if (QGuiApplication::platformName() == "offscreen") {
        if (!selectLanguage("en"))
            return uiCheckFailed(__LINE__);
        detached->sync();
        if (detached->ui.dock->text() != "Dock" || !selectLanguage("ko"))
            return uiCheckFailed(__LINE__);
        detached->sync();
        if (detached->ui.dock->text() != "원래 창으로")
            return uiCheckFailed(__LINE__);
        detached->previewTab(0, true);
        if (detached->isVisible())
            return uiCheckFailed(__LINE__);
        detached->previewTab(0, false);
        QCoreApplication::sendPostedEvents(detached, QEvent::MetaCall);
        if (!detached->isVisible() || !second->isVisible())
            return uiCheckFailed(__LINE__);
        auto bar = detached->ui.tabs;
        const auto from = bar->tabRect(0).center();
#if QT_VERSION >= QT_VERSION_CHECK(6, 12, 0)
        const QPointF to = ui.tabs->tabRect(0).center();
#else
        const QPoint to = ui.tabs->tabRect(0).center();
#endif
        bool previewed = false;
        auto show = bar->preview;
        bar->preview = [&, bar, to](int index, bool active) {
            show(index, active);
            if (!active)
                return;
            previewed = bar->dragging && !second->isVisible() && !detached->isVisible();
            auto drag = bar->findChild<QDrag *>();
            if (drag) {
                auto data = drag->mimeData();
                QDragEnterEvent enter(to, Qt::MoveAction, data, Qt::LeftButton, Qt::NoModifier);
                QApplication::sendEvent(ui.tabs, &enter);
                QDropEvent drop(to, Qt::MoveAction, data, Qt::LeftButton, Qt::NoModifier);
                QApplication::sendEvent(ui.tabs, &drop);
                previewed &= drop.isAccepted() && !drag->pixmap().isNull() && !data->hasText();
            } else
                previewed = false;
        };
        QMouseEvent press(QEvent::MouseButtonPress, from, bar->mapToGlobal(from), Qt::LeftButton,
                          Qt::LeftButton, Qt::NoModifier);
        auto moved = from + QPoint(0, bar->height() + 50);
        QMouseEvent motion(QEvent::MouseMove, moved, bar->mapToGlobal(moved), Qt::NoButton,
                           Qt::LeftButton, Qt::NoModifier);
        QApplication::sendEvent(bar, &press);
        QApplication::sendEvent(bar, &motion);
        bar->preview = show;
        if (!previewed) {
            std::fprintf(stderr, "Tab drag or drop failed\n");
            return uiCheckFailed(__LINE__);
        }
    } else
        detached->ui.tabs->moveTabTo(0, ui.tabs, position);
    if (detached->isVisible() || current() != second || pages.size() != 2 ||
        !ui.tabs->tabText(tabIndexForPage(second)).startsWith("[192.0.2.1:2222] · ") ||
        ui.tabs->tabData(tabIndexForPage(second)).value<QColor>() != category ||
        current()->core.operator->() != address || !second->files->isVisible())
        return uiCheckFailed(__LINE__);
    QCoreApplication::sendPostedEvents(nullptr, QEvent::DeferredDelete);
    if (detached)
        return uiCheckFailed(__LINE__);
    if (testGL && !checkDevice())
        return uiCheckFailed(__LINE__);
    auto before = second->core->state();
    term->simulateFailure();
    if (!term->renderer.startsWith(UiText::tr("CPU (S/W)") + " ·") || !sameTarget(before.id, second->core->state().id)) {
        return uiCheckFailed(__LINE__);
    }
    if (testGL) {
        term->apply(gpuConfig);
        if (!term->gpuDevice().isEmpty())
            return uiCheckFailed(__LINE__);
        auto cpu = gpuConfig;
        cpu["gpu"] = false;
        term->apply(cpu);
        QCoreApplication::sendPostedEvents(nullptr, QEvent::DeferredDelete);
        term->apply(gpuConfig);
        if (!checkDevice() || !sameTarget(before.id, second->core->state().id))
            return uiCheckFailed(__LINE__);
        term->apply(cpu);
    }
    delete take(1);
    QPointer<Window> solo = detach(0, position);
    if (!solo || solo == this || !solo->floating || solo->current() != first ||
        solo->ui.left->isVisible() || !solo->ui.dock->isVisible() ||
        !isVisible() || floating || !hasHomeTab() || !onHomeTab() || !pages.isEmpty() ||
        !ui.left->isVisible() || !ui.tools->isVisible() || !statusBar()->isVisible())
        return uiCheckFailed(__LINE__);
    if (solo->detach(0, position + QPoint(24, 24)) != solo || !solo->floating ||
        solo->current() != first)
        return uiCheckFailed(__LINE__);
    solo->ui.dock->click();
    QCoreApplication::sendPostedEvents(nullptr, QEvent::DeferredDelete);
    if (solo || floating || !ui.left->isVisible() || current() != first || !ui.tools->isVisible())
        return uiCheckFailed(__LINE__);
    for (QString folder : {QString("/한글/"), QString("/")}) {
        bool uploadChecked = false;
        dialogs.inspect = [&](QDialog *d) {
            QStringList fields, labels;
            for (auto label : d->findChildren<QLabel *>()) {
                if (label->textFormat() == Qt::PlainText)
                    fields.append(label->text());
                else
                    labels.append(label->text());
            }
            auto box = d->findChild<QDialogButtonBox *>();
            if (box) {
                for (auto button : box->buttons())
                    if (auto b = qobject_cast<QPushButton *>(button); b && b->isDefault())
                        uploadChecked =
                            box->buttonRole(b) == QDialogButtonBox::RejectRole &&
                            fields.size() == 4 && fields.contains("[test-a:22]") &&
                            fields.contains("report 1.txt") &&
                            fields.contains(QDir::toNativeSeparators(
                                QFileInfo("/local/report 1.txt").absolutePath())) &&
                            fields.contains(folder + "report 1.txt") &&
                            labels.contains("이 원격 서버로 파일을 전송하시겠습니까?") &&
                            labels.contains("파일명") && labels.contains("로컬 폴더") &&
                            labels.contains("수신 서버") && labels.contains("파일 경로");
            }
            d->reject();
        };
        if (confirmUpload(this, "/local/report 1.txt", "[test-a:22]", folder) || !uploadChecked)
            return uiCheckFailed(__LINE__);
    }
    if (logPath("sample") != "sample.log" || logPath("demo.LOG") != "demo.LOG" ||
        !logPath({}).isEmpty()) {
        return uiCheckFailed(__LINE__);
    }
    Panel panel;
    panel.message = rs("서버가 SFTP 요청을 거절했습니다");
    first->files->displayPanel(panel);
    int retries = 0;
    for (auto button : first->files->findChildren<QToolButton *>()) {
        if (button->isEnabled() && button->toolTip() == "다시 연결")
            ++retries;
        if (button->isEnabled() && button->text() == "보내기")
            return uiCheckFailed(__LINE__);
    }
    if (retries != 1)
        return uiCheckFailed(__LINE__);
    panel.revision = 1;
    panel.path = rs("/home/demo");
    Entry entry;
    entry.name = rs("start.sh");
    entry.regular = true;
    entry.executable = false;
    panel.entries.push_back(std::move(entry));
    first->files->displayPanel(panel);
    if (!fileToolsMatch(first->files, {"홈", "상위", "새로고침", "보내기", "받기"}))
        return uiCheckFailed(__LINE__);
    auto pathEdit = first->files->findChild<QLineEdit *>("remotePath");
    auto tree = first->files->findChild<QTreeWidget *>("remote");
    auto actions = first->files->findChild<QToolBar *>("fileActions");
    auto layout = first->files->layout();
    layout->activate();
    auto title = first->files->findChild<QLabel *>("location");
    if (!title || title->wordWrap() || title->text().contains('\n') ||
        !title->text().endsWith("SFTP 연결됨") || !actions || title->y() != 0 ||
        title->height() != actions->y())
        return uiCheckFailed(__LINE__);
    if (!pathEdit || !tree || !actions || pathEdit->text() != "/home/demo" ||
        pathEdit->placeholderText() != "원격 폴더" || !pathEdit->isEnabled() ||
        layout->indexOf(actions) >= layout->indexOf(pathEdit) ||
        layout->indexOf(pathEdit) >= layout->indexOf(tree) || tree->font().pointSize() != 9 ||
        tree->font().family() != "RP Sans" ||
        tree->iconSize().height() != tree->fontMetrics().height() || tree->topLevelItemCount() != 1)
        return uiCheckFailed(__LINE__);
    panel.stale = true;
    first->files->displayPanel(panel);
    if (tree->isEnabled() || tree->topLevelItemCount() != 1 || !pathEdit->isEnabled() ||
        !actions->actions().at(2)->isEnabled() || actions->actions().at(3)->isEnabled())
        return uiCheckFailed(__LINE__);
    panel.stale = false;
    first->files->displayPanel(panel);
    if (!tree->isEnabled())
        return uiCheckFailed(__LINE__);
    if (QGuiApplication::platformName() == "offscreen") {
        bool shown = false;
        QTimer::singleShot(0, tree, [&] {
            if (auto menu = qobject_cast<QMenu *>(QApplication::activePopupWidget())) {
                const auto choices = menu->actions();
                shown = choices.size() == 3 && choices.at(0)->text() == "삭제" &&
                        choices.at(1)->text() == "이름 변경" && choices.at(2)->text() == "다운로드" &&
                        choices.at(2)->isEnabled();
                menu->close();
            }
        });
        tree->customContextMenuRequested(tree->visualItemRect(tree->topLevelItem(0)).center());
        if (!shown)
            return uiCheckFailed(__LINE__);
    }
    if (tree->contextMenuPolicy() != Qt::CustomContextMenu)
        return uiCheckFailed(__LINE__);
    if (tree->topLevelItem(0)->icon(0).cacheKey() != fileIcon(FileKind::Script).cacheKey() ||
        fileKind("a.SH", false, true, true) != FileKind::Script ||
        fileKind("a.sh", true, false, true) != FileKind::Folder ||
        fileKind("a.sh", false, false, false) != FileKind::Unknown)
        return uiCheckFailed(__LINE__);
    if (fileKind("d", true, false, false) != FileKind::Folder ||
        fileKind("a.TXT", false, true, false) != FileKind::Document ||
        fileKind("tool", false, true, true) != FileKind::Executable ||
        fileKind("a.py", false, true, false) == FileKind::Script ||
        fileKind("?", false, true, false) != FileKind::Unknown)
        return uiCheckFailed(__LINE__);
    const auto paper = fileIcon(FileKind::Unknown).pixmap(QSize(16, 16), 2.0).toImage();
    if (!paper.pixelColor(8, 16).alpha() || paper.pixelColor(31, 16).alpha())
        return uiCheckFailed(__LINE__);
    pathEdit->setText("../한글 폴더");
    panel.busy = true;
    first->files->displayPanel(panel);
    panel.busy = false;
    ++panel.revision;
    first->files->displayPanel(panel);
    if (pathEdit->text() != "../한글 폴더" || tree->isEnabled() ||
        actions->actions().last()->isEnabled() || !actions->actions().at(2)->isEnabled())
        return uiCheckFailed(__LINE__);
    pathEdit->setFocus();
    QKeyEvent revert(QEvent::KeyPress, Qt::Key_Escape, Qt::NoModifier);
    QApplication::sendEvent(pathEdit, &revert);
    if (pathEdit->text() != "/home/demo" || !tree->isEnabled())
        return uiCheckFailed(__LINE__);
    const QString sampleName = "한글 파일.txt";
    const Token original{15, 2};
    auto file = std::make_shared<FileExport>(original, 4, sampleName);
    const auto folderPath = file->directory();
    if (folderPath.isEmpty() || !file->matches(original, 4, sampleName) ||
        file->matches({16, 2}, 4, sampleName) || file->matches({15, 3}, 4, sampleName) ||
        file->matches(original, 5, sampleName) || file->matches(original, 4, "other.txt"))
        return uiCheckFailed(__LINE__);
    QFile sampleFile(QDir(folderPath).filePath(sampleName));
    if (!sampleFile.open(QIODevice::WriteOnly) || sampleFile.write("sample") != 6)
        return uiCheckFailed(__LINE__);
    sampleFile.close();
    if (!file->url().isEmpty())
        return uiCheckFailed(__LINE__);
    file->prepared = true;
    if (!file->url().isEmpty())
        return uiCheckFailed(__LINE__);
    file->size = 6;
    const auto localUrl = file->url();
    if (!localUrl.isLocalFile() || localUrl.toLocalFile() != sampleFile.fileName())
        return uiCheckFailed(__LINE__);
    {
        FileExportMime exported(std::move(file), localUrl);
        auto accepted = [first](QMimeData *data, Qt::DropAction action) {
#if QT_VERSION >= QT_VERSION_CHECK(6, 12, 0)
            const QPointF at(10, 10);
#else
            const QPoint at(10, 10);
#endif
            QDragEnterEvent enter(at, action, data, Qt::LeftButton, Qt::NoModifier);
            QApplication::sendEvent(first->files, &enter);
            return enter.isAccepted();
        };
        QMimeData external;
        external.setUrls(exported.urls());
        if (!sampleFile.exists() || exported.urls() != QList<QUrl>{localUrl} ||
            accepted(&exported, Qt::CopyAction) || accepted(&external, Qt::MoveAction) ||
            !accepted(&external, Qt::CopyAction))
            return uiCheckFailed(__LINE__);
        bool prompted = false;
        dialogs.inspect = [&](QDialog *dialog) {
            prompted = dialog->windowTitle() == "파일 업로드 확인";
            dialog->reject();
        };
        QDropEvent drop(QPointF(10, 10), Qt::CopyAction, &external, Qt::LeftButton, Qt::NoModifier);
        QApplication::sendEvent(first->files, &drop);
        qApp->processEvents();
        if (!prompted || !drop.isAccepted() || first->files->transferring)
            return uiCheckFailed(__LINE__);
    }
    if (QFileInfo::exists(folderPath))
        return uiCheckFailed(__LINE__);
    // Multi-file & folder SFTP UI regression checks: ExtendedSelection, draggable folders,
    // folder right-click download enabled, multi-item FileExport, and multi-item drop confirm.
    if (tree->selectionMode() != QAbstractItemView::ExtendedSelection)
        return uiCheckFailed(__LINE__);
    {
        Entry dirEntry;
        dirEntry.name = rs("묶음 폴더");
        dirEntry.directory = true;
        dirEntry.regular = false;
        panel.entries.push_back(std::move(dirEntry));
        ++panel.revision;
        first->files->displayPanel(panel);
        if (tree->topLevelItemCount() != 2)
            return uiCheckFailed(__LINE__);
        auto dirItem = tree->topLevelItem(1);
        if (!(dirItem->flags() & Qt::ItemIsDragEnabled))
            return uiCheckFailed(__LINE__);
        if (QGuiApplication::platformName() == "offscreen") {
            bool dirDownloadEnabled = false;
            QTimer::singleShot(0, tree, [&] {
                if (auto menu = qobject_cast<QMenu *>(QApplication::activePopupWidget())) {
                    const auto choices = menu->actions();
                    dirDownloadEnabled = choices.size() == 3 && choices.at(2)->isEnabled();
                    menu->close();
                }
            });
            tree->customContextMenuRequested(tree->visualItemRect(dirItem).center());
            if (!dirDownloadEnabled)
                return uiCheckFailed(__LINE__);
        }
        auto batchExport = std::make_shared<FileExport>(
            original, 4, QStringList{QStringLiteral("proj"), QStringLiteral("note.txt")});
        const QDir expDir(batchExport->directory());
        if (!expDir.mkdir(QStringLiteral("proj")))
            return uiCheckFailed(__LINE__);
        QFile noteFile(expDir.filePath(QStringLiteral("note.txt")));
        if (!noteFile.open(QIODevice::WriteOnly) || noteFile.write("hi") != 2)
            return uiCheckFailed(__LINE__);
        noteFile.close();
        batchExport->prepared = true;
        const auto batchUrls = batchExport->urls();
        if (batchUrls.size() != 2)
            return uiCheckFailed(__LINE__);
        QMimeData multiDrop;
        multiDrop.setUrls(batchUrls);
        QDragEnterEvent multiEnter(QPointF(10, 10), Qt::CopyAction, &multiDrop, Qt::LeftButton,
                                   Qt::NoModifier);
        QApplication::sendEvent(first->files, &multiEnter);
        if (!multiEnter.isAccepted())
            return uiCheckFailed(__LINE__);
        bool batchPrompted = false;
        dialogs.inspect = [&](QDialog *dialog) {
            QStringList texts;
            for (auto label : dialog->findChildren<QLabel *>())
                texts.append(label->text());
            auto preview = dialog->findChild<QPlainTextEdit *>();
            const QString previewText = preview ? preview->toPlainText() : QString();
            batchPrompted = dialog->windowTitle() == "파일 업로드 확인" &&
                            texts.contains("2개 항목 (폴더 1, 파일 1)") &&
                            previewText.contains("-> /home/demo/proj/") &&
                            previewText.contains("-> /home/demo/note.txt");
            dialog->reject();
        };
        QDropEvent multiEvt(QPointF(10, 10), Qt::CopyAction, &multiDrop, Qt::LeftButton,
                            Qt::NoModifier);
        QApplication::sendEvent(first->files, &multiEvt);
        qApp->processEvents();
        if (!batchPrompted || !multiEvt.isAccepted())
            return uiCheckFailed(__LINE__);
        // Multi-folder drop must show each full local source path and final remote destination.
        QTemporaryDir multiA, multiB;
        QFile fA(multiA.filePath("alpha.txt"));
        QFile fB(multiB.filePath("beta.txt"));
        if (!fA.open(QIODevice::WriteOnly) || fA.write("a") != 1 ||
            !fB.open(QIODevice::WriteOnly) || fB.write("b") != 1)
            return uiCheckFailed(__LINE__);
        fA.close();
        fB.close();
        QMimeData multiFolderDrop;
        multiFolderDrop.setUrls(
            {QUrl::fromLocalFile(fA.fileName()), QUrl::fromLocalFile(fB.fileName())});
        bool multiFolderPrompted = false;
        dialogs.inspect = [&](QDialog *dialog) {
            auto preview = dialog->findChild<QPlainTextEdit *>();
            const QString previewText = preview ? preview->toPlainText() : QString();
            multiFolderPrompted =
                previewText.contains(QDir::toNativeSeparators(QFileInfo(fA.fileName()).absoluteFilePath()) +
                                     " -> /home/demo/alpha.txt") &&
                previewText.contains(QDir::toNativeSeparators(QFileInfo(fB.fileName()).absoluteFilePath()) +
                                     " -> /home/demo/beta.txt");
            dialog->reject();
        };
        QDragEnterEvent multiFolderEnter(QPointF(10, 10), Qt::CopyAction, &multiFolderDrop,
                                         Qt::LeftButton, Qt::NoModifier);
        QApplication::sendEvent(first->files, &multiFolderEnter);
        if (!multiFolderEnter.isAccepted())
            return uiCheckFailed(__LINE__);
        QDropEvent multiFolderEvt(QPointF(10, 10), Qt::CopyAction, &multiFolderDrop,
                                  Qt::LeftButton, Qt::NoModifier);
        QApplication::sendEvent(first->files, &multiFolderEvt);
        qApp->processEvents();
        if (!multiFolderPrompted || !multiFolderEvt.isAccepted())
            return uiCheckFailed(__LINE__);
    }
    for (auto button : first->files->findChildren<QToolButton *>()) {
        if (button->text() == "다시 연결" || (button->text() == "보내기" && !button->isEnabled()))
            return uiCheckFailed(__LINE__);
    }
    first->files->reset();
    if (pathEdit->isEnabled() || !pathEdit->text().isEmpty())
        return uiCheckFailed(__LINE__);
    panel.done = 512;
    panel.total = 1024;
    if (percent(panel) != 50) {
        return uiCheckFailed(__LINE__);
    }
    panel.total = panel.done = 0;
    panel.complete = true;
    if (percent(panel) != 100) {
        return uiCheckFailed(__LINE__);
    }
    bool choseLog = false;
    if (QGuiApplication::platformName() == "offscreen") {
        activateWindow();
        qApp->processEvents();
        first->files->bind(first->core->state(), {});
        first->files->displayPanel(panel);
        pathEdit->setText("/draft");
        pathEdit->setFocus();
        if (!pathEdit->hasFocus())
            return uiCheckFailed(__LINE__);
    }
    first->core->stop(first->term->id);
    sync();
    if (QGuiApplication::platformName() == "offscreen") {
        if (!pathEdit->hasFocus() || !pathEdit->isReadOnly() || pathEdit->text() != "/draft")
            return uiCheckFailed(__LINE__);
        for (auto code : {Qt::Key_S, Qt::Key_Return}) {
            QKeyEvent press(QEvent::KeyPress, code, Qt::NoModifier);
            QApplication::sendEvent(QApplication::focusWidget(), &press);
        }
        QCoreApplication::sendPostedEvents(this, QEvent::MetaCall);
        if (current() != first || first->saving)
            return uiCheckFailed(__LINE__);
        first->term->setFocus();
    }
    if (!search->isEnabled())
        return uiCheckFailed(__LINE__);
    bool searched = false;
    dialogs.inspect = [&](QDialog *d) {
        auto input = d->findChild<QLineEdit *>();
        auto job = d->findChild<QFutureWatcherBase *>();
        if (!input || !job || !d->windowTitle().contains(first->address()))
            return;
        connect(job, &QFutureWatcherBase::finished, d, [&, d] {
            for (auto label : d->findChildren<QLabel *>())
                if (label->text() == "일치하는 줄이 없습니다")
                    searched = true;
            d->accept();
        });
        input->setText("한글");
        QKeyEvent enter(QEvent::KeyPress, Qt::Key_Return, Qt::NoModifier);
        QApplication::sendEvent(input, &enter);
    };
    search->trigger();
    if (!searched)
        return uiCheckFailed(__LINE__);
    dialogs.inspect = [&](QDialog *d) {
        auto dialog = qobject_cast<QFileDialog *>(d);
        if (dialog) {
            auto note = dialog->findChild<QLabel *>("logWarning");
            auto type = dialog->findChild<QComboBox *>("fileTypeCombo");
            choseLog = !dialog->windowFlags().testFlag(Qt::FramelessWindowHint) &&
                       dialog->acceptMode() == QFileDialog::AcceptSave &&
                       dialog->defaultSuffix() == "log" &&
                       dialog->labelText(QFileDialog::FileName) == "파일명" && note &&
                       note->isVisible() && type && note->y() > type->geometry().bottom() &&
                       note->text() == "출력 로그에 민감 정보가 포함될 수도 있습니다.";
            dialog->reject();
        }
    };
    QKeyEvent saveKey(QEvent::KeyPress, Qt::Key_S, Qt::NoModifier);
    QApplication::sendEvent(first->term, &saveKey);
    if (!choseLog || first->saving)
        return uiCheckFailed(__LINE__);
    auto command = std::move(first->command);
    int key = 0;
    first->command = [&](int value) { key = value; };
    if (first->footer->isHidden()) {
        return uiCheckFailed(__LINE__);
    }
    for (auto code : {Qt::Key_R, Qt::Key_S, Qt::Key_Return}) {
        QKeyEvent press(QEvent::KeyPress, code, Qt::NoModifier);
        QApplication::sendEvent(first->term, &press);
        if (key != code) {
            return uiCheckFailed(__LINE__);
        }
    }
    first->command = std::move(command);
    auto closeWithEnter = [&](Qt::Key code) {
        QKeyEvent press(QEvent::KeyPress, code, Qt::NoModifier);
        QApplication::sendEvent(current()->term, &press);
        QCoreApplication::sendPostedEvents(this, QEvent::MetaCall);
        return isVisible() && !floating && pages.isEmpty() && ui.tabs->count() == homeOffset() &&
               hasHomeTab() && onHomeTab() && ui.pages->currentIndex() == 0 &&
               ui.files->currentIndex() == 0 && ui.tools->isVisible();
    };
    if (!closeWithEnter(Qt::Key_Return))
        return uiCheckFailed(__LINE__);
    auto single = new Page(desk.root, "test-c", 22, config);
    adopt(single);
    single->core->stop(single->term->id);
    sync();
    auto extra = new Page(desk.root, "test-d", 22, config);
    adopt(extra);
    extra->core->stop(extra->term->id);
    sync();
    QPointer<Window> separate = detach(1, position);
    if (!separate || separate == this)
        return uiCheckFailed(__LINE__);
    QKeyEvent enter(QEvent::KeyPress, Qt::Key_Return, Qt::NoModifier);
    QApplication::sendEvent(extra->term, &enter);
    QCoreApplication::sendPostedEvents(separate, QEvent::MetaCall);
    if ((separate && separate->isVisible()) || current() != single || !isVisible())
        return uiCheckFailed(__LINE__);
    QCoreApplication::sendPostedEvents(nullptr, QEvent::DeferredDelete);
    QPointer<Window> detachedSingle = detach(0, position);
    if (!detachedSingle || detachedSingle == this || !detachedSingle->floating ||
        detachedSingle->current() != single || !isVisible() || floating || !pages.isEmpty() ||
        ui.tabs->count() != homeOffset() || !hasHomeTab() || !onHomeTab() ||
        ui.pages->currentIndex() != 0 || ui.files->currentIndex() != 0 || !ui.tools->isVisible())
        return uiCheckFailed(__LINE__);
    QKeyEvent enterSingle(QEvent::KeyPress, Qt::Key_Enter, Qt::NoModifier);
    QApplication::sendEvent(single->term, &enterSingle);
    QCoreApplication::sendPostedEvents(detachedSingle, QEvent::MetaCall);
    if ((detachedSingle && detachedSingle->isVisible()) || !isVisible() || floating ||
        !onHomeTab() || !pages.isEmpty())
        return uiCheckFailed(__LINE__);
    QCoreApplication::sendPostedEvents(nullptr, QEvent::DeferredDelete);
    if (detachedSingle)
        return uiCheckFailed(__LINE__);
    if (QGuiApplication::platformName() == "offscreen") {
        QTemporaryDir sandbox;
        if (!sandbox.isValid() || config["workspace_mode"].toInt() != 0)
            return uiCheckFailed(__LINE__);
        auto cfg = config;
        cfg["workspace_mode"] = 3;
        cfg["record_history"] = true;
        auto make = [&]() -> Workspace {
            return {sandbox.path(), cfg, open_book(rs(sandbox.path())), desk.languages, desk.accounts,
                    new_ai_hub(rs(sandbox.path())), new_test_update_hub(rs(sandbox.path()))};
        };
        auto yes = [](QDialog *dialog) {
            auto box = qobject_cast<QMessageBox *>(dialog);
            if (box && box->button(QMessageBox::Yes))
                box->button(QMessageBox::Yes)->click();
            else
                dialog->reject();
        };
        for (bool toFloating : {true, false}) {
            auto session = make();
            QPointer<Window> source = new Window(session);
            source->show();
            auto a = new Page(session.root, "alpha.example", 22, cfg);
            auto b = new Page(session.root, "beta.example", 22, cfg);
            a->core->restore_tab(rs(a->host), a->port);
            const auto token = a->core->state().id;
            source->adopt(a);
            source->adopt(b);
            source->adopt(new Page(session.root, "third.example", 22, cfg));
            auto extra = source->detach(2, position);
            auto target = source->detach(1, position);
            target->setFloating(toFloating);
            int questions = 0;
            dialogs.inspect = [&](QDialog *dialog) {
                ++questions;
                dialog->reject();
            };
            source->returnTab(0, target);
            QCoreApplication::sendPostedEvents(nullptr, QEvent::DeferredDelete);
            if (source || questions || session.quitting || session.capture().size() != 2 ||
                target->floating || target->current() != a || target->pages.size() != 2 ||
                !sameTarget(a->core->state().id, token) || extra->origin != target)
                return uiCheckFailed(__LINE__);
            dialogs.inspect = [&](QDialog *dialog) {
                ++questions;
                yes(dialog);
            };
            if (!target->close() || questions != 1 || !session.quitting || extra->isVisible())
                return uiCheckFailed(__LINE__);
            QCoreApplication::sendPostedEvents(nullptr, QEvent::DeferredDelete);
        }
        {
            auto session = make();
            Window main(session);
            main.show();
            auto a = new Page(session.root, "alpha.example", 22, cfg);
            auto b = new Page(session.root, "beta.example", 2222, cfg);
            a->tabColor = QColor("#abbb11");
            main.adopt(a);
            main.adopt(b);
            main.splitPage(b, a, Qt::Vertical);
            auto hidden = new Page(session.root, "private.example", 22, cfg);
            hidden->recoverable = false;
            main.adopt(hidden);
            main.adopt(new Page(session.root, "third.example", 22, cfg));
            auto detached = main.detach(3, position);
            main.focusPage(b);
            main.ui.book->setCurrentIndex(1);
            session.initialize();
            session.finishWrite();
            if (!session.lastSaved || session.written.contains("private.example") || !detached)
                return uiCheckFailed(__LINE__);
            session.checkpoint(false);
            if (session.pending)
                return uiCheckFailed(__LINE__);
            dialogs.inspect = yes;
            if (!main.close() || detached->isVisible() || !session.quitting)
                return uiCheckFailed(__LINE__);
            QCoreApplication::sendPostedEvents(nullptr, QEvent::DeferredDelete);
        }
        {
            auto session = make();
            Window main(session);
            session.config["memory_warning_mib"] = 64;
            session.config["archive_mib"] = 16;
            session.config["history_lines"] = 8192;
            bool warned = false;
            dialogs.inspect = [&](QDialog *dialog) {
                auto box = qobject_cast<QMessageBox *>(dialog);
                warned = box && box->defaultButton() == box->button(QMessageBox::No) &&
                         box->text().contains("64 MiB");
                dialog->reject();
            };
            session.initialize();
            if (!warned || !session.paused || !main.pages.isEmpty())
                return uiCheckFailed(__LINE__);
            dialogs.inspect = yes;
            if (!session.confirmMemory(&main, QSize(5000, 4000)))
                return uiCheckFailed(__LINE__);
        }
        {
            auto session = make();
            Window main(session);
            session.initialize();
            session.finishWrite();
            if (session.opened.size() != 2 || main.pages.size() != 2 ||
                main.ui.book->currentIndex() != 1 || main.current() != main.pages[1] ||
                main.current()->port != 2222 || main.current()->label != "연결 끊김 (복원됨)" ||
                main.pages[0]->tabColor != QColor("#abbb11") || !main.current()->group() ||
                main.current()->group()->orientation() != Qt::Vertical ||
                main.current()->group()->widget(0) != main.current() ||
                main.current()->core->state().phase != Phase::Closed ||
                main.current()->term->phase != Phase::Closed ||
                main.current()->core->state().reached_shell || !main.current()->core->account().empty())
                return uiCheckFailed(__LINE__);
            auto detached = session.opened.last();
            if (!detached->floating || detached->origin != &main ||
                detached->current()->host != "third.example")
                return uiCheckFailed(__LINE__);
            dialogs.inspect = yes;
            if (!detached->close() || session.quitting || !main.isVisible())
                return uiCheckFailed(__LINE__);
            QCoreApplication::sendPostedEvents(nullptr, QEvent::DeferredDelete);
            session.finishWrite();
            if (session.written.contains("third.example"))
                return uiCheckFailed(__LINE__);
        }
        {
            auto session = make();
            Window main(session);
            bool twoChoices = false;
            dialogs.inspect = [&](QDialog *d) {
                auto box = qobject_cast<QMessageBox *>(d);
                twoChoices = box && box->buttons().size() == 2;
                d->reject();
            };
            session.initialize();
            if (!twoChoices || !session.paused || !main.pages.isEmpty() || !session.store)
                return uiCheckFailed(__LINE__);
            auto original = qs((*session.store)->read_workspace());
            session.checkpoint(true);
            if (!original.contains("alpha.example") ||
                original != qs((*session.store)->read_workspace()))
                return uiCheckFailed(__LINE__);
        }
        {
            auto session = make();
            Window main(session);
            dialogs.inspect = [](QDialog *d) {
                for (auto button : d->findChildren<QPushButton *>())
                    if (button->text() == "복구") {
                        button->click();
                        return;
                    }
                d->reject();
            };
            session.initialize();
            session.finishWrite();
            if (session.paused || main.pages.size() != 2 || session.opened.size() != 1)
                return uiCheckFailed(__LINE__);
            session.config["record_history"] = false;
            session.reconfigure(true);
            if (session.store || main.current()->recoverable ||
                QFile::exists(session.root + "/data/recovery/current.json") ||
                QFile::exists(session.root + "/data/recovery/previous.json"))
                return uiCheckFailed(__LINE__);
        }
        if (qEnvironmentVariable("QT_SCALE_FACTOR", "1") == "1") {
            Accounts access(sandbox.path(), 0);
            auto apply = [&](bool create) {
                auto job = access.vault->prepare_master(rs(create ? "" : "synthetic phrase"),
                                                        rs(create ? "synthetic phrase" : ""));
                return job->derive_master() && access.vault->apply_master(std::move(job));
            };
            if (!apply(true) || !access.vault->enable_output_key())
                return uiCheckFailed(__LINE__);
            auto opt = cfg;
            opt["recover_output"] = true;
            {
                Workspace session{sandbox.path(), opt, open_book(rs(sandbox.path())), desk.languages,
                                  access, new_ai_hub(rs(sandbox.path())),
                                  new_test_update_hub(rs(sandbox.path()))};
                Window main(session);
                main.show();
                auto a = new Page(session.root, "same.example", 22, opt);
                auto b = new Page(session.root, "same.example", 22, opt);
                main.adopt(a);
                main.adopt(b);
                main.splitPage(b, a, Qt::Horizontal);
                main.adopt(new Page(session.root, "float.example", 22, opt));
                auto extra = main.detach(2, position);
                main.focusPage(b);
                session.initialize();
                session.finishWrite();
                if (!session.outputs.isActive() || session.outputs.interval() != 60000 ||
                    a->outputId == b->outputId || !session.written.contains(a->outputId.toLatin1()))
                    return uiCheckFailed(__LINE__);
                dialogs.inspect = yes;
                if (!main.close() || extra->isVisible())
                    return uiCheckFailed(__LINE__);
                QCoreApplication::sendPostedEvents(nullptr, QEvent::DeferredDelete);
            }
            access.lock();
            Workspace session{sandbox.path(), opt, open_book(rs(sandbox.path())), desk.languages,
                              access, new_ai_hub(rs(sandbox.path())),
                              new_test_update_hub(rs(sandbox.path()))};
            Window main(session);
            access.accessChanged = [&] {
                session.refreshAccess();
                main.refreshStatus();
            };
            session.initialize();
            session.finishWrite();
            main.refreshStatus();
            auto vaultBtn = main.statusBar()->findChild<QToolButton *>("vaultStatus");
            if (!vaultBtn || vaultBtn->isHidden() || vaultBtn->text() != UiText::tr("Locked · Unlock"))
                return uiCheckFailed(__LINE__);
            auto bar = main.ui.tabs;
            if (session.opened.size() != 2 || !session.written.contains("float.example") ||
                session.capture().size() != 2 || !main.onLockedGroup() || main.current() ||
                bar->tabText(bar->currentIndex()) != "잠긴 탭 (3)" || !bar->isTabVisible(0) ||
                bar->isTabVisible(main.tabIndexForPage(0)) || bar->isTabVisible(main.tabIndexForPage(1)) ||
                session.opened.last()->isVisible() ||
                !main.lockedView->isVisible() || !main.recoveryStatus->text().contains("저장 보류"))
                return uiCheckFailed(__LINE__);
            auto unlockDialog = [](QDialog *d) {
                if (auto input = d->findChild<QLineEdit *>("currentMaster")) {
                    input->setText("synthetic phrase");
                    d->findChild<QDialogButtonBox *>()->button(QDialogButtonBox::Ok)->click();
                } else
                    d->reject();
            };
            dialogs.inspect = unlockDialog;
            main.activateWindow();
            qApp->processEvents();
            main.lockedView->findChild<QPushButton *>("unlockRestored")->click();
            qApp->processEvents();
            settleActivation(main);
            if (!access.vault->unlocked() || !main.current() || main.current() != main.pages[1] ||
                !session.opened.last()->isVisible() || bar->count() != main.homeOffset() + 2 ||
                !main.pages[0]->recovered ||
                !main.pages[0]->recovered->isReadOnly() || !main.current()->recovered ||
                main.current()->term->isVisible() || main.focusWidget() != main.current()->recovered ||
                !main.current()->recovered->hasFocus() ||
                vaultBtn->isHidden() || vaultBtn->text() != UiText::tr("Unlocked · Lock"))
                return uiCheckFailed(__LINE__);
            vaultBtn->click();
            qApp->processEvents();
            if (access.vault->unlocked() || vaultBtn->text() != UiText::tr("Locked · Unlock"))
                return uiCheckFailed(__LINE__);
            dialogs.inspect = unlockDialog;
            vaultBtn->click();
            qApp->processEvents();
            if (!access.vault->unlocked() || vaultBtn->text() != UiText::tr("Unlocked · Lock"))
                return uiCheckFailed(__LINE__);
            auto extra = session.opened.last();
            auto floatLive = new Page(session.root, "float-live.example", 22, opt);
            extra->adopt(floatLive);
            extra->focusPage(extra->pages[0]);
            access.lock();
            qApp->processEvents();
            if (extra->hiddenForLock || !extra->isVisible() || extra->current() != floatLive ||
                extra->ui.tabs->isTabVisible(0) || !extra->ui.tabs->isTabVisible(1) ||
                bar->tabText(bar->currentIndex()) != "잠긴 탭 (3)")
                return uiCheckFailed(__LINE__);
            extra->closeTab(extra->pages.indexOf(floatLive), true);
            if (!extra->hiddenForLock || extra->isVisible() ||
                bar->tabText(bar->currentIndex()) != "잠긴 탭 (3)")
                return uiCheckFailed(__LINE__);
            dialogs.inspect = unlockDialog;
            main.lockedView->findChild<QPushButton *>("unlockRestored")->click();
            if (!access.vault->unlocked() || main.current() != main.pages[1] || !extra->isVisible())
                return uiCheckFailed(__LINE__);
            auto live = new Page(session.root, "active.example", 22, opt);
            main.adopt(live);
            access.lock();
            qApp->processEvents();
            if (main.current() != live || !live->isVisible() ||
                bar->tabText(main.lockedGroupTab()) != "잠긴 탭 (3)" ||
                main.pages[0]->recovered || main.pages[1]->recovered ||
                !session.opened.last()->hiddenForLock || main.pages[0]->start(true))
                return uiCheckFailed(__LINE__);
            session.config["recover_output"] = false;
            session.reconfigure(true, true);
            if (bar->count() != main.homeOffset() + 3 || main.current() != live ||
                !bar->isTabVisible(main.tabIndexForPage(0)) ||
                session.outputs.isActive() || !session.opened.last()->isVisible())
                return uiCheckFailed(__LINE__);
            if (!access.vault->reset_accounts())
                return uiCheckFailed(__LINE__);
            session.config["recover_output"] = true;
            session.reconfigure(true, false);
            if (!apply(true))
                return uiCheckFailed(__LINE__);
            try {
                auto missingKey = access.vault->output_job();
                missingKey->read_output(rs(QStringLiteral("0").repeated(32)), rs("demo.example"), 22);
                return uiCheckFailed(__LINE__);
            } catch (const std::exception &) {
            }
            session.refreshAccess();
            if (!access.vault->unlocked())
                return uiCheckFailed(__LINE__);
            try {
                auto probe = access.vault->output_job();
                if (!qs(probe->read_output(rs(QStringLiteral("0").repeated(32)), rs("demo.example"), 22))
                         .isEmpty())
                    return uiCheckFailed(__LINE__);
            } catch (const std::exception &) {
                return uiCheckFailed(__LINE__);
            }
            session.outputDue = true;
            session.checkpoint(false);
            session.finishWrite();
            if (session.outputFailed)
                return uiCheckFailed(__LINE__);
            // G2-H4: Re-entrant checkpoint(true) during finishWrite() must not drop the final clean snapshot.
            session.written.clear();
            session.checkpoint(false);
            if (!session.pending)
                return uiCheckFailed(__LINE__);
            bool reentrantOk = false;
            QTimer::singleShot(0, &session.changes, [&] { reentrantOk = session.checkpoint(true); });
            session.finishWrite();
            QCoreApplication::processEvents();
            if (!reentrantOk || session.pending ||
                !qs((*session.store)->read_workspace()).contains("\"clean\":true"))
                return uiCheckFailed(__LINE__);
            bool confirmedReset = false;
            dialogs.inspect = [&](QDialog *d) {
                for (auto *button : d->findChildren<QPushButton *>()) {
                    if (button->text() == UiText::tr("Change master password")) {
                        dialogs.inspect = [&](QDialog *masterDialog) {
                            auto *reset = masterDialog->findChild<QPushButton *>("resetMaster");
                            auto *yes = masterDialog->findChild<QPushButton *>("resetYes");
                            if (reset && yes) {
                                reset->click();
                                yes->click();
                                confirmedReset = true;
                            } else {
                                masterDialog->reject();
                            }
                        };
                        button->click();
                        break;
                    }
                }
                d->reject();
            };
            access.manage(&main);
            if (!confirmedReset || access.vault->initialized() || session.ai->status().locked ||
                !vaultBtn->isHidden())
                return uiCheckFailed(__LINE__);
            access.accessChanged = {};
            session.config["workspace_mode"] = 0;
            session.reconfigure(true);
            delete session.opened.last();
            std::puts("PASS grouped locked tabs, split and detached restoration, live tab isolation");
        }
        if (!QGuiApplication::primaryScreen()->availableGeometry().contains(
                visibleRect({90000, 90000, 800, 600})))
            return uiCheckFailed(__LINE__);
        {
            if (modalDialogOpen())
                return uiCheckFailed(__LINE__);
            NativeModalGuard guard;
            if (!modalDialogOpen() || !chooseLocalPath(this, "guard").isEmpty())
                return uiCheckFailed(__LINE__);
        }
        if (modalDialogOpen())
            return uiCheckFailed(__LINE__);
        std::puts("PASS workspace history privacy, normal exit, detached close, crash choices and split "
                  "restoration");
    }
    {
        auto vaultBtn = statusBar()->findChild<QToolButton *>("vaultStatus");
        auto aiBtn = statusBar()->findChild<QToolButton *>("aiStatus");
        auto aiMenuAct = findChild<QAction *>("aiSharingMenu");
        auto mcpMenuAct = findChild<QAction *>("aiMcpMenu");
        if (!vaultBtn || vaultBtn->isVisible() || !aiBtn || aiBtn->isVisible() || !aiMenuAct ||
            !mcpMenuAct)
            return uiCheckFailed(__LINE__);
        const auto offStatus = desk.ai->status();
        const QString endpoint = qs(offStatus.endpoint);
        if (offStatus.enabled)
            return uiCheckFailed(__LINE__);
#ifndef Q_OS_WIN
        if (!endpoint.isEmpty() && QFileInfo::exists(endpoint))
            return uiCheckFailed(__LINE__);
#endif
        const bool savedAiCfg = desk.config["ai_api_enabled"].toBool(false);
        desk.config["ai_api_enabled"] = true;
        if (!desk.ai->set_enabled(true))
            return uiCheckFailed(__LINE__);
        renderStatus();
        const auto onStatus = desk.ai->status();
        QString code = qs(desk.ai->pairing_code());
        if (!onStatus.enabled || !aiBtn->isVisible() || code.isEmpty())
            return uiCheckFailed(__LINE__);
        // H2/M8: independent OR lock state and pairing_code() empty when locked
        desk.ai->set_locked(true);
        if (!desk.ai->status().locked || !desk.ai->pairing_code().empty())
            return uiCheckFailed(__LINE__);
        desk.ai->set_screen_locked(true);
        desk.ai->set_locked(false);
        if (!desk.ai->status().locked || !desk.ai->pairing_code().empty())
            return uiCheckFailed(__LINE__);
        desk.ai->set_screen_locked(false);
        if (desk.ai->status().locked || qs(desk.ai->pairing_code()) != code)
            return uiCheckFailed(__LINE__);
        // M4/H2: manageAiSharing shows pairing_code() and distinct local_pairing_code() when unlocked and clears both when locked
        QString localCode = qs(desk.ai->local_pairing_code());
        if (localCode.isEmpty() || localCode == code)
            return uiCheckFailed(__LINE__);
        bool unlockedDialogOk = false;
        dialogs.inspect = [&](QDialog *d) {
            auto pe = d->findChild<QLineEdit *>("aiPairingCode");
            auto lpe = d->findChild<QLineEdit *>("aiLocalPairingCode");
            auto unlockBtn = d->findChild<QPushButton *>("aiUnlockVault");
            auto mcpBtn = d->findChild<QPushButton *>("aiMcpSetup");
            unlockedDialogOk = pe && pe->text() == code && lpe && lpe->text() == localCode &&
                               lpe->text() != pe->text() && unlockBtn && !unlockBtn->isVisible() &&
                               mcpBtn && mcpBtn->isVisible();
            d->accept();
        };
        manageAiSharing(
            this, *desk.ai, true, [](QWidget *) { return false; }, desk.root, false);
        if (!unlockedDialogOk)
            return uiCheckFailed(__LINE__);
        desk.ai->set_screen_locked(true);
        if (!desk.ai->local_pairing_code().empty())
            return uiCheckFailed(__LINE__);
        bool lockedDialogOk = false;
        bool unlockCallbackHit = false;
        dialogs.inspect = [&](QDialog *d) {
            auto pe = d->findChild<QLineEdit *>("aiPairingCode");
            auto lpe = d->findChild<QLineEdit *>("aiLocalPairingCode");
            auto unlockBtn = d->findChild<QPushButton *>("aiUnlockVault");
            lockedDialogOk = pe && pe->text().isEmpty() && lpe && lpe->text().isEmpty() &&
                             unlockBtn && unlockBtn->isVisible();
            if (unlockBtn)
                unlockBtn->click();
            d->accept();
        };
        manageAiSharing(
            this, *desk.ai, true,
            [&](QWidget *) {
                unlockCallbackHit = true;
                return false;
            },
            desk.root, false);
        if (!lockedDialogOk || !unlockCallbackHit)
            return uiCheckFailed(__LINE__);
        desk.ai->set_screen_locked(false);
        {
            QTemporaryDir lockSandbox;
            if (!lockSandbox.isValid())
                return uiCheckFailed(__LINE__);
            Accounts lockAccess(lockSandbox.path(), 0);
            lockAccess.lockedHook = [&] { desk.ai->set_locked(true); };

            bool enableCalled = false;
            bool confirmationClosed = false;
            dialogs.inspect = [&](QDialog *d) {
                auto *toggle = d->findChild<QPushButton *>("aiToggleServer");
                if (!toggle) {
                    d->reject();
                    return;
                }
                dialogs.inspect = [&](QDialog *nested) {
                    auto *confirm = qobject_cast<QMessageBox *>(nested);
                    lockAccess.lock();
                    confirmationClosed = confirm && confirm->property("aiDialog").toBool() &&
                                         !confirm->isVisible();
                    // Even an accepted return after locking cannot enable the API.
                    nested->done(QMessageBox::Yes);
                };
                toggle->click();
            };
            manageAiSharing(this, *desk.ai, false, {}, {}, false, [&](bool) {
                enableCalled = true;
                return true;
            });
            desk.ai->set_locked(false);
            if (!confirmationClosed || enableCalled)
                return uiCheckFailed(__LINE__);

            const auto path = lockSandbox.filePath("must-not-save.json");
            bool pickerClosed = false;
            dialogs.inspect = [&](QDialog *d) {
                auto *include = d->findChild<QCheckBox *>("aiMcpIncludeCode");
                auto *save = d->findChild<QPushButton *>("aiMcpSaveFile");
                if (!include || !save) {
                    d->reject();
                    return;
                }
                include->setChecked(true);
                dialogs.inspect = [&](QDialog *nested) {
                    auto *picker = qobject_cast<QFileDialog *>(nested);
                    if (picker)
                        picker->selectFile(path);
                    lockAccess.lock();
                    pickerClosed = picker && picker->property("aiDialog").toBool() &&
                                   !picker->isVisible();
                    nested->done(QDialog::Accepted);
                };
                save->click();
            };
            configureMcpJson(this, *desk.ai, desk.root, false);
            desk.ai->set_locked(false);
            if (!pickerClosed || QFileInfo::exists(path))
                return uiCheckFailed(__LINE__);
        }
        {
            // MCP JSON generation, merge preservation, validation, file save & symlink rejection.
            const auto customEntry =
                buildMcpServerEntry(qs(onStatus.endpoint), code, false, "Claude Desktop",
                                    QStringLiteral("/tmp/custom-rp"), true);
            const auto customArgs = customEntry["args"].toArray();
            if (customArgs.size() != 3 || customArgs[0].toString() != "--mcp" ||
                customArgs[1].toString() != "--data-dir" ||
                customEntry["env"].toObject()["RP_AI_CLIENT_NAME"].toString() != "Claude Desktop" ||
                customEntry["env"].toObject()["RP_AI_PAIRING_CODE"].toString() != code)
                return uiCheckFailed(__LINE__);

            QString merged;
            QString mergeErr;
            const QString existingJson =
                QStringLiteral(R"({"theme":"dark","mcpServers":{"other":{"command":"echo"}}})");
            if (!mergeMcpConfigJson(existingJson, QStringLiteral("rusty-plumber"), customEntry,
                                    merged, mergeErr) ||
                !mergeErr.isEmpty())
                return uiCheckFailed(__LINE__);
            const auto parsed = QJsonDocument::fromJson(merged.toUtf8()).object();
            if (parsed["theme"].toString() != "dark" ||
                !parsed["mcpServers"].toObject().contains("other") ||
                parsed["mcpServers"]
                        .toObject()["rusty-plumber"]
                        .toObject()["env"]
                        .toObject()["RP_AI_ENDPOINT"]
                        .toString() != qs(onStatus.endpoint))
                return uiCheckFailed(__LINE__);

            if (mergeMcpConfigJson(QStringLiteral("{bad json"), QStringLiteral("rusty-plumber"),
                                   customEntry, merged, mergeErr) ||
                mergeErr.isEmpty())
                return uiCheckFailed(__LINE__);
            if (mergeMcpConfigJson(QStringLiteral("[]"), QStringLiteral("rusty-plumber"),
                                   customEntry, merged, mergeErr) ||
                mergeErr.isEmpty())
                return uiCheckFailed(__LINE__);
            if (mergeMcpConfigJson(QStringLiteral(R"({"mcpServers":[]})"),
                                   QStringLiteral("rusty-plumber"), customEntry, merged, mergeErr) ||
                mergeErr.isEmpty())
                return uiCheckFailed(__LINE__);
            if (mergeMcpConfigJson(QString(), QStringLiteral("bad key/!"), customEntry, merged,
                                   mergeErr) ||
                mergeErr.isEmpty())
                return uiCheckFailed(__LINE__);

            QTemporaryDir mcpDir;
            const QString mcpFile = mcpDir.filePath(QStringLiteral("mcp.json"));
            QString loadedText;
            if (!saveMcpConfigFile(mcpFile, merged, mergeErr) ||
                !loadMcpConfigFile(mcpFile, loadedText, mergeErr) || loadedText != merged)
                return uiCheckFailed(__LINE__);
#ifndef Q_OS_WIN
            const auto mcpPerms = QFileInfo(mcpFile).permissions();
            if (mcpPerms & (QFileDevice::ReadGroup | QFileDevice::WriteGroup |
                            QFileDevice::ExeGroup | QFileDevice::ReadOther |
                            QFileDevice::WriteOther | QFileDevice::ExeOther))
                return uiCheckFailed(__LINE__);
            const QString mcpLink = mcpDir.filePath(QStringLiteral("mcp-link.json"));
            if (!QFile::link(mcpFile, mcpLink) ||
                saveMcpConfigFile(mcpLink, merged, mergeErr) ||
                loadMcpConfigFile(mcpLink, loadedText, mergeErr))
                return uiCheckFailed(__LINE__);
#endif
            bool mcpDialogOk = false;
            dialogs.inspect = [&](QDialog *d) {
                auto gen = d->findChild<QPlainTextEdit *>("aiMcpGenerated");
                auto inc = d->findChild<QCheckBox *>("aiMcpIncludeCode");
                auto dest = d->findChild<QComboBox *>("aiMcpDestination");
                auto input = d->findChild<QPlainTextEdit *>("aiMcpInput");
                auto useExampleBtn = d->findChild<QPushButton *>("aiMcpUseExample");
                auto applyBtn = d->findChild<QPushButton *>("aiMcpApply");
                auto saveBtn = d->findChild<QPushButton *>("aiMcpSaveFile");
                auto loadBtn = d->findChild<QPushButton *>("aiMcpLoadFile");
                auto exampleHdr = d->findChild<QLabel *>("aiMcpExampleHeader");
                auto appliedHdr = d->findChild<QLabel *>("aiMcpAppliedHeader");
                const bool removedButtonsGone =
                    !d->findChild<QPushButton *>("aiMcpUnapply") &&
                    !d->findChild<QPushButton *>("aiMcpCopyApplied");
                if (gen && inc && dest && input && useExampleBtn && applyBtn && saveBtn &&
                    loadBtn && exampleHdr && appliedHdr && removedButtonsGone) {
                    auto parseEnv = [](const QPlainTextEdit *edit) {
                        return QJsonDocument::fromJson(edit->toPlainText().toUtf8())
                            .object()["mcpServers"]
                            .toObject()["rusty-plumber"]
                            .toObject()["env"]
                            .toObject();
                    };
                    const bool defaultUnchecked = !inc->isChecked();
                    const bool headersInitialOk =
                        exampleHdr->text() == QStringLiteral("JSON 예시 생성") &&
                        appliedHdr->text() == QStringLiteral("MCP JSON 설정 (미적용)") &&
                        useExampleBtn->text() == QStringLiteral("예시 JSON 적용") &&
                        applyBtn->text() == QStringLiteral("적용") &&
                        saveBtn->text() == QStringLiteral("저장") &&
                        loadBtn->text() == QStringLiteral("불러오기");
                    const bool hasPlaceholder =
                        parseEnv(gen)["RP_AI_PAIRING_CODE"].toString() ==
                        QStringLiteral("<PASTE_PAIRING_CODE>");
                    inc->setChecked(true);
                    const auto activeEnv = parseEnv(gen);
                    const bool hasActiveCode =
                        activeEnv["RP_AI_PAIRING_CODE"].toString() == code &&
                        activeEnv["RP_AI_ENDPOINT"].toString() == qs(onStatus.endpoint);
                    dest->setCurrentIndex(1);
                    const auto localEnv = parseEnv(gen);
                    const bool hasLocalCode =
                        localEnv["RP_AI_PAIRING_CODE"].toString() == localCode &&
                        localEnv["RP_AI_DESTINATION"].toString() == QStringLiteral("local");
                    useExampleBtn->click();
                    const bool exampleCopiedOk = input->toPlainText() == gen->toPlainText();
                    input->setPlainText(existingJson);
                    applyBtn->click();
                    const auto mergedObj =
                        QJsonDocument::fromJson(input->toPlainText().toUtf8()).object();
                    const bool appliedOk =
                        mergedObj["theme"].toString() == "dark" &&
                        mergedObj["mcpServers"].toObject().contains("other") &&
                        mergedObj["mcpServers"].toObject().contains("rusty-plumber") &&
                        appliedHdr->text() == QStringLiteral("MCP JSON 설정 (적용 중)") &&
                        applyBtn->text() == QStringLiteral("적용 해제") &&
                        desk.config["ai_mcp_applied"].toBool(false) &&
                        desk.config["ai_mcp_local_destination"].toBool(false);
                    applyBtn->click();
                    const bool unappliedOk =
                        appliedHdr->text() == QStringLiteral("MCP JSON 설정 (미적용)") &&
                        applyBtn->text() == QStringLiteral("적용") &&
                        !desk.config["ai_mcp_applied"].toBool(false);
                    mcpDialogOk = defaultUnchecked && headersInitialOk && hasPlaceholder &&
                                  hasActiveCode && hasLocalCode && exampleCopiedOk &&
                                  appliedOk && unappliedOk;
                }
                d->accept();
            };
            configureMcpJson(this, *desk.ai, desk.root, false, &desk.config,
                             [this] { return persistConfig(); });
            if (!mcpDialogOk)
                return uiCheckFailed(__LINE__);
            // Verify negative profile extraction & save-failure rollback preserve form/config.
            {
                QString outKey;
                bool outLocal = false;
                QString outClient;
                QString outErr;
                if (extractMcpProfileFromJson(
                        QStringLiteral(
                            R"({"mcpServers":{"rusty-plumber":{"env":{"RP_AI_CLIENT_NAME":123}}}})" ),
                        QStringLiteral("rusty-plumber"), false, QString(), outKey, outLocal,
                        outClient, outErr) ||
                    extractMcpProfileFromJson(
                        QStringLiteral(
                            R"({"mcpServers":{"rusty-plumber":{"env":{"RP_AI_DESTINATION":"bad"}}}})" ),
                        QStringLiteral("rusty-plumber"), false, QString(), outKey, outLocal,
                        outClient, outErr) ||
                    extractMcpProfileFromJson(QString(), QStringLiteral("rusty-plumber"), false,
                                              QString(65, QChar('x')), outKey, outLocal,
                                              outClient, outErr))
                    return uiCheckFailed(__LINE__);
                QJsonObject failCfg = desk.config;
                bool rollbackOk = false;
                dialogs.inspect = [&](QDialog *d) {
                    auto keyEdit = d->findChild<QLineEdit *>("aiMcpServerKey");
                    auto input = d->findChild<QPlainTextEdit *>("aiMcpInput");
                    auto applyBtn = d->findChild<QPushButton *>("aiMcpApply");
                    if (keyEdit && input && applyBtn) {
                        input->setPlainText(
                            QStringLiteral(
                                R"({"mcpServers":{"alt-key":{"env":{"RP_AI_DESTINATION":"local"}}}})" ));
                        applyBtn->click();
                        rollbackOk = keyEdit->text() == QStringLiteral("rusty-plumber") &&
                                     !failCfg["ai_mcp_applied"].toBool(false);
                    }
                    d->accept();
                };
                configureMcpJson(this, *desk.ai, desk.root, false, &failCfg,
                                 [] { return false; });
                if (!rollbackOk)
                    return uiCheckFailed(__LINE__);
            }
            // Verify settings.toml never persisted pairing codes.
            const QString savedSettings = qs(load_settings(rs(desk.root)));
            if (savedSettings.contains(code) || savedSettings.contains(localCode))
                return uiCheckFailed(__LINE__);
            // Verify AI sharing UI labels and MCP server start/stop button.
            bool toggleOk = false;
            dialogs.inspect = [&](QDialog *d) {
                const bool noTopCheckbox = !d->findChild<QCheckBox *>("aiApiEnabled");
                auto toggleBtn = d->findChild<QPushButton *>("aiToggleServer");
                auto disconnectBtn = d->findChild<QPushButton *>("aiRevokeAll");
                auto mcpBtn = d->findChild<QPushButton *>("aiMcpSetup");
                auto stateLbl = d->findChild<QLabel *>("aiStateLabel");
                auto countsLbl = d->findChild<QLabel *>("aiCounts");
                if (noTopCheckbox && toggleBtn && toggleBtn->isEnabled() && disconnectBtn &&
                    mcpBtn && stateLbl && countsLbl) {
                    const bool initialUiOk =
                        stateLbl->text() == QStringLiteral("작동 중") &&
                        toggleBtn->text() == QStringLiteral("MCP 서버 중지") &&
                        disconnectBtn->text() == QStringLiteral("모든 연결 끊기") &&
                        disconnectBtn->isEnabled() &&
                        mcpBtn->text() == QStringLiteral("MCP JSON 설정") &&
                        countsLbl->text() ==
                            QStringLiteral("대기: 0 · 승인 대기: 0 · 페어링: 0");
                    toggleBtn->click();
                    const bool turnedOff =
                        !desk.config["ai_api_enabled"].toBool(true) &&
                        !desk.ai->status().enabled &&
                        stateLbl->text() == QStringLiteral("중지") &&
                        toggleBtn->text() == QStringLiteral("MCP 서버 시작") &&
                        !disconnectBtn->isEnabled();
                    dialogs.inspect = [](QDialog *confirm) {
                        if (auto box = qobject_cast<QMessageBox *>(confirm))
                            box->button(QMessageBox::Yes)->click();
                        else
                            confirm->reject();
                    };
                    toggleBtn->click();
                    const bool turnedOn =
                        desk.config["ai_api_enabled"].toBool(false) &&
                        desk.ai->status().enabled &&
                        stateLbl->text() == QStringLiteral("작동 중") &&
                        toggleBtn->text() == QStringLiteral("MCP 서버 중지") &&
                        disconnectBtn->isEnabled();
                    toggleOk = initialUiOk && turnedOff && turnedOn;
                }
                d->accept();
            };
            openAiSharing();
            if (!toggleOk)
                return uiCheckFailed(__LINE__);
            code = qs(desk.ai->pairing_code());
            localCode = qs(desk.ai->local_pairing_code());
            if (code.isEmpty() || localCode.isEmpty() || code == localCode)
                return uiCheckFailed(__LINE__);
            SecretEdit limitCheck;
            limitCheck.setText(QString(SecretEdit::kMaxSecretLength, QChar('a')));
            if (limitCheck.isTooLong())
                return uiCheckFailed(__LINE__);
            limitCheck.setText(QString(SecretEdit::kMaxSecretLength + 1, QChar('a')));
            if (!limitCheck.isTooLong())
                return uiCheckFailed(__LINE__);
        }
        QStringList rawLines;
        for (int i = 1; i <= 520; ++i)
            rawLines << QStringLiteral("line %1").arg(i);
        rawLines << QStringLiteral("\x1b[31mtoken=supersecretvalue123456\x1b[0m");
        const auto sanitized = ai_sanitize_text(rs(rawLines.join('\n')), 500);
        const auto cleanText = qs(sanitized.text);
        if (!sanitized.truncated || sanitized.lines > 500 || !sanitized.sensitive_hint ||
            cleanText.contains(QChar(0x1b)))
            return uiCheckFailed(__LINE__);
#ifndef Q_OS_WIN
        if (qEnvironmentVariable("QT_SCALE_FACTOR", "1") == "1") {
            auto connectUnix = [&](const QString &path) -> int {
                const QByteArray bytes = path.toLocal8Bit();
                if (bytes.size() >= int(sizeof(sockaddr_un::sun_path)))
                    return -1;
                const int fd = ::socket(AF_UNIX, SOCK_STREAM, 0);
                if (fd < 0)
                    return -1;
                timeval tv{};
                tv.tv_sec = 5;
                ::setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &tv, sizeof(tv));
                ::setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &tv, sizeof(tv));
                sockaddr_un addr{};
                addr.sun_family = AF_UNIX;
                std::memcpy(addr.sun_path, bytes.constData(), size_t(bytes.size()));
                if (::connect(fd, reinterpret_cast<sockaddr *>(&addr), sizeof(addr)) != 0) {
                    ::close(fd);
                    return -1;
                }
                return fd;
            };
            auto rpc = [&](int fd, const QJsonObject &req) -> QJsonObject {
                QByteArray out = QJsonDocument(req).toJson(QJsonDocument::Compact);
                out.append('\n');
                qint64 sent = 0;
                while (sent < out.size()) {
                    const ssize_t n = ::write(fd, out.constData() + sent, size_t(out.size() - sent));
                    if (n <= 0)
                        return {};
                    sent += n;
                }
                QByteArray buf;
                char ch = 0;
                while (buf.size() < 262144) {
                    const ssize_t n = ::read(fd, &ch, 1);
                    if (n <= 0)
                        return {};
                    if (ch == '\n')
                        break;
                    buf.append(ch);
                }
                return QJsonDocument::fromJson(buf).object();
            };
            auto waitPending = [&]() -> AiPending {
                QElapsedTimer timer;
                timer.start();
                while (timer.elapsed() < 3000) {
                    const auto p = desk.ai->next_pending();
                    if (!p.request_id.empty())
                        return p;
                    QCoreApplication::processEvents(QEventLoop::AllEvents, 20);
                }
                return {};
            };
            const int fd = connectUnix(endpoint);
            if (fd < 0)
                return uiCheckFailed(__LINE__);
            struct SocketGuard {
                int fd;
                ~SocketGuard() {
                    if (fd >= 0) {
                        ::shutdown(fd, SHUT_RDWR);
                        ::close(fd);
                    }
                }
            } sockGuard{fd};
            struct FutureUnblockGuard {
                int fd;
                bool done = false;
                ~FutureUnblockGuard() {
                    if (!done && fd >= 0)
                        ::shutdown(fd, SHUT_RDWR);
                }
            };
            const auto pairRes = rpc(
                fd, {{"id", 1},
                     {"method", "v1.pair"},
                     {"params", QJsonObject{{"pairing_code", code},
                                            {"client_name", "UI Check"},
                                            {"destination", "external"},
                                            {"destination_detail", "Test Cloud"}}}});
            if (!pairRes["ok"].toBool())
                return uiCheckFailed(__LINE__);
            const QString cid = pairRes["result"]["client_id"].toString();
            const QString ctok = pairRes["result"]["client_token"].toString();
            auto requestSnapshot = [&](int idNum) -> std::future<QJsonObject> {
                return std::async(std::launch::async, [&, idNum] {
                    return rpc(fd,
                               {{"id", idNum},
                                {"method", "v1.request_snapshot"},
                                {"params", QJsonObject{{"client_id", cid},
                                                       {"client_token", ctok},
                                                       {"scope", "recent"},
                                                       {"lines", 20},
                                                       {"purpose", "UI regression"}}}});
                });
            };
            // H3: closing a floating window immediately invalidates active_grants for its session
            QScopedValueRollback<bool> aiPromptGuard(desk.aiPromptOpen, true);
            {
                auto anchorPage = new Page(desk.root, "127.0.0.1", 1, desk.config);
                adopt(anchorPage);
                auto floatPage = new Page(desk.root, "127.0.0.1", 1, desk.config);
                adopt(floatPage);
                const int floatIdx = pages.indexOf(floatPage);
                auto extra = detach(floatIdx, position);
                if (!extra || extra == this)
                    return uiCheckFailed(__LINE__);
                floatPage->core->start(rs("127.0.0.1"), 1, false, {});
                QElapsedTimer waitTok;
                waitTok.start();
                while (waitTok.elapsed() < 3000) {
                    const auto st = floatPage->core->state();
                    if (st.id.session != 0 && st.phase == Phase::Closed)
                        break;
                    QCoreApplication::processEvents(QEventLoop::AllEvents, 20);
                }
                const auto tok = floatPage->core->state().id;
                if (tok.session == 0)
                    return uiCheckFailed(__LINE__);
                auto fut = requestSnapshot(2);
                FutureUnblockGuard unblock{fd};
                const auto req = waitPending();
                if (req.request_id.empty())
                    return uiCheckFailed(__LINE__);
                if (!desk.ai->approve(req.request_id, tok, rs("floating output"), true, false,
                                      false))
                    return uiCheckFailed(__LINE__);
                const auto reqRes = fut.get();
                unblock.done = true;
                if (!reqRes["ok"].toBool() || desk.ai->status().active_grants != 1)
                    return uiCheckFailed(__LINE__);
                dialogs.inspect = [](QDialog *d) {
                    if (auto box = qobject_cast<QMessageBox *>(d))
                        box->button(QMessageBox::Yes)->click();
                    else
                        d->accept();
                };
                extra->close();
                QCoreApplication::sendPostedEvents(nullptr, QEvent::DeferredDelete);
                if (desk.quitting || !desk.ai->status().enabled ||
                    desk.ai->status().active_grants != 0)
                    return uiCheckFailed(__LINE__);
                const int anchorIdx = pages.indexOf(anchorPage);
                if (anchorIdx >= 0)
                    closeTab(anchorIdx, true);
            }
            // M5/M6: consent reset on edit, disable approve on >64KiB or ESC control chars
            {
                auto testPage = new Page(desk.root, "127.0.0.1", 1, desk.config);
                testPage->core->start(rs("127.0.0.1"), 1, false, {});
                QElapsedTimer waitTok;
                waitTok.start();
                while (waitTok.elapsed() < 3000) {
                    const auto st = testPage->core->state();
                    if (st.id.session != 0 && st.phase == Phase::Closed)
                        break;
                    QCoreApplication::processEvents(QEventLoop::AllEvents, 20);
                }
                auto fut = requestSnapshot(3);
                FutureUnblockGuard unblock{fd};
                const auto req = waitPending();
                if (req.request_id.empty()) {
                    delete testPage;
                    return uiCheckFailed(__LINE__);
                }
                bool dialogOk = false;
                dialogs.inspect = [&](QDialog *d) {
                    auto *preview = d->findChild<QPlainTextEdit *>("aiPreviewText");
                    auto *approveBtn = d->findChild<QPushButton *>("aiApprove");
                    auto *denyBtn = d->findChild<QPushButton *>("aiDeny");
                    auto *warn = d->findChild<QLabel *>("aiValidationWarning");
                    auto *hint = d->findChild<QLabel *>("aiApproveHint");
                    const bool noConsentBox = !d->findChild<QCheckBox *>("aiExternalConsent");
                    const bool noScopeRadios = d->findChildren<QRadioButton *>().isEmpty();
                    if (!preview || !approveBtn || !denyBtn || !warn || !hint || !noConsentBox ||
                        !noScopeRadios) {
                        d->reject();
                        return;
                    }
                    // Initial state: countdown active -> approve disabled, label shows remaining time
                    preview->setPlainText(QStringLiteral("safe line"));
                    if (approveBtn->text() != QStringLiteral("승인") || approveBtn->isEnabled() ||
                        !hint->text().contains(QStringLiteral("후 승인 가능"))) {
                        d->reject();
                        return;
                    }
                    // Wait for short test countdown to elapse -> approve enabled
                    QElapsedTimer waitEnable;
                    waitEnable.start();
                    while (!approveBtn->isEnabled() && waitEnable.elapsed() < 1200)
                        QCoreApplication::processEvents(QEventLoop::AllEvents, 20);
                    if (!approveBtn->isEnabled() ||
                        hint->text() != QStringLiteral("60초간 1회 읽기")) {
                        d->reject();
                        return;
                    }
                    // Changing the output scope must restart the (shortened test) cooldown.
                    auto *lines = d->findChild<QSpinBox *>("aiRecentLines");
                    if (!lines) {
                        d->reject();
                        return;
                    }
                    lines->stepUp();
                    preview->setPlainText(QStringLiteral("different safe line"));
                    if (approveBtn->isEnabled() ||
                        !hint->text().contains(QStringLiteral("후 승인 가능"))) {
                        d->reject();
                        return;
                    }
                    waitEnable.restart();
                    while (!approveBtn->isEnabled() && waitEnable.elapsed() < 1200)
                        QCoreApplication::processEvents(QEventLoop::AllEvents, 20);
                    if (!approveBtn->isEnabled()) {
                        d->reject();
                        return;
                    }
                    // M5: control/escape sequence disables approve
                    preview->setPlainText(QStringLiteral("\x1b[31mred\x1b[0m"));
                    if (approveBtn->isEnabled() || !warn->isVisible()) {
                        d->reject();
                        return;
                    }
                    // M5: >64 KiB disables approve
                    preview->setPlainText(QString(70000, QLatin1Char('a')));
                    if (approveBtn->isEnabled() || !warn->isVisible()) {
                        d->reject();
                        return;
                    }
                    dialogOk = true;
                    denyBtn->click();
                };
                reviewAiRequest(this, *desk.ai, req, {testPage}, testPage, {}, 250);
                const auto deniedRes = fut.get();
                unblock.done = true;
                if (dialogOk && !deniedRes["ok"].toBool()) {
                    auto failFuture = requestSnapshot(31);
                    FutureUnblockGuard failUnblock{fd};
                    const auto failReq = waitPending();
                    bool warningOk = false;
                    if (!failReq.request_id.empty()) {
                        desk.ai->invalidate_session(testPage->core->state().id);
                        dialogs.inspect = [&](QDialog *d) {
                            auto *preview = d->findChild<QPlainTextEdit *>("aiPreviewText");
                            auto *approve = d->findChild<QPushButton *>("aiApprove");
                            auto *watch = d->findChild<QTimer *>(QString(), Qt::FindDirectChildrenOnly);
                            if (!preview || !approve || !watch) {
                                d->reject();
                                return;
                            }
                            preview->setPlainText("test output");
                            dialogs.inspect = [&, watch](QDialog *nested) {
                                auto *warning = qobject_cast<QMessageBox *>(nested);
                                warningOk = warning && warning->property("aiDialog").toBool() &&
                                            !watch->isActive();
                                nested->accept();
                            };
                            approve->click();
                        };
                        reviewAiRequest(this, *desk.ai, failReq, {testPage}, testPage, {}, 0);
                    } else {
                        ::shutdown(fd, SHUT_RDWR);
                    }
                    dialogOk = warningOk && !failFuture.get()["ok"].toBool();
                    failUnblock.done = true;
                }
                delete testPage;
                if (!dialogOk || deniedRes["ok"].toBool())
                    return uiCheckFailed(__LINE__);
            }
            // M5: initialTruncated == true must stay truncated == true in v1.read_snapshot
            {
                Token fakeTok{99999, 1};
                auto fut = requestSnapshot(4);
                FutureUnblockGuard unblock{fd};
                const auto req = waitPending();
                if (req.request_id.empty())
                    return uiCheckFailed(__LINE__);
                if (!desk.ai->approve(req.request_id, fakeTok, rs("truncated snapshot"), true, true,
                                      false))
                    return uiCheckFailed(__LINE__);
                const auto reqRes = fut.get();
                unblock.done = true;
                if (!reqRes["ok"].toBool())
                    return uiCheckFailed(__LINE__);
                const auto readRes = rpc(
                    fd,
                    {{"id", 5},
                     {"method", "v1.read_snapshot"},
                     {"params", QJsonObject{{"client_id", cid},
                                            {"client_token", ctok},
                                            {"request_id", reqRes["result"]["request_id"].toString()},
                                            {"grant_token", reqRes["result"]["grant_token"].toString()}}}});
                if (!readRes["ok"].toBool() || !readRes["result"]["truncated"].toBool())
                    return uiCheckFailed(__LINE__);
            }
            // F14: per-tab AI sharing banner, tab title indicator, and direct stop button
            {
                auto pA = new Page(desk.root, "127.0.0.1", 1, desk.config);
                auto pB = new Page(desk.root, "127.0.0.1", 2, desk.config);
                pA->core->start(rs("127.0.0.1"), 1, false, {});
                pB->core->start(rs("127.0.0.1"), 2, false, {});
                QElapsedTimer waitTok;
                waitTok.start();
                while (waitTok.elapsed() < 3000) {
                    const auto sA = pA->core->state();
                    const auto sB = pB->core->state();
                    if (sA.id.session != 0 && sA.phase == Phase::Closed && sB.id.session != 0 &&
                        sB.phase == Phase::Closed)
                        break;
                    QCoreApplication::processEvents(QEventLoop::AllEvents, 20);
                }
                adopt(pA);
                adopt(pB);
                splitPage(pA, pB, Qt::Horizontal);
                if (!pA->group() || pA->group() != pB->group())
                    return uiCheckFailed(__LINE__);
                const auto tokA = pA->core->state().id;
                const auto tokB = pB->core->state().id;
                if (tokA.session == 0 || tokB.session == 0)
                    return uiCheckFailed(__LINE__);
                auto fut = requestSnapshot(6);
                FutureUnblockGuard unblock{fd};
                const auto req = waitPending();
                if (req.request_id.empty())
                    return uiCheckFailed(__LINE__);
                if (!desk.ai->approve(req.request_id, tokA, rs("tab A output"), true, false,
                                      false))
                    return uiCheckFailed(__LINE__);
                const auto reqRes = fut.get();
                unblock.done = true;
                if (!reqRes["ok"].toBool() || desk.ai->active_grants_for_session(tokA) != 1 ||
                    desk.ai->active_grants_for_session(tokB) != 0)
                    return uiCheckFailed(__LINE__);
                sync();
                ui.tabs->setCurrentIndex(tabIndexForPage(pA));
                QCoreApplication::processEvents(QEventLoop::AllEvents, 20);
                auto *stopBtn = pA->findChild<QPushButton *>("aiTabStopButton");
                const int tabA = tabIndexForPage(pA);
                const int tabB = tabIndexForPage(pB);
                if (!stopBtn || !pA->aiBanner->isVisible() || !stopBtn->isVisible() ||
                    pB->aiBanner->isVisible() ||
                    !ui.tabs->tabText(tabA).contains(QStringLiteral("[AI] ")) ||
                    ui.tabs->tabText(tabB).contains(QStringLiteral("[AI] ")))
                    return uiCheckFailed(__LINE__);
                stopBtn->click();
                QCoreApplication::processEvents(QEventLoop::AllEvents, 20);
                if (desk.ai->active_grants_for_session(tokA) != 0 || pA->aiBanner->isVisible() ||
                    ui.tabs->tabText(tabA).contains(QStringLiteral("[AI] ")))
                    return uiCheckFailed(__LINE__);
                dialogs.inspect = [](QDialog *d) {
                    if (auto box = qobject_cast<QMessageBox *>(d))
                        box->button(QMessageBox::Yes)->click();
                    else
                        d->accept();
                };
                if (const int idxB = pages.indexOf(pB); idxB >= 0)
                    closeTab(idxB, true);
                dialogs.inspect = [](QDialog *d) {
                    if (auto box = qobject_cast<QMessageBox *>(d))
                        box->button(QMessageBox::Yes)->click();
                    else
                        d->accept();
                };
                if (const int idxA = pages.indexOf(pA); idxA >= 0)
                    closeTab(idxA, true);
            }
        }
#endif
        desk.ai->revoke_all();
        desk.ai->set_enabled(false);
#ifndef Q_OS_WIN
        // Listener failure -> settings OFF must clear failed state, hide error button, and disallow retry.
        {
            const QString ep = qs(desk.ai->status().endpoint);
            QFile blocker(ep);
            if (!ep.isEmpty() && blocker.open(QIODevice::WriteOnly | QIODevice::Truncate)) {
                blocker.write("block");
                blocker.close();
                desk.config["ai_api_enabled"] = true;
                ++desk.settings;
                sync();
                const auto failedSt = desk.ai->status();
                if (!failedSt.failed || failedSt.enabled || !aiStatus->isVisible()) {
                    QFile::remove(ep);
                    return uiCheckFailed(__LINE__);
                }
                bool retryShownWhenOn = false;
                dialogs.inspect = [&](QDialog *d) {
                    auto retry = d->findChild<QPushButton *>("aiRetry");
                    retryShownWhenOn = retry && retry->isVisible();
                    d->accept();
                };
                manageAiSharing(this, *desk.ai, true);
                if (!retryShownWhenOn) {
                    QFile::remove(ep);
                    return uiCheckFailed(__LINE__);
                }
                // Switch settings OFF while in failed state -> must clear failed and hide status button.
                desk.config["ai_api_enabled"] = false;
                ++desk.settings;
                sync();
                const auto offSt = desk.ai->status();
                if (offSt.failed || offSt.enabled || aiStatus->isVisible()) {
                    QFile::remove(ep);
                    return uiCheckFailed(__LINE__);
                }
                // Remove blocker, verify OFF dialog hides Retry and cannot re-enable listener.
                QFile::remove(ep);
                bool retryHiddenWhenOff = false;
                dialogs.inspect = [&](QDialog *d) {
                    auto retry = d->findChild<QPushButton *>("aiRetry");
                    retryHiddenWhenOff = retry && !retry->isVisible();
                    if (retry)
                        retry->click();
                    d->accept();
                };
                manageAiSharing(this, *desk.ai, false);
                if (!retryHiddenWhenOff || desk.ai->status().enabled)
                    return uiCheckFailed(__LINE__);
            }
        }
#endif
        desk.config["ai_api_enabled"] = savedAiCfg;
        ++desk.settings;
        sync();
        renderStatus();
        if (desk.ai->status().enabled || aiBtn->isVisible())
            return uiCheckFailed(__LINE__);
#ifndef Q_OS_WIN
        if (!endpoint.isEmpty() && QFileInfo::exists(endpoint))
            return uiCheckFailed(__LINE__);
#endif
        std::puts("PASS AI API default-off, status button, sanitize/cap, revoke, cleanup");
    }
    // New SSH connection dialog (1.5x collapsed + >/< SSH key panel + SFTP toggle) & SFTP-disabled FilePanel
    {
        NewSessionDialog ns(this);
        auto host = ns.findChild<QLineEdit *>("newSessionHost");
        auto port = ns.findChild<QSpinBox *>("newSessionPort");
        auto sftp = ns.findChild<QCheckBox *>("newSessionSftp");
        auto toggle = ns.findChild<QToolButton *>("sshKeyToggle");
        auto panel = ns.findChild<QFrame *>("sshKeyPanel");
        auto hint = ns.findChild<QFrame *>("sshKeyHintBox");
        auto keyUser = ns.findChild<QLineEdit *>("newSessionKeyUser");
        auto keyBody = ns.findChild<QPlainTextEdit *>("newSessionKeyBody");
        auto keyPass = ns.findChild<QLineEdit *>("newSessionKeyPass");
        auto saveAcc = ns.findChild<QCheckBox *>("newSessionSaveAccount");
        auto autoLog = ns.findChild<QCheckBox *>("newSessionAutoLogin");
        auto okBtn = ns.findChild<QDialogButtonBox *>()->button(QDialogButtonBox::Ok);
        if (!host || !port || !sftp || !toggle || !panel || !hint || !keyUser || !keyBody ||
            !keyPass || !saveAcc || !autoLog || !okBtn)
            return uiCheckFailed(__LINE__);
        ns.show();
        QApplication::processEvents();
        if (!sftp->isChecked() || toggle->text() != ">" || panel->isVisible() || hint->isVisible() ||
            saveAcc->isChecked() || autoLog->isEnabled() || ns.width() < 400 || ns.height() < 220 ||
            keyUser->placeholderText() != UiText::tr("e.g., user, root") ||
            keyBody->placeholderText() != UiText::tr("Input is hidden.") ||
            !keyPass->placeholderText().isEmpty())
            return uiCheckFailed(__LINE__);
        const int collapsedW = ns.width();
        toggle->click();
        QApplication::processEvents();
        if (toggle->text() != "<" || !panel->isVisible() || !hint->isVisible() ||
            ns.width() <= collapsedW + 250 || okBtn->isEnabled())
            return uiCheckFailed(__LINE__);
        host->setText("192.168.1.209");
        keyUser->setText("root");
        keyBody->setPlainText("-----BEGIN OPENSSH PRIVATE KEY-----\nTEST\n-----END OPENSSH PRIVATE KEY-----");
        keyPass->setText("pass");
        saveAcc->click();
        if (!autoLog->isEnabled() || !okBtn->isEnabled())
            return uiCheckFailed(__LINE__);
        autoLog->click();
        sftp->click();
        DirectKeyAuth auth;
        ns.takeDirectKey(auth);
        if (!auth.active || !auth.remember || !auth.automatic || auth.user != "root" ||
            !auth.key.contains("TEST") || auth.passphrase != "pass" || ns.sftpEnabled())
            return uiCheckFailed(__LINE__);
        auth.clear();
        toggle->click();
        QApplication::processEvents();
        if (toggle->text() != ">" || panel->isVisible() || hint->isVisible() ||
            ns.width() >= collapsedW + 50)
            return uiCheckFailed(__LINE__);
        ns.hide();

        // Verify FilePanel renders disabled state cleanly when Core SFTP is OFF
        auto coreNoSftp = new_core(rs(desk.root));
        coreNoSftp->set_sftp(false);
        FilePanel disabledPanel(*coreNoSftp);
        State online{};
        online.id = Token{1, 1};
        online.phase = Phase::Online;
        disabledPanel.bind(online, "[nosftp.example:22]");
        auto panelMsg = disabledPanel.findChildren<QLabel *>();
        bool foundDisabledMsg = false;
        for (auto *lbl : panelMsg) {
            if (lbl->text() == UiText::tr("SFTP connection is disabled for this session."))
                foundDisabledMsg = true;
        }
        auto *panelEditor = disabledPanel.findChild<QLineEdit *>();
        if (!foundDisabledMsg || !panelEditor || panelEditor->isEnabled())
            return uiCheckFailed(__LINE__);

        {
            QPointer<Page> page(new Page(desk.root, "server.example", 22, desk.config));
            State mismatch{};
            mismatch.id = page->core->state().id;
            mismatch.phase = Phase::HostKey;
            mismatch.detail = rs("HOST KEY CHANGED\nStored: old\nPresented: new");
            bool warningChecked = false;
            dialogs.inspect = [&](QDialog *d) {
                auto accept = d->findChild<QPushButton *>("hostKeyConnectBtn");
                auto reject = d->findChild<QPushButton *>("hostKeyDisconnectBtn");
                auto warning = d->findChild<QLabel *>("hostKeyReplacementWarning");
                warningChecked =
                    d->objectName() == "hostKeyMismatchDialog" && d->windowTitle() == "경고!" &&
                    accept && accept->text() == "접속" && !accept->autoDefault() &&
                    !accept->isDefault() && reject && reject->text() == "연결 해제" &&
                    reject->isDefault() && warning &&
                    warning->text() == "접속을 선택하면 저장된 호스트 키가 새 키로 교체됩니다.";
                delete page.data(); // A tab can be destroyed while its prompt is open.
            };
            page->authenticate(mismatch, desk.accounts);
            if (!warningChecked || page)
                return uiCheckFailed(__LINE__);
        }
        {
            QTemporaryDir sandbox;
            if (!sandbox.isValid())
                return uiCheckFailed(__LINE__);
            Workspace session{sandbox.path(), desk.config, open_book(rs(sandbox.path())),
                              desk.languages, desk.accounts, new_ai_hub(rs(sandbox.path())),
                              new_test_update_hub(rs(sandbox.path()))};
            QJsonArray layout;
            {
                Window original(session);
                auto first = new Page(session.root, "127.0.0.1", 1, session.config, false);
                original.adopt(first);
                QMenu tabMenu;
                original.populateTabMenu(tabMenu, first);
                auto dup = menuAction(tabMenu, UiText::tr("Duplicate tab"));
                if (!dup)
                    return uiCheckFailed(__LINE__);
                dup->trigger();
                if (original.pages.size() != 2 || original.pages.back()->sftpEnabled)
                    return uiCheckFailed(__LINE__);
                original.pages.back()->core->stop(original.pages.back()->core->state().id);
                layout = session.capture();
                const auto tabs = layout.first().toObject()["tabs"].toArray();
                if (tabs.size() != 2 || tabs[1].toObject()["sftp_enabled"].toBool(true))
                    return uiCheckFailed(__LINE__);
            }
            Window restored(session);
            session.restore(layout);
            if (restored.pages.size() != 2 || restored.pages[0]->sftpEnabled ||
                restored.pages[1]->sftpEnabled)
                return uiCheckFailed(__LINE__);
        }

        bool channelCancelled = false;
        QJsonObject cancelledConfig = desk.config;
        cancelledConfig["update_channel"] = "stable";
        const auto beforePreview = cancelledConfig;
        auto previewUpdater = new_test_update_hub(rs(desk.root));
        dialogs.inspect = [&](QDialog *d) {
            auto chan = d->findChild<QComboBox *>("updateChannel");
            auto check = d->findChild<QPushButton *>("checkUpdateNow");
            if (chan && chan->currentData().toString() == "stable" && check && check->isEnabled()) {
                chan->setCurrentIndex(1);
                check->click();
                channelCancelled = !previewUpdater->status().detail.empty();
            }
            d->reject();
        };
        if (configure(this, desk.root, cancelledConfig, {}, {}, {}, &*previewUpdater) ||
            !channelCancelled || cancelledConfig != beforePreview || previewUpdater->status().busy)
            return uiCheckFailed(__LINE__);
        bool channelRestored = false;
        dialogs.inspect = [&](QDialog *d) {
            auto chan = d->findChild<QComboBox *>("updateChannel");
            channelRestored = chan && chan->currentData().toString() == "stable";
            d->reject();
        };
        if (configure(this, desk.root, cancelledConfig, {}, {}, {}, &*previewUpdater) ||
            !channelRestored)
            return uiCheckFailed(__LINE__);

        // Verify Settings -> Version update channel combobox (Stable / Beta) and 3-step interval
        // (Daily / Weekly / Do not check) save cleanly.
        bool channelChecked = false;
        QJsonObject cfgCopy = desk.config;
        dialogs.inspect = [&](QDialog *d) {
            auto chan = d->findChild<QComboBox *>("updateChannel");
            auto interval = d->findChild<QComboBox *>("updateMode");
            if (chan && chan->count() == 2 && chan->itemData(0).toString() == "stable" &&
                chan->itemData(1).toString() == "beta" &&
                chan->itemText(0) == UiText::tr("Stable") &&
                chan->itemText(1) == UiText::tr("Beta") && interval && interval->count() == 3 &&
                interval->itemText(0) == UiText::tr("Daily") &&
                interval->itemData(0).toInt() == 1 &&
                interval->itemText(1) == UiText::tr("Weekly") &&
                interval->itemData(1).toInt() == 2 &&
                interval->itemText(2) == UiText::tr("Do not check", "update") &&
                interval->itemData(2).toInt() == 0) {
                chan->setCurrentIndex(1);
                interval->setCurrentIndex(1);
                channelChecked = true;
                d->accept();
                return;
            }
            d->reject();
        };
        if (!configure(this, desk.root, cfgCopy, {}, {}, {}, &*desk.updater) ||
            !channelChecked || cfgCopy["update_channel"].toString() != "beta" ||
            cfgCopy["update_check_interval"].toInt(-1) != 2 ||
            cfgCopy["update_mode"].toInt(-1) != 1)
            return uiCheckFailed(__LINE__);

        // Verify top-right "Update now" toolbar action is hidden when idle, Tool::Update icon
        // renders cleanly, and update notification + restart dialogs match F8/F10 spec.
        if (!updateAction || updateAction->isVisible() ||
            updateAction->text() != UiText::tr("Update now") || toolIcon(Tool::Update).isNull())
            return uiCheckFailed(__LINE__);
        if (!isTrustedReleaseTagUrl(
                QStringLiteral("https://github.com/cinornu/Rusty-Plumber/releases/tag/v0.1.6")) ||
            isTrustedReleaseTagUrl(
                QStringLiteral("http://github.com/cinornu/Rusty-Plumber/releases/tag/v0.1.6")) ||
            isTrustedReleaseTagUrl(
                QStringLiteral("https://evil.example/cinornu/Rusty-Plumber/releases/tag/v0.1.6")) ||
            isTrustedReleaseTagUrl(QStringLiteral(
                "https://github.com/cinornu/Rusty-Plumber/releases/tag/v0.1.6\nfoo")))
            return uiCheckFailed(__LINE__);
        {
            UpdateStatus winSt;
            winSt.state = 3;
            winSt.current_version = rs("0.1.5");
            winSt.available_version = rs("0.1.6");
            winSt.release_url =
                rs("https://github.com/cinornu/Rusty-Plumber/releases/tag/v0.1.6");
            winSt.notes = rs("- Improved updater\n- Fixed bug");
            winSt.package_size = 12ULL * 1024ULL * 1024ULL;
            winSt.can_self_install = true;
            bool winUiOk = false;
            dialogs.inspect = [&](QDialog *d) {
                auto *notes = d->findChild<QPlainTextEdit *>("updateReleaseNotes");
                auto *nowBtn = d->findChild<QPushButton *>("updateDialogNow");
                auto *laterBtn = d->findChild<QPushButton *>("updateDialogLater");
                auto *skipBtn = d->findChild<QPushButton *>("updateDialogSkip");
                winUiOk = d->windowTitle() == UiText::tr("Update available", "update") && notes &&
                          notes->isReadOnly() && notes->toPlainText().contains("Improved updater") &&
                          nowBtn && nowBtn->text() == UiText::tr("Update now") && laterBtn &&
                          laterBtn->text() == UiText::tr("Later", "update") &&
                          laterBtn->isDefault() && skipBtn &&
                          skipBtn->text() == UiText::tr("Skip this version");
                if (skipBtn)
                    skipBtn->click();
                else
                    d->reject();
            };
            if (showUpdateDialog(this, *desk.updater, winSt, [] { return std::pair{0, 0}; },
                                 false) != UpdateDialogOutcome::SkipVersion ||
                !winUiOk)
                return uiCheckFailed(__LINE__);

            // Even if initial.state == 5, clicking Update now must check live updater status
            // and must not enter restart confirmation when live state != 5.
            UpdateStatus staleStaged = winSt;
            staleStaged.state = 5;
            bool restartOpened = false;
            bool staleHandled = false;
            dialogs.inspect = [&](QDialog *d) {
                if (d->objectName() == "updateRestartDialog") {
                    restartOpened = true;
                    d->reject();
                    return;
                }
                if (d->objectName() == "updateAvailableDialog") {
                    auto *nowBtn = d->findChild<QPushButton *>("updateDialogNow");
                    if (nowBtn && !staleHandled) {
                        staleHandled = true;
                        nowBtn->click();
                        d->reject();
                        return;
                    }
                    d->reject();
                }
            };
            showUpdateDialog(this, *desk.updater, staleStaged, [] { return std::pair{2, 1}; },
                             false);
            if (!staleHandled || restartOpened)
                return uiCheckFailed(__LINE__);

            // Verify downloading UI state (initial.state == 4) enters cancel-labelled mode and
            // handles Later/Cancel click safely.
            UpdateStatus dlSt = winSt;
            dlSt.state = 4;
            bool dlUiOk = false;
            dialogs.inspect = [&](QDialog *d) {
                if (d->objectName() != "updateAvailableDialog") {
                    d->reject();
                    return;
                }
                auto *laterBtn = d->findChild<QPushButton *>("updateDialogLater");
                auto *primaryBtn = d->findChild<QPushButton *>("updateDialogNow");
                auto *skipBtn = d->findChild<QPushButton *>("updateDialogSkip");
                auto *statusLbl = d->findChild<QLabel *>("updateDialogStatus");
                dlUiOk = laterBtn && laterBtn->text() == UiText::tr("Cancel") && primaryBtn &&
                         !primaryBtn->isEnabled() && skipBtn && !skipBtn->isEnabled() &&
                         statusLbl && !statusLbl->text().isEmpty();
                if (laterBtn)
                    laterBtn->click();
                else
                    d->reject();
            };
            if (showUpdateDialog(this, *desk.updater, dlSt, [] { return std::pair{0, 0}; },
                                 false) != UpdateDialogOutcome::Later ||
                !dlUiOk)
                return uiCheckFailed(__LINE__);

            // Verify updateAction visibility predicate for idle, available, downloading, and
            // staged states.
            if (shouldShowUpdateAction(false, 0, true) ||
                !shouldShowUpdateAction(false, 3, true) ||
                !shouldShowUpdateAction(false, 4, true) ||
                !shouldShowUpdateAction(false, 5, true) ||
                shouldShowUpdateAction(false, 5, false) ||
                shouldShowUpdateAction(true, 3, true))
                return uiCheckFailed(__LINE__);

            // Verify promptedUpdateCheck generation suppresses re-prompt only for the same
            // last_check timestamp and allows re-prompting once last_check advances.
            if (shouldAutoPromptUpdate(QStringLiteral("0.1.6"), 100, {},
                                       QStringLiteral("0.1.6"), 100) ||
                !shouldAutoPromptUpdate(QStringLiteral("0.1.6"), 200, {},
                                        QStringLiteral("0.1.6"), 100) ||
                shouldAutoPromptUpdate(QStringLiteral("0.1.6"), 200, QStringLiteral("0.1.6"),
                                       QStringLiteral("0.1.6"), 100))
                return uiCheckFailed(__LINE__);

            // Verify SkipVersion persistence failure leaves config and prompted state untouched,
            // and commits them only after persist succeeds.
            {
                QJsonObject testCfg;
                QString testPromptedVer = QStringLiteral("0.1.5");
                qint64 testPromptedCheck = 42;
                if (tryCommitSkippedVersion(
                        testCfg, QStringLiteral("0.1.6"), 100, testPromptedVer,
                        testPromptedCheck,
                        [](const QJsonObject &) { throw std::runtime_error("disk full"); }))
                    return uiCheckFailed(__LINE__);
                if (testCfg.contains("update_skipped_version") ||
                    testPromptedVer != QStringLiteral("0.1.5") || testPromptedCheck != 42)
                    return uiCheckFailed(__LINE__);
                if (!tryCommitSkippedVersion(testCfg, QStringLiteral("0.1.6"), 100,
                                             testPromptedVer, testPromptedCheck,
                                             [](const QJsonObject &) {}))
                    return uiCheckFailed(__LINE__);
                if (testCfg["update_skipped_version"].toString() != QStringLiteral("0.1.6") ||
                    testPromptedVer != QStringLiteral("0.1.6") || testPromptedCheck != 100)
                    return uiCheckFailed(__LINE__);
            }

            UpdateStatus linuxSt = winSt;
            linuxSt.can_self_install = false;
            bool linuxUiOk = false;
            dialogs.inspect = [&](QDialog *d) {
                auto *dlBtn = d->findChild<QPushButton *>("updateDialogDownload");
                linuxUiOk = dlBtn && dlBtn->text() == UiText::tr("Download", "update");
                if (dlBtn)
                    dlBtn->click();
                else
                    d->reject();
            };
            if (showUpdateDialog(this, *desk.updater, linuxSt, [] { return std::pair{0, 0}; },
                                 false) != UpdateDialogOutcome::OpenedDownload ||
                !linuxUiOk)
                return uiCheckFailed(__LINE__);

            if (confirmUpdateRestart(this, QStringLiteral("0.1.6"), 0, 0) !=
                UpdateRestartChoice::CloseAndUpdate)
                return uiCheckFailed(__LINE__);
            bool restartLabelsOk = false;
            dialogs.inspect = [&](QDialog *d) {
                auto *msg = d->findChild<QLabel *>("updateRestartMessage");
                auto *xfer = d->findChild<QLabel *>("updateActiveTransfers");
                auto *closeNow = d->findChild<QPushButton *>("updateCloseAndRestart");
                auto *onExit = d->findChild<QPushButton *>("updateOnExit");
                auto *cancelBtn = d->findChild<QPushButton *>("updateRestartCancel");
                restartLabelsOk =
                    d->windowTitle() == UiText::tr("Update", "update") && msg &&
                    msg->text() ==
                        UiText::tr("To apply update v%1, the app must restart.\n%2 open "
                                   "session(s) will be closed and unsaved logs will be discarded.")
                            .arg(QStringLiteral("0.1.6"))
                            .arg(2) &&
                    xfer && xfer->text() == UiText::tr("Active file transfers: %1").arg(1) &&
                    closeNow && closeNow->text() == UiText::tr("Close and update") && onExit &&
                    onExit->text() == UiText::tr("Update on exit") && cancelBtn &&
                    cancelBtn->isDefault();
                if (onExit)
                    onExit->click();
                else
                    d->reject();
            };
            if (confirmUpdateRestart(this, QStringLiteral("0.1.6"), 2, 1) !=
                    UpdateRestartChoice::UpdateOnExit ||
                !restartLabelsOk)
                return uiCheckFailed(__LINE__);
        }
        // Restore original config in settings.toml
        store_settings(rs(desk.root),
                       rs(QString::fromUtf8(QJsonDocument(desk.config).toJson(QJsonDocument::Compact))));
        desk.updater->set_channel(
            rs(desk.config["update_channel"].toString(QStringLiteral("stable"))));
        std::puts("PASS NewSessionDialog (1.5x, >/< SSH key panel, SFTP toggle), disabled FilePanel, saved host key warning, SFTP duplicate/restore & updateChannel rollback");
    }
    std::puts(
        "PASS tab wheel, fallback font, clipboard, RP Sans, sign-in modes, licenses, file drag, "
        "split panes, focus, merged "
        "frames, tab addresses, file toolbar, history icons, remote path, file icons, exit summary, "
        "icon, tab menu, ping, IEC units, languages, Rust action, layout, dividers, defaults, timer "
        "(3600/60s), mask, "
        "paste, fallback, mono font, "
        "detach, dock, upload confirmation, progress, log, last tab, closed keys, session search, "
        "renderer "
        "settings");
    return true;
}
