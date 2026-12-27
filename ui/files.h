#pragma once
#include "dialogs.h"
#include "fileicons.h"
#include "filedrag.h"

inline bool confirmUpload(QWidget *parent, const QString &local, const QString &endpoint,
                          QString folder) {
    QFileInfo file(local);
    while (folder.endsWith('/'))
        folder.chop(1);
    QDialog dialog(parent);
    dialog.setWindowTitle(UiText::tr("Confirm upload"));
    dialog.setMinimumWidth(430);
    QFormLayout form(&dialog);
    form.addRow(new QLabel(UiText::tr("Transfer this file to this remote server?")));
    auto field = [&](const QString &title, const QString &text) {
        auto label = new QLabel;
        label->setTextFormat(Qt::PlainText);
        label->setText(text);
        label->setTextInteractionFlags(Qt::TextSelectableByMouse);
        label->setWordWrap(true);
        form.addRow(title, label);
    };
    field(UiText::tr("File name"), file.fileName());
    field(UiText::tr("Local folder"), QDir::toNativeSeparators(file.absolutePath()));
    field(UiText::tr("Destination server"), endpoint);
    field(UiText::tr("File path"), folder + '/' + file.fileName());
    QDialogButtonBox actions;
    auto upload = actions.addButton(UiText::tr("Upload"), QDialogButtonBox::AcceptRole);
    auto cancel = actions.addButton(UiText::tr("Cancel"), QDialogButtonBox::RejectRole);
    upload->setAutoDefault(false);
    cancel->setDefault(true);
    cancel->setFocus();
    QObject::connect(&actions, &QDialogButtonBox::accepted, &dialog, &QDialog::accept);
    QObject::connect(&actions, &QDialogButtonBox::rejected, &dialog, &QDialog::reject);
    form.addRow(&actions);
    return dialog.exec() == QDialog::Accepted;
}

