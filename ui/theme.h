#pragma once
#include <QtWidgets>

namespace Theme {
inline constexpr QRgb ansi[] = {0x182032, 0xd85656, 0x37ab79, 0xd99b27, 0x528ae1, 0xba6bc9,
                                0x3aa9b8, 0xcad3df, 0x647184, 0xff8182, 0x64d69a, 0xf4cc75,
                                0x8db7ff, 0xe399f4, 0x72daeb, 0xf6f8ff};
inline constexpr QRgb rainbowPalette[2][12] = {
    {0xff7988, 0xff9768, 0xffc66a, 0xf6e86b, 0xc3eb6a, 0x83e990,
     0x68e5ca, 0x69d7ee, 0x7eb7ff, 0xa5a1ff, 0xd38ef4, 0xfa85d1},
    {0xa52d45, 0xa34120, 0x8d520c, 0x746000, 0x536a11, 0x2c6f35,
     0x146e58, 0x12677e, 0x285a97, 0x564ca5, 0x774795, 0x933d78},
};
inline const QColor paper("#f6f8fc"), ink("#121925"), selection("#285699"), caret("#205386"),
    accent("#69dfbf"), star("#ffcf59");
inline QString rainbowTextHtml(const QString &text) {
    QString html;
    int index = 0;
    for (const QChar ch : text) {
        const auto escaped = QString(ch).toHtmlEscaped();
        if (ch.isSpace())
            html += escaped;
        else
            html += QStringLiteral("<span style=\"color:%1;font-weight:600;\">%2</span>")
                        .arg(QColor::fromRgb(rainbowPalette[0][index++ % 12]).name(), escaped);
    }
    return html;
}
inline QColor color(uint n, bool light) {
    if (n > 0xffffff)
        return QColor::fromRgb(n);
    if (n < 16)
        return QColor::fromRgb(ansi[n]);
    if (n < 232) {
        auto c = [](int i) { return i ? 55 + i * 40 : 0; };
        int v = n - 16;
        return QColor(c(v / 36), c(v / 6 % 6), c(v % 6));
    }
    if (n < 256) {
        int v = 8 + (n - 232) * 10;
        return QColor(v, v, v);
    }
    return (n == 257) == light ? paper : ink;
}
inline void smooth(QFont &font) {
#ifdef Q_OS_WIN
    font.setStyleStrategy(QFont::StyleStrategy(QFont::PreferAntialias | QFont::NoSubpixelAntialias));
    font.setHintingPreference(QFont::PreferNoHinting);
#else
    font.setStyleStrategy(QFont::PreferAntialias);
    font.setHintingPreference(QFont::PreferVerticalHinting);
#endif
}
inline QString symbolFallbackFamily() {
    return QStringLiteral("Symbols Nerd Font Mono");
}
inline bool isSelectableMonoFamily(const QString &name) {
    if (name.startsWith(QStringLiteral("Symbols Nerd Font")) ||
        name.contains(QStringLiteral("Propo")))
        return false;
    if (name == QStringLiteral("Yeomil Mono") || name == QStringLiteral("D2Coding") ||
        QFontDatabase::isFixedPitch(name))
        return true;
    return name.contains(QStringLiteral("Nerd Font"));
}
inline QString systemMonoFamily() {
    const auto installed = QFontDatabase::families();
    for (const char *candidate : {"Yeomil Mono", "Cascadia Mono", "Consolas"}) {
        const auto name = QString::fromLatin1(candidate);
        if (installed.contains(name))
            return name;
    }
    return QFontDatabase::systemFont(QFontDatabase::FixedFont).family();
}
inline QString initialMonoFamily() {
    const auto installed = QFontDatabase::families();
    for (const char *candidate : {"Yeomil Mono", "D2Coding"}) {
        const auto name = QString::fromLatin1(candidate);
        if (installed.contains(name))
            return name;
    }
    return systemMonoFamily();
}
inline QFont monoFont(int pointSize, QFont::Weight weight = QFont::Normal) {
    auto f = QFontDatabase::systemFont(QFontDatabase::FixedFont);
    f.setFamily(systemMonoFamily());
    f.setPointSize(pointSize);
    if (weight != QFont::Normal)
        f.setWeight(weight);
    smooth(f);
    return f;
}
} // namespace Theme

