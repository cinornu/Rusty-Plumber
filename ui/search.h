#pragma once
#include "dialogs.h"
#include <QtConcurrent/QtConcurrentRun>

inline QStringList matchingLines(const QString &record, const QString &query, Qt::CaseSensitivity mode) {
    QStringList found;
    if (!query.isEmpty()) {
        for (auto line : QStringTokenizer(record, u'\n'))
            if (line.contains(query, mode))
                found.append(line.toString());
    }
    return found;
}

class MatchHighlight final : public QSyntaxHighlighter {
  public:
    using QSyntaxHighlighter::QSyntaxHighlighter;
    QString query;
    Qt::CaseSensitivity mode = Qt::CaseInsensitive;
    void highlightBlock(const QString &line) override {
        if (query.isEmpty())
            return;
        QTextCharFormat highlight;
        highlight.setBackground(QColor("#ffda72"));
        highlight.setForeground(QColor("#202020"));
        qsizetype at = 0;
        while ((at = line.indexOf(query, at, mode)) >= 0) {
            setFormat(at, query.size(), highlight);
            at += query.size();
        }
    }
};

class SearchDialog final : public QDialog {
    Core &core;
    QLineEdit query;
    QCheckBox exact{UiText::tr("Match case")};
    QPushButton go{UiText::tr("Search")}, back{UiText::tr("Previous")}, next{UiText::tr("Next")};
    QPlainTextEdit results;
    MatchHighlight highlight{results.document()};
    QLabel summary;
    QFutureWatcher<QStringList> worker{this};
    QStringList lines;
    static constexpr int perPage = 200;
    int offset = 0;
    void showPage(int first) {
        offset = first;
        const auto last = qMin<qsizetype>(offset + perPage, lines.size());
        back.setEnabled(offset > 0);
        next.setEnabled(last < lines.size());
        results.setPlainText(lines.mid(offset, perPage).join('\n'));
        summary.setText(
            lines.isEmpty()
                ? UiText::tr("No matching lines")
                : UiText::tr("%1 matching lines · %2–%3").arg(lines.size()).arg(offset + 1).arg(last));
    }
    void reset() {
        lines.clear();
        showPage(0);
        go.setEnabled(!query.text().isEmpty());
        summary.setText(UiText::tr("Find lines containing this text in the current session."));
    }
    void runSearch() {
        if (!go.isEnabled())
            return;
        reset();
        go.setEnabled(false);
        query.setReadOnly(true);
        exact.setEnabled(false);
        summary.setText(UiText::tr("Searching…"));
        highlight.query = query.text();
        highlight.mode = exact.isChecked() ? Qt::CaseSensitive : Qt::CaseInsensitive;
        worker.setFuture(QtConcurrent::run(
            [source = core.search_source(), term = highlight.query, mode = highlight.mode] {
                return matchingLines(qs(source->text()), term, mode);
            }));
    }

  public:
    SearchDialog(QWidget *parent, Core &c, QString address, const QFont &font)
        : QDialog(parent), core(c) {
        setWindowTitle(UiText::tr("Search session · ") + address);
        resize(820, 500);
        auto layout = new QVBoxLayout(this);
        layout->addWidget(new QLabel(address));
        auto bar = new QHBoxLayout;
        query.setPlaceholderText(UiText::tr("Text to find"));
        query.setClearButtonEnabled(true);
        bar->addWidget(&query, 1);
        bar->addWidget(&exact);
        bar->addWidget(&go);
        layout->addLayout(bar);
        results.setReadOnly(true);
        results.setLineWrapMode(QPlainTextEdit::NoWrap);
        results.setFont(font);
        layout->addWidget(&results, 1);
        auto bottom = new QHBoxLayout;
        bottom->addWidget(&summary, 1);
        bottom->addWidget(&back);
        bottom->addWidget(&next);
        layout->addLayout(bottom);
        addCloseButton(*this, *layout);
        go.setDefault(true);
        back.setAutoDefault(false);
        next.setAutoDefault(false);
        connect(&query, &QLineEdit::textChanged, this, &SearchDialog::reset);
        connect(&exact, &QCheckBox::toggled, this, &SearchDialog::reset);
        connect(&go, &QPushButton::clicked, this, &SearchDialog::runSearch);
        connect(&back, &QPushButton::clicked, this, [this] { showPage(offset - perPage); });
        connect(&next, &QPushButton::clicked, this, [this] { showPage(offset + perPage); });
        connect(&worker, &QFutureWatcher<QStringList>::finished, this, [this] {
            lines = worker.result();
            query.setReadOnly(false);
            exact.setEnabled(true);
            go.setEnabled(true);
            showPage(0);
        });
        reset();
        query.setFocus();
    }
};
