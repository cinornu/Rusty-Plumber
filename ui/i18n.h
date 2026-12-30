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
    auto matchPrefix = [&](const char *prefix, const char *trFmt) -> QString {
        const QString p = QString::fromLatin1(prefix);
        if (message.startsWith(p))
            return UiText::tr(trFmt).arg(translatedMessage(message.mid(p.size())));
        return {};
    };
    auto matchWrap = [&](const char *prefix, const char *suffix, const char *trFmt,
                         bool recurse = true) -> QString {
        const QString p = QString::fromLatin1(prefix);
        const QString s = QString::fromLatin1(suffix);
        if (message.startsWith(p) && message.endsWith(s) && message.size() >= p.size() + s.size()) {
            const QString inner = message.mid(p.size(), message.size() - p.size() - s.size());
            return UiText::tr(trFmt).arg(recurse ? translatedMessage(inner) : inner);
        }
        return {};
    };
    if (auto out = matchWrap("HTTPS update request returned HTTP ", "",
                             QT_TRANSLATE_NOOP("UiText", "HTTPS update request returned HTTP %1"),
                             false);
        !out.isEmpty())
        return out;
    if (auto out = matchWrap("HTTPS update request failed (", ")",
                             QT_TRANSLATE_NOOP("UiText", "HTTPS update request failed (%1)"), false);
        !out.isEmpty())
        return out;
    if (message.startsWith("Version v") &&
        message.endsWith("); automatic re-install is blocked.")) {
        const QString mid = QStringLiteral(" previously failed to install (");
        const int sep = message.indexOf(mid);
        if (sep > 9) {
            const QString ver = message.mid(9, sep - 9);
            const QString reason =
                message.mid(sep + mid.size(), message.size() - (sep + mid.size()) - 35);
            return UiText::tr(
                       "Version v%1 previously failed to install (%2); automatic re-install is blocked.")
                .arg(ver, translatedMessage(reason));
        }
    }
    if (auto out = matchWrap(
            "Update installed successfully; leftover update files could not be cleaned up (", ").",
            QT_TRANSLATE_NOOP(
                "UiText",
                "Update installed successfully; leftover update files could not be cleaned up (%1)."));
        !out.isEmpty())
        return out;
    if (auto out = matchWrap(
            "Interrupted update to v", " requires external recovery before updates can resume.",
            QT_TRANSLATE_NOOP(
                "UiText",
                "Interrupted update to v%1 requires external recovery before updates can resume."),
            false);
        !out.isEmpty())
        return out;
    if (message.startsWith("Recovered previous version after interrupted or failed update to v") &&
        message.endsWith(" is blocked.")) {
        const int dot = message.indexOf(". Auto-reinstall of v");
        if (dot > 64) {
            const QString ver = message.mid(64, dot - 64);
            return UiText::tr(
                       "Recovered previous version after interrupted or failed update to v%1. "
                       "Auto-reinstall of v%1 is blocked.")
                .arg(ver);
        }
    }
    if (message.startsWith("Update recovery for v") &&
        message.endsWith(" (journal preserved for manual recovery)")) {
        const QString mid = QStringLiteral(" was incomplete: ");
        const int sep = message.indexOf(mid);
        if (sep > 21) {
            const QString ver = message.mid(21, sep - 21);
            const QString err =
                message.mid(sep + mid.size(), message.size() - (sep + mid.size()) - 40);
            return UiText::tr(
                       "Update recovery for v%1 was incomplete: %2 (journal preserved for manual recovery)")
                .arg(ver, translatedMessage(err));
        }
    }
    if (auto out = matchWrap(
            "Another update operation is in progress (", "); updates are paused until it finishes.",
            QT_TRANSLATE_NOOP(
                "UiText",
                "Another update operation is in progress (%1); updates are paused until it finishes."));
        !out.isEmpty())
        return out;
    if (auto out = matchWrap(
            "Could not finalize update boot confirmation (", "); manual recovery required.",
            QT_TRANSLATE_NOOP(
                "UiText",
                "Could not finalize update boot confirmation (%1); manual recovery required."));
        !out.isEmpty())
        return out;
    if (auto out = matchPrefix("Update could not start on exit: ",
                               QT_TRANSLATE_NOOP("UiText", "Update could not start on exit: %1"));
        !out.isEmpty())
        return out;
    if (auto out = matchPrefix("Update metadata directory check failed: ",
                               QT_TRANSLATE_NOOP("UiText",
                                                 "Update metadata directory check failed: %1"));
        !out.isEmpty())
        return out;
    if (auto out = matchPrefix("Could not inspect update journal: ",
                               QT_TRANSLATE_NOOP("UiText", "Could not inspect update journal: %1"));
        !out.isEmpty())
        return out;
    if (auto out = matchPrefix(
            "Could not resolve application directory for update recovery: ",
            QT_TRANSLATE_NOOP("UiText",
                              "Could not resolve application directory for update recovery: %1"));
        !out.isEmpty())
        return out;
    if (auto out = matchPrefix("Could not read update journal: ",
                               QT_TRANSLATE_NOOP("UiText", "Could not read update journal: %1"));
        !out.isEmpty())
        return out;
    if (auto out = matchPrefix("Corrupt update journal: ",
                               QT_TRANSLATE_NOOP("UiText", "Corrupt update journal: %1"));
        !out.isEmpty())
        return out;
    if (auto out = matchWrap(
            "Invalid update journal: ", " (journal preserved for manual inspection)",
            QT_TRANSLATE_NOOP("UiText",
                              "Invalid update journal: %1 (journal preserved for manual inspection)"));
        !out.isEmpty())
        return out;
    return UiText::tr(message.toUtf8().constData());
}