inline QString capacity(quint64 bytes) {
    static constexpr const char *units[] = {"B", "KiB", "MiB", "GiB", "TiB"};
    if (bytes < 1024)
        return QString::number(bytes) + " B";
    double value = double(bytes);
    int unit = 0;
    while (value >= 1023.95 && unit < 4) {
        value /= 1024;
        ++unit;
    }
    return QString::number(value, 'f', 1) + ' ' + units[unit];
}
inline int percent(const Panel &p) {
    if (p.complete)
        return 100;
    return p.total ? qMin(99, int(100.0 * double(p.done) / double(p.total))) : 0;
}
class FilePanel final : public QWidget {
    Core &core;
    Captions captions;
    Token id{};
    quint64 revision = 0;
    QLabel *where, *message;
    RemoteTree *tree;
    QProgressBar *progress;
    QPushButton *cancel;
    QToolBar *actions;
    QAction *reload, *upload, *download;
    QLineEdit *editor;
    QString endpoint, path;
    std::shared_ptr<FileExport> staged;
    QPointer<QDrag> dragging;
    QTimer expiry;
    const char *dragStatus = nullptr;
    bool enabled = false;
    bool retryMode = false, navigating = false, confirmingUpload = false;
    bool ready() const { return enabled && editor->text() == path; }
    bool sameListing(Token target, quint64 listing) const {
        return ready() && isVisible() && target.session == id.session && target.attempt == id.attempt &&
               listing == revision;
    }
    void updateActions() {
        upload->setEnabled(ready());
        download->setEnabled(ready());
        tree->setEnabled(ready());
    }
    void setRetryMode(bool retry) {
        if (retry != retryMode) {
            retryMode = retry;
            for (auto button : actions->actions())
                button->setEnabled(!retry || button == reload);
            reload->setText(retry ? UiText::tr("Retry") : UiText::tr("Refresh"));
        }
    }
    bool request(FileOp op, QString name = {}, QString local = {}) {
        if (!core.file_action(id, revision, op, rs(name), rs(local))) {
            QMessageBox::warning(this, UiText::tr("Request canceled"),
                                 UiText::tr("Check the destination, file name and transfer status."));
            return false;
        }
        dragStatus = nullptr;
        if (staged && staged->prepared)
            clearExport();
        navigating =
            op == FileOp::Navigate || op == FileOp::Home || op == FileOp::Parent || op == FileOp::Enter;
        refresh();
        return true;
    }
    void clearExport() {
        expiry.stop();
        staged.reset();
        if (dragging)
            QDrag::cancel();
    }
    void exportMessage(const char *source) {
        dragStatus = source;
        message->setText(UiText::tr(source));
        message->show();
    }
    void offerExport() {
        if (!staged || !staged->prepared || !sameListing(staged->target, staged->listing) || dragging ||
            !window()->isActiveWindow())
            return;
        const auto state = core.state();
        if (state.phase != Phase::Online || !staged->matches(state.id, revision, staged->name)) {
            clearExport();
            return;
        }
        const auto url = staged->url();
        if (url.isEmpty()) {
            clearExport();
            exportMessage(QT_TRANSLATE_NOOP("UiText", "Temporary file unavailable. Drag again."));
            return;
        }
        expiry.stop();
        staged->release();
        auto drag = new QDrag(tree);
        dragging = drag;
        drag->setMimeData(new FileExportMime(std::move(staged), url));
        QPointer<FilePanel> guard(this);
        const auto target = id;
        const auto listing = revision;
        const auto result = drag->exec(Qt::CopyAction, Qt::CopyAction);
        if (!guard)
            return;
        dragging.clear();
        if (sameListing(target, listing))
            exportMessage(result == Qt::CopyAction
                              ? QT_TRANSLATE_NOOP("UiText", "File handed to the destination.")
                              : QT_TRANSLATE_NOOP("UiText", "Drag canceled."));
    }
    void beginExport(const QString &name) {
        if (!isVisible() || !ready() || dragging)
            return;
        if (staged && staged->prepared && staged->matches(id, revision, name)) {
            offerExport();
            return;
        }
        clearExport();
        staged = std::make_shared<FileExport>(id, revision, name);
        if (staged->directory().isEmpty()) {
            clearExport();
            exportMessage(QT_TRANSLATE_NOOP("UiText", "Could not create a temporary folder."));
        } else if (!request(FileOp::Download, name, staged->directory()))
            clearExport();
    }
    void updateExport(const Panel &panel) {
        if (!staged)
            return;
        if (!staged->matches(id, revision, qs(panel.filename)) || (!panel.busy && !panel.complete)) {
            clearExport();
            return;
        }
        if (panel.busy || staged->prepared)
            return;
        staged->size = panel.done;
        staged->prepared = true;
        expiry.start();
        exportMessage(
            QT_TRANSLATE_NOOP("UiText", "Ready. Drag the same file again if you released it."));
        QTimer::singleShot(0, this, [this] {
            if (staged && staged->prepared && staged->stillDragging())
                offerExport();
        });
    }
    void fileMenu(const QPoint &pos) {
        auto item = tree->itemAt(pos);
        if (!item || !ready() || item->isDisabled())
            return;
        tree->setCurrentItem(item);
        const auto original = id;
        const auto version = revision;
        const auto name = item->text(0);
        const auto directory = item->data(0, Qt::UserRole).toBool();
        const auto destination = "[" + endpoint + "]" + "\n" + (path == "/" ? path : path + "/") + name;
        QMenu menu(this);
        auto remove = menu.addAction(UiText::tr("Delete"));
        auto rename = menu.addAction(UiText::tr("Rename"));
        auto receive = menu.addAction(UiText::tr("Download file"));
        receive->setEnabled(!directory && item->data(0, Qt::UserRole + 1).toBool());
        const auto action = menu.exec(tree->viewport()->mapToGlobal(pos));
        if (!action || !sameListing(original, version))
            return;
        if (action == receive) {
            get(item);
        } else if (action == remove) {
            QMessageBox confirm(QMessageBox::Warning, remove->text(),
                                destination + "\n\n" +
                                    (directory ? UiText::tr("Permanently delete this empty folder?")
                                               : UiText::tr("Permanently delete this file?")),
                                QMessageBox::Yes | QMessageBox::No, this);
            confirm.setTextFormat(Qt::PlainText);
            confirm.setDefaultButton(QMessageBox::No);
            if (confirm.exec() == QMessageBox::Yes && sameListing(original, version))
                request(FileOp::Remove, name);
        } else if (action == rename) {
            QDialog dialog(this);
            dialog.setWindowTitle(rename->text());
            QFormLayout layout(&dialog);
            QLabel source(destination);
            source.setTextFormat(Qt::PlainText);
            source.setWordWrap(true);
            layout.addRow(&source);
            QLineEdit next(name);
            next.selectAll();
            layout.addRow(UiText::tr("New name"), &next);
            auto submit = buttons(dialog, layout)->button(QDialogButtonBox::Ok);
            submit->setEnabled(false);
            connect(&next, &QLineEdit::textChanged, &dialog, [=](const QString &value) {
                submit->setEnabled(!value.isEmpty() && name != value && value != "." && value != ".." &&
                                   !value.contains('/') && !value.contains('\\'));
            });
            if (dialog.exec() == QDialog::Accepted && sameListing(original, version))
                request(FileOp::Rename, name, next.text());
        }
    }
    void get(QTreeWidgetItem *item) {
        if (!item || !ready())
            return;
        auto name = item->text(0);
        if (item->data(0, Qt::UserRole).toBool()) {
            request(FileOp::Enter, name);
            return;
        }
        if (!item->data(0, Qt::UserRole + 1).toBool())
            return;
        const auto target = id;
        const auto listing = revision;
        auto folder = chooseLocalPath(this, UiText::tr("Choose a download folder · ") + name, true);
        if (!folder.isEmpty() && sameListing(target, listing))
            request(FileOp::Download, name, folder);
    }
    bool put(QString local) {
        if (local.isEmpty() || !ready() || confirmingUpload)
            return false;
        auto name = QFileInfo(local).fileName();
        if (local.contains(
                QRegularExpression("[\\p{Cc}\\p{Zl}\\p{Zp}\\x{202A}-\\x{202E}\\x{2066}-\\x{2069}]"))) {
            QMessageBox::warning(this, UiText::tr("Upload canceled"),
                                 UiText::tr("Paths containing control characters are not supported."));
            return false;
        }
        const auto target = id;
        const auto listing = revision;
        bool confirmed = false;
        {
            QScopedValueRollback<bool> uploadGuard(confirmingUpload, true);
            confirmed = confirmUpload(this, local, "[" + endpoint + "]", path);
        }
        if (!confirmed)
            return false;
        if (!sameListing(target, listing)) {
            QMessageBox::warning(
                this, UiText::tr("Upload canceled"),
                UiText::tr("The session or folder changed. Select the destination again."));
            return false;
        }
        return request(FileOp::Upload, name, local);
    }