class WorkspaceStyle final : public QProxyStyle {
    QPointer<QDialog> moving;
    QPoint offset;

    bool eventFilter(QObject *object, QEvent *event) override {
        auto dialog = qobject_cast<QDialog *>(object);
        if (!dialog)
            return QProxyStyle::eventFilter(object, event);
        if (event->type() == QEvent::MouseButtonPress) {
            auto mouse = static_cast<QMouseEvent *>(event);
            if (mouse->button() == Qt::LeftButton && dragArea(dialog, mouse->position().toPoint())) {
                moving.clear();
                if (!dialog->windowHandle() || !dialog->windowHandle()->startSystemMove()) {
                    moving = dialog;
                    offset = mouse->globalPosition().toPoint() - dialog->frameGeometry().topLeft();
                }
                return true;
            }
        } else if (moving == dialog) {
            if (event->type() == QEvent::MouseMove) {
                auto mouse = static_cast<QMouseEvent *>(event);
                if (mouse->buttons().testFlag(Qt::LeftButton)) {
                    dialog->move(mouse->globalPosition().toPoint() - offset);
                    return true;
                }
                moving.clear();
            } else if (event->type() == QEvent::MouseButtonRelease || event->type() == QEvent::Hide)
                moving.clear();
        }
        return QProxyStyle::eventFilter(object, event);
    }

  public:
    WorkspaceStyle() : QProxyStyle("Fusion") {}
    static bool dragArea(QDialog *dialog, QPoint pos) {
        if (!dialog->windowFlags().testFlag(Qt::FramelessWindowHint) || !dialog->rect().contains(pos) ||
            pos.y() >= 32 || qobject_cast<QFileDialog *>(dialog))
            return false;
        auto child = dialog->childAt(pos);
        auto label = qobject_cast<QLabel *>(child);
        return !child || (label && !(label->textInteractionFlags() & Qt::TextSelectableByMouse) &&
                          !label->openExternalLinks());
    }
    void polish(QWidget *widget) override {
        if (auto dialog = qobject_cast<QDialog *>(widget);
            dialog && !qobject_cast<QFileDialog *>(dialog)) {
            if (auto message = qobject_cast<QMessageBox *>(dialog))
                message->setOption(QMessageBox::Option::DontUseNativeDialog);
            dialog->setWindowFlag(Qt::FramelessWindowHint);
            dialog->installEventFilter(this);
        }
        QProxyStyle::polish(widget);
    }
    void drawPrimitive(PrimitiveElement element, const QStyleOption *option, QPainter *painter,
                       const QWidget *widget = nullptr) const override {
        if (element != PE_IndicatorTabClose)
            return QProxyStyle::drawPrimitive(element, option, painter, widget);
        painter->save();
        const auto center = QRectF(option->rect).center();
        painter->setRenderHint(QPainter::Antialiasing);
        painter->setPen(QPen(option->state & State_MouseOver ? QColor("#ff958c") : QColor("#9dafc2"),
                             1.5, Qt::SolidLine, Qt::RoundCap));
        for (int y : {-3, 3})
            painter->drawLine(center - QPointF(3, y), center + QPointF(3, y));
        painter->restore();
    }
};

inline void applyWorkspaceTheme(QApplication &app) {
    app.setStyle(new WorkspaceStyle);
    const QColor panel("#151f2b"), chrome("#1b2634"), text("#e2eaf2"), muted("#9dafc2");
    QPalette palette = app.style()->standardPalette();
    palette.setColor(QPalette::Window, chrome);
    palette.setColor(QPalette::Base, panel);
    palette.setColor(QPalette::AlternateBase, chrome);
    palette.setColor(QPalette::Button, QColor("#253446"));
    palette.setColor(QPalette::ToolTipBase, panel);
    palette.setColor(QPalette::ToolTipText, text);
    palette.setColor(QPalette::PlaceholderText, muted);
    palette.setColor(QPalette::Highlight, QColor("#27546a"));
    palette.setColor(QPalette::HighlightedText, Qt::white);
    palette.setColor(QPalette::Link, Theme::accent);
    palette.setColor(QPalette::Accent, Theme::accent);
    for (auto role : {QPalette::WindowText, QPalette::ButtonText, QPalette::Text}) {
        palette.setColor(role, text);
        palette.setColor(QPalette::Disabled, role, QColor("#8496a9"));
    }
    app.setPalette(palette);
    QFile sheet(":/workspace.qss");
    if (sheet.open(QIODevice::ReadOnly))
        app.setStyleSheet(QString::fromUtf8(sheet.readAll()));
}

