#pragma once
#include "dialogs.h"
#include <memory>

class RemoteTree final : public QTreeWidget {
  public:
    std::function<void(QStringList)> beginExport;
    RemoteTree() {
        setSelectionMode(QAbstractItemView::ExtendedSelection);
        setDragDropMode(QAbstractItemView::DragOnly);
        setDefaultDropAction(Qt::CopyAction);
    }

  protected:
    void startDrag(Qt::DropActions) override {
        if (!beginExport)
            return;
        QStringList names;
        for (auto item : selectedItems()) {
            if (item && (item->data(0, Qt::UserRole).toBool() ||
                         item->data(0, Qt::UserRole + 1).toBool()))
                names.append(item->text(0));
        }
        if (!names.isEmpty())
            beginExport(std::move(names));
    }
};

class FileExport final : public QObject {
    QTemporaryDir folder{QDir::tempPath() + "/RustyPlumber-XXXXXX"};
    bool held = true;

    bool eventFilter(QObject *, QEvent *event) override {
        if (event->type() == QEvent::MouseButtonRelease || event->type() == QEvent::MouseButtonPress ||
            event->type() == QEvent::ApplicationDeactivate ||
            (event->type() == QEvent::KeyPress &&
             static_cast<QKeyEvent *>(event)->key() == Qt::Key_Escape))
            release();
        return false;
    }

  public:
    const Token target;
    const quint64 listing;
    const QStringList names;
    const QString name;
    quint64 size = 0;
    bool prepared = false;
    FileExport(Token id, quint64 revision, QString filename)
        : FileExport(id, revision, QStringList{std::move(filename)}) {}
    FileExport(Token id, quint64 revision, QStringList filenames)
        : target(id), listing(revision), names(std::move(filenames)),
          name(names.isEmpty() ? QString() : names.first()) {
        qApp->installEventFilter(this);
    }
    QString directory() const { return folder.path(); }
    void release() {
        held = false;
        qApp->removeEventFilter(this);
    }
    bool stillDragging() const {
        return held && QGuiApplication::mouseButtons().testFlag(Qt::LeftButton);
    }
    bool matchesSession(Token id, quint64 revision) const {
        return target.session == id.session && target.attempt == id.attempt && listing == revision;
    }
    bool matches(Token id, quint64 revision, const QString &filename) const {
        return matchesSession(id, revision) && names.size() == 1 && name == filename;
    }
    bool matches(Token id, quint64 revision, const QStringList &filenames) const {
        return matchesSession(id, revision) && names == filenames;
    }
    QList<QUrl> urls() const {
        if (!prepared || !folder.isValid() || names.isEmpty())
            return {};
        QList<QUrl> out;
        out.reserve(names.size());
        for (const auto &entry : names) {
            if (entry.isEmpty() || QFileInfo(entry).fileName() != entry || entry.contains('\\') ||
                entry.contains(':'))
                return {};
            const QFileInfo local(folder.filePath(entry));
            if (!local.exists() || local.isSymLink())
                return {};
            if (local.isFile()) {
                if (names.size() == 1 && quint64(local.size()) != size)
                    return {};
            } else if (!local.isDir()) {
                return {};
            }
            out.append(QUrl::fromLocalFile(local.absoluteFilePath()));
        }
        return out;
    }
    QUrl url() const {
        const auto list = urls();
        return list.size() == 1 ? list.first() : QUrl{};
    }
};

struct FileExportMime final : QMimeData {
    std::shared_ptr<FileExport> file;
    explicit FileExportMime(std::shared_ptr<FileExport> source, const QUrl &url)
        : FileExportMime(std::move(source), QList<QUrl>{url}) {}
    explicit FileExportMime(std::shared_ptr<FileExport> source, const QList<QUrl> &urls)
        : file(std::move(source)) {
        setUrls(urls);
    }
};
