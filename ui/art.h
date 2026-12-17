#pragma once
#include "dialogs.h"
#include "theme.h"

class WelcomeArt final : public QLabel {
    struct Run {
        QRectF area;
        QString text;
        QColor fg, bg;
        bool bold;
        int dots;
    };
    QList<Run> runs;

    void paintEvent(QPaintEvent *event) override {
        if (runs.isEmpty()) {
            QLabel::paintEvent(event);
            return;
        }
        QPainter painter(this);
        painter.setRenderHint(QPainter::Antialiasing);
        QFont normal = font(), bold = normal;
        bold.setBold(true);
        const auto ascent = QFontMetricsF(normal).ascent();
        for (const auto &r : std::as_const(runs)) {
            if (!event->rect().intersects(r.area.toAlignedRect()))
                continue;
            if (r.bg.isValid())
                painter.fillRect(r.area, r.bg);
            if (r.dots < 0) {
                painter.setFont(r.bold ? bold : normal);
                painter.setPen(r.fg);
                painter.drawText(r.area.topLeft() + QPointF(0, ascent), r.text);
                continue;
            }
            painter.setPen(Qt::NoPen);
            painter.setBrush(r.fg);
            const auto dx = r.area.width() / 2, dy = r.area.height() / 4;
            const auto radius = qMin(dx, dy) * 0.44;
            constexpr int bits[] = {1, 8, 2, 16, 4, 32, 64, 128};
            for (int i = 0; i < 8; ++i)
                if (r.dots & bits[i])
                    painter.drawEllipse(r.area.topLeft() +
                                            QPointF((i % 2 + 0.5) * dx, (i / 2 + 0.5) * dy),
                                        radius, radius);
        }
    }

  public:
    void apply(const QString &art, const QString &image = {}) {
        runs.clear();
        clear();
        if (!image.isEmpty()) {
            const auto picture = welcomePixmap(image);
            if (!picture.isNull())
                setPixmap(picture);
            resize(picture.size());
            return;
        }
        if (art.isEmpty()) {
            resize(0, 0);
            return;
        }
        QFont f("D2Coding", 10);
        Theme::smooth(f);
        setFont(f);
        setAlignment(Qt::AlignLeft | Qt::AlignTop);
        const QFontMetricsF metrics(f);
        const qreal cell = metrics.horizontalAdvance('M'), height = metrics.height();
        qreal x = 0, y = 0, width = 0;
        QString plain;
        for (const auto &span : parse_art(art.toStdString())) {
            const QString text = qs(span.text);
            plain += text;
            const auto fg = span.fg == 256 ? Theme::accent : Theme::color(span.fg, false);
            const auto bg = span.bg == 257 ? QColor() : Theme::color(span.bg, false);
            for (qsizetype i = 0; i < text.size();) {
                const auto c = text.at(i++);
                if (c == '\n') {
                    x = 0;
                    y += height;
                    continue;
                }
                if (c == '\t') {
                    x = (qFloor(x / (8 * cell)) + 1) * 8 * cell;
                    continue;
                }
                auto braille = [](QChar ch) { return (ch.unicode() >> 8) == 0x28; };
                const int dots = braille(c) ? c.unicode() & 255 : -1;
                const auto start = i - 1;
                if (dots < 0)
                    while (i < text.size() && text.at(i) != '\n' && text.at(i) != '\t' &&
                           !braille(text.at(i)))
                        ++i;
                auto part = dots < 0 ? text.mid(start, i - start) : QString();
                const auto advance = dots < 0 ? metrics.horizontalAdvance(part) : cell;
                runs.append({QRectF(x, y, advance, height), part, fg, bg, span.bold, dots});
                x += advance;
                width = qMax(width, x);
            }
        }
        setText(plain);
        resize(qCeil(width) + 2, qCeil(y + height));
        update();
    }
};