  public:
    bool transferring = false;
    explicit FilePanel(Core &c) : core(c) {
        auto column = new QVBoxLayout(this);
        column->setContentsMargins(0, 0, 0, 4);
        column->setSpacing(0);
        where = new QLabel(UiText::tr("Remote files · Waiting for connection"));
        where->setObjectName("location");
        where->setTextFormat(Qt::PlainText);
        where->setWordWrap(false);
        where->setSizePolicy(QSizePolicy::Ignored, QSizePolicy::Preferred);
        column->addWidget(where);
        actions = new QToolBar;
        actions->setObjectName("fileActions");
        actions->setToolButtonStyle(Qt::ToolButtonIconOnly);
        actions->setIconSize({16, 16});
        auto button = [&](Tool icon, const char *text, std::function<void()> fn) {
            auto action = captions.bind(actions->addAction(toolIcon(icon), QString()), text);
            connect(action, &QAction::triggered, this, fn);
            return action;
        };
        button(Tool::Home, QT_TRANSLATE_NOOP("UiText", "Home"), [this] { request(FileOp::Home); });
        button(Tool::Up, QT_TRANSLATE_NOOP("UiText", "Up"), [this] { request(FileOp::Parent); });
        reload = button(Tool::Refresh, QT_TRANSLATE_NOOP("UiText", "Refresh"),
                        [this] { request(FileOp::Refresh); });
        upload = button(Tool::Upload, QT_TRANSLATE_NOOP("UiText", "Upload file"), [this] {
            const auto target = id;
            const auto listing = revision;
            auto local = chooseLocalPath(this, UiText::tr("Choose a file to upload"));
            if (sameListing(target, listing))
                put(local);
        });
        download = button(Tool::Download, QT_TRANSLATE_NOOP("UiText", "Download"),
                          [this] { get(tree->currentItem()); });
        column->addWidget(actions);
        column->addSpacing(3);
        editor = new QLineEdit;
        editor->setObjectName("remotePath");
        editor->setAcceptDrops(false);
        captions.bind(editor,
                      QT_TRANSLATE_NOOP("UiText", "Remote folder · Enter to open, Esc to revert"),
                      "toolTip");
        captions.bind(editor, QT_TRANSLATE_NOOP("UiText", "Remote folder"), "placeholderText");
        connect(editor, &QLineEdit::textChanged, this, [this] { updateActions(); });
        connect(editor, &QLineEdit::returnPressed, this, [this] {
            if (editor->isEnabled() && !editor->isReadOnly() && isVisible() && !editor->text().isEmpty())
                request(FileOp::Navigate, editor->text());
        });
        editor->installEventFilter(this);
        column->addWidget(editor);
        column->addSpacing(3);
        tree = new RemoteTree;
        tree->beginExport = [this](QString name) { beginExport(name); };
        expiry.setSingleShot(true);
        expiry.setInterval(120000);
        connect(&expiry, &QTimer::timeout, this, [this] {
            clearExport();
            exportMessage(QT_TRANSLATE_NOOP("UiText", "Temporary copy expired. Drag again."));
        });
        tree->setObjectName("remote");
        tree->setContextMenuPolicy(Qt::CustomContextMenu);
        connect(tree, &QWidget::customContextMenuRequested, this, &FilePanel::fileMenu);
        auto listFont = tree->font();
        listFont.setPointSize(9);
        tree->setFont(listFont);
        const auto iconSize = tree->fontMetrics().height();
        tree->setIconSize({iconSize, iconSize});
        tree->setHeaderLabels({UiText::tr("Name"), UiText::tr("Size")});
        tree->setRootIsDecorated(false);
        tree->header()->setStretchLastSection(false);
        tree->header()->setSectionResizeMode(0, QHeaderView::Stretch);
        tree->header()->setSectionResizeMode(1, QHeaderView::ResizeToContents);
        connect(tree, &QTreeWidget::itemDoubleClicked, this,
                [this](QTreeWidgetItem *item, int) { get(item); });
        tree->setAcceptDrops(false);
        setAcceptDrops(true);
        column->addWidget(tree, 1);
        message = new QLabel;
        message->setContentsMargins(8, 0, 8, 0);
        message->setTextFormat(Qt::PlainText);
        message->setWordWrap(true);
        message->setSizePolicy(QSizePolicy::Ignored, QSizePolicy::Preferred);
        column->addWidget(message);
        auto bottom = new QHBoxLayout;
        bottom->setContentsMargins(6, 0, 6, 0);
        progress = new QProgressBar;
        progress->setRange(0, 100);
        progress->setAlignment(Qt::AlignCenter);
        cancel = captions.bind(new QPushButton, QT_TRANSLATE_NOOP("UiText", "Cancel"));
        connect(cancel, &QPushButton::clicked, this, [this] { request(FileOp::Cancel); });
        bottom->addWidget(progress, 1);
        bottom->addWidget(cancel);
        column->addLayout(bottom);
        reset();
    }
    void reset(bool keepEditor = false) {
        clearExport();
        dragStatus = nullptr;
        tree->clear();
        revision = 0;
        path.clear();
        enabled = navigating = false;
        if (!keepEditor)
            editor->clear();
        editor->setReadOnly(keepEditor);
        editor->setEnabled(keepEditor);
        transferring = false;
        actions->setEnabled(false);
        setRetryMode(false);
        updateActions();
        progress->hide();
        cancel->hide();
        message->clear();
    }
    void setConnection(const QString &state) {
        const auto full = endpoint.isEmpty() ? state : endpoint + " - " + state;
        where->setToolTip(full);
        where->setText(full);
    }
    void bind(const State &s, QString address) {
        const bool same = s.id.session == id.session && s.id.attempt == id.attempt;
        if (!same || s.phase != Phase::Online)
            reset(s.phase == Phase::Closed && same && window()->focusWidget() == editor);
        id = s.id;
        endpoint = address;
        setConnection(s.phase == Phase::Closed ? UiText::tr("SFTP disconnected")
                                               : UiText::tr("SFTP waiting"));
        if (s.phase == Phase::Online)
            refresh();
    }
    void retranslate(const State &s, const QString &address) {
        captions.refresh();
        tree->setHeaderLabels({UiText::tr("Name"), UiText::tr("Size")});
        if (retryMode)
            reload->setText(UiText::tr("Retry"));
        for (int i = 0; i < tree->topLevelItemCount(); ++i) {
            auto item = tree->topLevelItem(i);
            if (item->data(0, Qt::UserRole).toBool())
                item->setText(1, UiText::tr("Folder"));
        }
        if (s.phase != Phase::Online)
            bind(s, address);
        else
            refresh();
    }
    void refresh() { displayPanel(core.panel(revision)); }
    void displayPanel(const Panel &p) {
        if (revision != p.revision) {
            if (dragging)
                QDrag::cancel();
            if (staged && !staged->matches(id, p.revision, staged->name))
                clearExport();
            revision = p.revision;
            const auto next = qs(p.path);
            if (navigating || next != path || editor->text() == path)
                editor->setText(next);
            path = next;
            tree->clear();

            tree->setUpdatesEnabled(false);
            for (const auto &entry : p.entries) {
                auto item =
                    new QTreeWidgetItem(tree, {qs(entry.name), entry.directory ? UiText::tr("Folder")
                                                               : entry.regular ? capacity(entry.size)
                                                                               : QString("—")});
                item->setData(0, Qt::UserRole, entry.directory);
                item->setData(0, Qt::UserRole + 1, entry.regular);
                if (!entry.regular)
                    item->setFlags(item->flags() & ~Qt::ItemIsDragEnabled);
                item->setIcon(0, fileIcon(fileKind(item->text(0), entry.directory, entry.regular,
                                                   entry.executable)));
                if (!entry.regular && !entry.directory)
                    item->setDisabled(true);
            }
            tree->setUpdatesEnabled(true);
        }
        if (p.stale)
            clearExport();
        enabled = !p.busy && !p.stale && !path.isEmpty();
        if (!p.busy && navigating) {
            navigating = false;
            editor->setText(path);
        }
        editor->setReadOnly(false);
        editor->setEnabled(enabled || (p.stale && !p.busy));
        actions->setEnabled(!p.busy);
        setConnection(!p.stale && !path.isEmpty() ? UiText::tr("SFTP connected")
                      : p.busy                    ? UiText::tr("SFTP connecting")
                                                  : UiText::tr("SFTP connection failed"));
        const bool retry = (p.stale || path.isEmpty()) && !p.busy;
        setRetryMode(retry);
        updateActions();
        transferring = p.busy && p.transfer;
        updateExport(p);
        auto text = dragStatus ? UiText::tr(dragStatus) : translatedMessage(qs(p.message));
        if (!p.filename.empty() && (p.busy || p.complete))
            text += " · " + qs(p.filename);
        message->setText(text);
        message->setVisible(dragStatus || !p.message.empty());
        progress->setVisible(p.transfer);
        cancel->setVisible(transferring);
        if (p.transfer) {
            progress->setValue(percent(p));
            progress->setFormat(
                QString("%1 / %2  ·  %3%").arg(capacity(p.done), capacity(p.total)).arg(percent(p)));
            progress->setToolTip(QString("%1 B / %2 B").arg(p.done).arg(p.total));
        }
    }

