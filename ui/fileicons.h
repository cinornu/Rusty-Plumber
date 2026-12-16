#pragma once
#include "theme.h"

enum class FileKind { Unknown, Document, Folder, Script, Executable };

inline FileKind fileKind(const QString &name, bool directory, bool regular, bool executable) {
    if (directory)
        return FileKind::Folder;
    if (!regular)
        return FileKind::Unknown;
    const int dot = name.lastIndexOf(QLatin1Char('.'));
    const QString ext = dot < 0 ? QString() : name.mid(dot + 1).toLower();
    if (ext == "sh")
        return FileKind::Script;
    if (executable) {
        static const QStringList scripts{"bash", "zsh", "fish", "py",  "pl",
                                         "rb",   "js",  "ps1",  "bat", "cmd"};
        return scripts.contains(ext) ? FileKind::Script : FileKind::Executable;
    }
    static const QStringList documents{"txt", "md",  "rst",  "pdf", "doc",  "docx", "odt", "rtf",
                                       "csv", "xml", "json", "yml", "yaml", "html", "css"};
    return documents.contains(ext) ? FileKind::Document : FileKind::Unknown;
}

namespace fileicon_detail {

inline QIcon makeFileIcon(FileKind kind) {
    QIcon icon;
    for (int scale : {1, 2}) {
        QPixmap pm(16 * scale, 16 * scale);
        pm.setDevicePixelRatio(scale);
        pm.fill(Qt::transparent);
        QPainter p(&pm);
        p.setRenderHint(QPainter::Antialiasing);
        const QColor paper("#e2eaf2"), line("#9dafc2"), accent(Theme::accent);
        switch (kind) {
        case FileKind::Unknown:
            p.setPen(QPen(paper, 1.2, Qt::SolidLine, Qt::RoundCap, Qt::RoundJoin));
            p.drawLine(4, 2, 9, 2);
            p.drawLine(9, 2, 12, 5);
            p.drawLine(12, 5, 12, 14);
            p.drawLine(12, 14, 4, 14);
            p.drawLine(4, 14, 4, 2);
            p.drawLine(9, 2, 9, 5);
            p.drawLine(9, 5, 12, 5);
            break;
        case FileKind::Document:
            p.setPen(QPen(paper, 1.2, Qt::SolidLine, Qt::RoundCap, Qt::RoundJoin));
            p.drawRect(4, 2, 8, 12);
            p.setPen(QPen(line, 1.0, Qt::SolidLine, Qt::RoundCap));
            for (double y : {6.0, 8.5, 11.0})
                p.drawLine(QPointF(6, y), QPointF(10, y));
            break;
        case FileKind::Folder:
            p.setPen(QPen(QColor("#b8862d"), 1.0, Qt::SolidLine, Qt::RoundCap, Qt::RoundJoin));
            p.setBrush(QColor("#e2a63d"));
            p.drawPolygon(QPolygonF{{3, 13}, {3, 4}, {6.5, 4}, {8, 6}, {13, 6}, {13, 13}});
            break;
        case FileKind::Script:
            p.setPen(QPen(line, 1.2, Qt::SolidLine, Qt::RoundCap, Qt::RoundJoin));
            p.setBrush(QColor("#1b2634"));
            p.drawRoundedRect(QRectF(2.5, 2.5, 11, 11), 2, 2);
            p.setPen(QPen(accent, 1.4, Qt::SolidLine, Qt::RoundCap, Qt::RoundJoin));
            p.drawPolyline(QPolygonF{{4.5, 5.5}, {6.5, 8}, {4.5, 10.5}});
            p.drawLine(QPointF(8.5, 10.5), QPointF(11, 10.5));
            break;
        case FileKind::Executable:
            p.setPen(Qt::NoPen);
            p.setBrush(accent);
            p.drawPolygon(QPolygonF{{5.5, 3.5}, {12.5, 8}, {5.5, 12.5}});
            break;
        }
        p.end();
        icon.addPixmap(pm);
    }
    return icon;
}

} // namespace fileicon_detail

inline QIcon fileIcon(FileKind kind) {
    static QHash<FileKind, QIcon> icons;
    auto &icon = icons[kind];
    if (icon.isNull())
        icon = fileicon_detail::makeFileIcon(kind);
    return icon;
}
