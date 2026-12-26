#pragma once
#include <QtWidgets>

class UiText {
    Q_DECLARE_TR_FUNCTIONS(UiText)
};

class Languages {
    QTranslator appStrings, qtStrings;
    QString active;

  public:
    static QStringList available() {
        QStringList languages{"en"};
        for (auto file : QDir(":/i18n").entryList({"*.qm"}, QDir::Files))
            languages.append(QFileInfo(file).baseName());
        return languages;
    }
    bool select(QString code) {
        if (!available().contains(code))
            code = "ko";
        if (active == code)
            return true;
        qApp->removeTranslator(&appStrings);
        qApp->removeTranslator(&qtStrings);
        if (code != "en" && !appStrings.load(":/i18n/" + code + ".qm")) {
            active = "en";
            return false;
        }
#ifdef QT_STATIC
        if (qtStrings.load("qtbase_" + code, ":/qt-i18n")
            || qtStrings.load("qtbase_" + code, QLibraryInfo::path(QLibraryInfo::TranslationsPath)))
            qApp->installTranslator(&qtStrings);
#else
        if (qtStrings.load("qtbase_" + code, QLibraryInfo::path(QLibraryInfo::TranslationsPath)))
            qApp->installTranslator(&qtStrings);
#endif
        if (code != "en")
            qApp->installTranslator(&appStrings);
        active = code;
        return true;
    }
};

class Captions {
    struct Entry {
        QObject *object;
        const char *source, *property;
    };
    QList<Entry> entries;

  public:
    template <typename T> T *bind(T *object, const char *source, const char *property = "text") {
        entries.append(Entry{object, source, property});
        object->setProperty(property, UiText::tr(source));
        return object;
    }
    void refresh() const {
        for (const auto &entry : entries)
            entry.object->setProperty(entry.property, UiText::tr(entry.source));
    }
};

inline QString translatedMessage(const QString &message) {
    if (message.isEmpty())
        return {};
    if (message.startsWith("HOST KEY CHANGED\nStored: ")) {
        const auto parts = message.split('\n');
        if (parts.size() == 3)
            return UiText::tr("HOST KEY CHANGED\nStored: %1\nReceived: %2")
                .arg(parts[1].mid(8), parts[2].mid(10));
    }
    return UiText::tr(message.toUtf8().constData());
}