  protected:
    void hideEvent(QHideEvent *event) override {
        if (staged)
            staged->release();
        if (dragging)
            QDrag::cancel();
        QWidget::hideEvent(event);
    }
    bool eventFilter(QObject *obj, QEvent *event) override {
        if (obj == editor && event->type() == QEvent::KeyPress &&
            static_cast<QKeyEvent *>(event)->key() == Qt::Key_Escape) {
            editor->setText(path);
            return true;
        }
        return QWidget::eventFilter(obj, event);
    }
    bool acceptsUpload(const QDropEvent *event) const {
        if (event->source() || dynamic_cast<const FileExportMime *>(event->mimeData()) || !ready() ||
            !isVisible() || !event->possibleActions().testFlag(Qt::CopyAction))
            return false;
        const auto urls = event->mimeData()->urls();
        return urls.size() == 1 && urls.first().isLocalFile();
    }
    void dragEnterEvent(QDragEnterEvent *e) override {
        if (acceptsUpload(e)) {
            e->setDropAction(Qt::CopyAction);
            e->accept();
        }
    }
    void dropEvent(QDropEvent *e) override {
        if (!acceptsUpload(e) || confirmingUpload) {
            e->ignore();
            return;
        }
        const QString local = e->mimeData()->urls().first().toLocalFile();
        const auto target = id;
        const auto listing = revision;
        e->setDropAction(Qt::CopyAction);
        e->accept();
        // Return from Windows OLE IDropTarget::Drop before opening a modal confirmation dialog.
        QPointer<FilePanel> self(this);
        QTimer::singleShot(0, this, [self, target, listing, local] {
            if (self && self->sameListing(target, listing))
                self->put(local);
        });
    }
};
