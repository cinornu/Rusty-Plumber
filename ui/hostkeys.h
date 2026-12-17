#pragma once
#include "dialogs.h"
#include <QtConcurrent/QtConcurrentRun>

class HostKeyDialog final : public QDialog {
    QString root;
    Book &book;
    QTreeWidget list;
    QLineEdit host, fingerprint;
    QSpinBox port;
    QLabel status;
    QPushButton lookup{UiText::tr("Look up")}, remove{UiText::tr("Delete host key")};
    QFutureWatcher<std::shared_ptr<HostKeys>> worker{this};

    void refresh() {
        list.clear();
        fingerprint.clear();
        lookup.setEnabled(false);
        status.setText(UiText::tr("Loading host keys…"));
        worker.setFuture(QtConcurrent::run([path = root, sites = book.sites(0)]() mutable {
            try {
                return std::make_shared<HostKeys>(host_keys(rs(path), std::move(sites)));
            } catch (const std::exception &) {
                return std::shared_ptr<HostKeys>();
            }
        }));
    }
    void showKeys() {
        auto keys = worker.result();
        lookup.setEnabled(true);
        if (!keys) {
            status.setText(UiText::tr("Cannot read the host key folder."));
            return;
        }
        for (const auto &entry : keys->entries) {
            auto name = qs(entry.host);
            auto item =
                new QTreeWidgetItem(&list, {siteAddress(name, entry.port), qs(entry.fingerprint)});
            item->setData(0, Qt::UserRole, name);
            item->setData(0, Qt::UserRole + 1, entry.port);
            item->setToolTip(0, item->text(0));
            item->setToolTip(1, item->text(1));
        }
        status.setText(
            keys->unresolved
                ? UiText::tr(
                      "%1 unidentified or unreadable keys. Look up older entries by host and port.")
                      .arg(keys->unresolved)
            : list.topLevelItemCount() ? UiText::tr("Select a server or enter a host and port.")
                                       : UiText::tr("No saved host keys."));
        if (!host.text().isEmpty())
            findKey();
    }
    void findKey() {
        fingerprint.clear();
        list.setCurrentItem(nullptr);
        const auto name = host.text().trimmed();
        try {
            auto key = qs(host_fingerprint(rs(root), rs(name), port.value()));
            if (key.isEmpty()) {
                status.setText(UiText::tr("No host key saved for this destination."));
                return;
            }
            fingerprint.setText(key);
            fingerprint.setCursorPosition(0);
            status.setText(siteAddress(name, port.value()));
        } catch (const std::exception &) {
            status.setText(UiText::tr("Check the host, port and host key file."));
        }
    }
    void forget() {
        auto name = host.text().trimmed();
        auto number = port.value();
        auto expected = fingerprint.text();
        if (expected.isEmpty())
            return;
        QMessageBox confirm(QMessageBox::Warning, remove.text(),
                            siteAddress(name, number) + "\n" + expected + "\n\n" +
                                UiText::tr("Delete this host key?"),
                            QMessageBox::Yes | QMessageBox::No, this);
        confirm.setTextFormat(Qt::PlainText);
        confirm.setInformativeText(
            UiText::tr("Existing sessions and saved accounts will remain. Verify the new fingerprint "
                       "independently on the next connection."));
        confirm.setDefaultButton(QMessageBox::No);
        if (confirm.exec() != QMessageBox::Yes)
            return;
        if (!forget_host_key(rs(root), rs(name), number, rs(expected)))
            QMessageBox::warning(this, windowTitle(),
                                 UiText::tr("Could not confirm host key deletion. Check the key "
                                            "list and folder permissions before reconnecting."));
        host.clear();
        refresh();
    }

  public:
    HostKeyDialog(QWidget *parent, const QString &path, Book &history, const QString &target = {},
                  int number = 22)
        : QDialog(parent), root(path), book(history) {
        setWindowTitle(UiText::tr("Host keys"));
        auto layout = new QVBoxLayout(this);
        layout->addWidget(new QLabel(windowTitle()));
        list.setObjectName("trustedHosts");
        list.setRootIsDecorated(false);
        list.setHeaderLabels({UiText::tr("Destination"), UiText::tr("SHA-256 fingerprint")});
        list.setColumnWidth(0, 235);
        list.setSelectionMode(QAbstractItemView::SingleSelection);
        layout->addWidget(&list);
        auto row = new QHBoxLayout;
        layout->addLayout(row);
        host.setObjectName("keyHost");
        host.setMaxLength(253);
        host.setText(target);
        port.setObjectName("keyPort");
        port.setRange(1, 65535);
        port.setValue(number);
        row->addWidget(new QLabel(UiText::tr("Host")));
        row->addWidget(&host, 1);
        row->addWidget(new QLabel(UiText::tr("Port")));
        row->addWidget(&port);
        row->addWidget(&lookup);
        lookup.setObjectName("lookupHostKey");
        lookup.setDefault(true);
        fingerprint.setObjectName("hostFingerprint");
        fingerprint.setReadOnly(true);
        fingerprint.setPlaceholderText(UiText::tr("SHA-256 fingerprint"));
        layout->addWidget(&fingerprint);
        status.setTextFormat(Qt::PlainText);
        status.setWordWrap(true);
        layout->addWidget(&status);
        auto controls = new QDialogButtonBox(QDialogButtonBox::Close);
        controls->addButton(&remove, QDialogButtonBox::DestructiveRole);
        remove.setObjectName("forgetHostKey");
        remove.setAutoDefault(false);
        remove.setEnabled(false);
        layout->addWidget(controls);
        connect(controls, &QDialogButtonBox::rejected, this, &QDialog::reject);
        connect(&fingerprint, &QLineEdit::textChanged, this,
                [this](const QString &s) { remove.setEnabled(!s.isEmpty()); });
        auto changed = [this] {
            fingerprint.clear();
            list.setCurrentItem(nullptr);
            status.clear();
        };
        connect(&host, &QLineEdit::textChanged, this, changed);
        connect(&port, &QSpinBox::valueChanged, this, changed);
        connect(&list, &QTreeWidget::currentItemChanged, this, [this](QTreeWidgetItem *item) {
            if (!item)
                return;
            QSignalBlocker guard(&port), hostGuard(&host);
            host.setText(item->data(0, Qt::UserRole).toString());
            port.setValue(item->data(0, Qt::UserRole + 1).toInt());
            fingerprint.setText(item->text(1));
            fingerprint.setCursorPosition(0);
            status.setText(item->text(0));
        });
        connect(&lookup, &QPushButton::clicked, this, &HostKeyDialog::findKey);
        connect(&remove, &QPushButton::clicked, this, &HostKeyDialog::forget);
        connect(&worker, &QFutureWatcherBase::finished, this, &HostKeyDialog::showKeys);
        resize(800, 440);
        refresh();
    }
};