enum class Tool {
    Connect,
    Reconnect,
    Disconnect,
    Save,
    Search,
    History,
    Favorite,
    Split,
    Settings,
    Session,
    Star,
    Home,
    Lock,
    Unlock,
    Up,
    Refresh,
    Upload,
    Download,
    Update
};

inline QHash<Tool, QIcon> &toolIcons() {
    static QHash<Tool, QIcon> cache;
    return cache;
}

inline QIcon toolIcon(Tool tool) {
    auto &cache = toolIcons();
    const auto cached = cache.constFind(tool);
    if (cached != cache.cend())
        return *cached;
    QIcon icon;
    for (auto mode : {QIcon::Normal, QIcon::Disabled}) {
        const bool green = tool == Tool::Refresh || tool == Tool::Upload;
        const bool teal = tool == Tool::Connect || tool == Tool::Unlock || tool == Tool::Update;
        const QColor color = mode == QIcon::Disabled  ? QColor("#8496a9")
                             : tool == Tool::Up       ? QColor("#f6dd7a")
                             : green                  ? QColor("#59dc92")
                             : tool == Tool::Download ? QColor("#65b5ff")
                             : teal                   ? Theme::accent
                             : tool == Tool::Star     ? Theme::star
                                                      : QColor("#d0dcea");
        for (qreal scale : {1.0, 1.25, 1.5, 1.75, 2.0, 3.0}) {
            const int px = qRound(16.0 * scale);
            QPixmap pm(px, px);
            pm.setDevicePixelRatio(scale);
            pm.fill(Qt::transparent);
            QPainter p(&pm);
            p.setRenderHint(QPainter::Antialiasing);
            p.setPen(QPen(color, 1.4, Qt::SolidLine, Qt::RoundCap, Qt::RoundJoin));
            switch (tool) {
            case Tool::Session:
                p.drawRoundedRect(QRectF(0.9, 2, 14.2, 12), 2, 2);
                [[fallthrough]];
            case Tool::Connect:
                p.drawLine(3, 5, 7, 8);
                p.drawLine(7, 8, 3, 11);
                p.drawLine(9, 11, 13, 11);
                break;
            case Tool::Reconnect:
                p.drawArc(2, 2, 11, 11, 30 * 16, 290 * 16);
                p.drawLine(13, 2, 13, 5);
                p.drawLine(13, 5, 10, 5);
                break;
            case Tool::Disconnect:
                p.setBrush(color);
                p.drawRoundedRect(4, 4, 8, 8, 1, 1);
                break;
            case Tool::Save:
                p.drawRect(3, 3, 10, 10);
                p.drawLine(5, 3, 5, 7);
                p.drawLine(5, 7, 11, 7);
                p.drawLine(11, 7, 11, 3);
                p.drawRect(6, 9, 4, 3);
                break;
            case Tool::Search:
                p.drawEllipse(2, 2, 9, 9);
                p.drawLine(10, 10, 14, 14);
                break;
            case Tool::History:
                p.drawEllipse(2, 2, 12, 12);
                p.drawLine(8, 4, 8, 8);
                p.drawLine(8, 8, 11, 10);
                break;
            case Tool::Star:
                p.setBrush(color);
                [[fallthrough]];
            case Tool::Favorite:
                p.drawPolygon(QPolygonF{{8, 1.5},
                                        {10, 5.7},
                                        {14.5, 6.2},
                                        {11, 9.4},
                                        {12, 14},
                                        {8, 11.7},
                                        {4, 14},
                                        {5, 9.4},
                                        {1.5, 6.2},
                                        {6, 5.7}});
                break;
            case Tool::Split:
                p.drawRoundedRect(QRectF(1.5, 2.5, 13, 11), 1.5, 1.5);
                p.drawLine(QPointF(8, 2.5), QPointF(8, 13.5));
                p.drawLine(QPointF(8, 8), QPointF(14.5, 8));
                break;
            case Tool::Settings:
                p.drawLine(3, 4, 13, 4);
                p.drawLine(5, 2, 5, 6);
                p.drawLine(3, 8, 13, 8);
                p.drawLine(10, 6, 10, 10);
                p.drawLine(3, 12, 13, 12);
                p.drawLine(7, 10, 7, 14);
                break;
            case Tool::Home: {
                const bool muted = mode == QIcon::Disabled;
                p.setPen(Qt::NoPen);
                p.setBrush(muted ? color : QColor("#fcfcff"));
                p.drawPolygon(QPolygonF{{2, 7}, {8, 2}, {14, 7}, {14, 15}, {2, 15}});
                p.setPen(QPen(muted ? QColor("#68798a") : QColor("#c5cfda"), 0.7));
                p.drawLine(2, 10, 14, 10);
                p.drawLine(2, 13, 14, 13);
                for (int x : {4, 12})
                    p.drawLine(x, 10, x, 13);
                p.fillRect(5, 8, 6, 5, muted ? QColor("#46596c") : QColor("#2186ed"));
                p.setPen(QPen(muted ? color : Qt::white, 0.8));
                p.drawLine(QLineF(8, 8, 8, 13));
                p.drawLine(QLineF(5, 10.5, 11, 10.5));
                p.setPen(Qt::NoPen);
                p.setBrush(muted ? QColor("#617487") : QColor("#ff625b"));
                p.drawPolygon(QPolygonF{
                    {0, 8}, {0, 6.5}, {8, 0.5}, {16, 6.5}, {16, 8}, {13, 8}, {8, 4.3}, {3, 8}});
                break;
            }
            case Tool::Lock:
            case Tool::Unlock:
                p.drawRoundedRect(QRectF(3, 7, 10, 7), 1, 1);
                if (tool == Tool::Unlock) {
                    p.drawArc(QRectF(5, 1.5, 6, 7), 20 * 16, 160 * 16);
                    p.drawLine(QPointF(5, 5), QPointF(5, 7));
                } else {
                    p.drawArc(QRectF(5, 2, 6, 8), 0, 180 * 16);
                    p.drawLine(5, 6, 5, 7);
                    p.drawLine(11, 6, 11, 7);
                }
                p.drawPoint(8, 10);
                break;
            case Tool::Up:
                p.setBrush(color);
                p.drawPolygon(QPolygonF{{8, 1.5}, {14, 8}, {10, 8}, {10, 14}, {6, 14}, {6, 8}, {2, 8}});
                break;
            case Tool::Refresh:
                p.setPen(QPen(color, 1.8, Qt::SolidLine, Qt::RoundCap, Qt::RoundJoin));
                p.translate(8, 8);
                for (int i = 0; i < 2; ++i) {
                    p.drawArc(QRectF(-5.5, -5.5, 11, 11), 162 * 16, -136 * 16);
                    p.drawPolyline(QPolygonF{{1.5, -2}, {5.5, -1.5}, {6, -5.5}});
                    p.rotate(180);
                }
                break;
            case Tool::Upload:
            case Tool::Download:
                p.setPen(QPen(color, 2, Qt::SolidLine, Qt::RoundCap, Qt::RoundJoin));
                p.drawLine(8, 2, 8, 14);
                p.drawLine(2, 14, 14, 14);
                if (tool == Tool::Upload)
                    p.drawPolyline(QPolygonF{{3.5, 6.5}, {8, 2}, {12.5, 6.5}});
                else
                    p.drawPolyline(QPolygonF{{3.5, 9.5}, {8, 14}, {12.5, 9.5}});
                break;
            case Tool::Update:
                p.setPen(QPen(color, 1.5, Qt::SolidLine, Qt::RoundCap, Qt::RoundJoin));
                p.drawEllipse(QRectF(1.8, 1.8, 12.4, 12.4));
                p.drawLine(QPointF(8.0, 11.4), QPointF(8.0, 4.8));
                p.drawLine(QPointF(5.2, 7.6), QPointF(8.0, 4.8));
                p.drawLine(QPointF(10.8, 7.6), QPointF(8.0, 4.8));
                break;
            }
            p.end();
            icon.addPixmap(pm, mode);
        }
    }
    cache.insert(tool, icon);
    return icon;
}
