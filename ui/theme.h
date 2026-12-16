#pragma once
#include <QtWidgets>

namespace Theme {
inline constexpr QRgb ansi[] = {0x182032, 0xd85656, 0x37ab79, 0xd99b27, 0x528ae1, 0xba6bc9,
                                0x3aa9b8, 0xcad3df, 0x647184, 0xff8182, 0x64d69a, 0xf4cc75,
                                0x8db7ff, 0xe399f4, 0x72daeb, 0xf6f8ff};
inline const QColor paper("#f6f8fc"), ink("#121925"), selection("#285699"), caret("#205386"),
    accent("#69dfbf"), star("#ffcf59");
} // namespace Theme

class WorkspaceStyle final : public QProxyStyle {
  public:
    WorkspaceStyle() : QProxyStyle("Fusion") {}
    void polish(QWidget *widget) override {
        if (auto dialog = qobject_cast<QDialog *>(widget);
            dialog && !qobject_cast<QFileDialog *>(dialog)) {
            if (auto message = qobject_cast<QMessageBox *>(dialog))
                message->setOption(QMessageBox::Option::DontUseNativeDialog);
            dialog->setWindowFlag(Qt::FramelessWindowHint);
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
    Settings,
    Session,
    Star,
    Home,
    Up,
    Refresh,
    Upload,
    Download
};

inline QIcon toolIcon(Tool tool) {
    QIcon icon;
    for (auto mode : {QIcon::Normal, QIcon::Disabled}) {
        const bool green = tool == Tool::Up || tool == Tool::Refresh || tool == Tool::Upload;
        const QColor color = mode == QIcon::Disabled  ? QColor("#8496a9")
                             : green                  ? QColor("#59dc92")
                             : tool == Tool::Download ? QColor("#65b5ff")
                             : tool == Tool::Connect  ? Theme::accent
                             : tool == Tool::Star     ? Theme::star
                                                      : QColor("#d0dcea");
        for (int scale : {1, 2}) {
            QPixmap pm(16 * scale, 16 * scale);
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
            }
            p.end();
            icon.addPixmap(pm, mode);
        }
    }
    return icon;
}
