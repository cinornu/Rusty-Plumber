#pragma once
#include "dialogs.h"
#include <memory>

class RemoteTree final : public QTreeWidget {
  public:
    std::function<void(QString)> beginExport;
    RemoteTree() {
        setDragDropMode(QAbstractItemView::DragOnly);
        setDefaultDropAction(Qt::CopyAction);
    }

  protected:
    void startDrag(Qt::DropActions) override {
        auto item = currentItem();
        if (beginExport && item && item->isSelected() && item->data(0, Qt::UserRole + 1).toBool())
            beginExport(item->text(0));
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
    const QString name;
    quint64 size = 0;
    bool prepared = false;
    FileExport(Token id, quint64 revision, QString filename)
        : target(id), listing(revision), name(std::move(filename)) {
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
    bool matches(Token id, quint64 revision, const QString &filename) const {
        return target.session == id.session && target.attempt == id.attempt && listing == revision &&
               name == filename;
    }
    QUrl url() const {
        if (!prepared || !folder.isValid() || name.isEmpty() || QFileInfo(name).fileName() != name ||
            name.contains('\\') || name.contains(':'))
            return {};
        const QFileInfo local(folder.filePath(name));
        if (!local.isFile() || local.isSymLink() || quint64(local.size()) != size)
            return {};
        return QUrl::fromLocalFile(local.absoluteFilePath());
    }
};

struct FileExportMime final : QMimeData {
    std::shared_ptr<FileExport> file;
    explicit FileExportMime(std::shared_ptr<FileExport> source, const QUrl &url)
        : file(std::move(source)) {
        setUrls({url});
    }
};
