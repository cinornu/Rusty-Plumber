#pragma once
#include "layout.h"

enum class SplitPreset {
    Single,
    Horizontal2,
    Vertical2,
    Horizontal3,
    LeftMainRight2,
    TopMainBottom2,
    Grid2x2,
};

class EmptyPane final : public QWidget {
    bool dropHover = false;
    Captions captions;

    void paintEvent(QPaintEvent *) override {
        QPainter p(this);
        p.setRenderHint(QPainter::Antialiasing);
        p.fillRect(rect(), QColor("#121925"));
        p.setPen(QPen(dropHover ? Theme::accent : QColor("#304152"), dropHover ? 2 : 1));
        p.drawRect(rect().adjusted(1, 1, -1, -1));
        const QRect inner = rect().adjusted(14, 14, -14, -14);
        if (inner.width() > 24 && inner.height() > 24) {
            if (dropHover)
                p.fillRect(inner, QColor(0x1b, 0x3b, 0x46, 160));
            QPen dash(dropHover ? Theme::accent : QColor("#3f5469"), 1.5, Qt::DashLine);
            p.setPen(dash);
            p.setBrush(Qt::NoBrush);
            p.drawRoundedRect(inner, 8, 8);
        }
    }
    void dragEnterEvent(QDragEnterEvent *event) override {
        if (SessionTabs::source(event)) {
            dropHover = true;
            update();
            event->acceptProposedAction();
        }
    }
    void dragMoveEvent(QDragMoveEvent *event) override {
        if (SessionTabs::source(event))
            event->acceptProposedAction();
    }
    void dragLeaveEvent(QDragLeaveEvent *) override {
        dropHover = false;
        update();
    }
    void dropEvent(QDropEvent *event) override {
        dropHover = false;
        update();
        if (auto from = SessionTabs::source(event))
            from->receiveSlot(this, event);
    }

  public:
    std::function<void(EmptyPane *)> closeRequested;
    std::function<void(EmptyPane *)> connectRequested;

    explicit EmptyPane(QWidget *parent = nullptr) : QWidget(parent) {
        setObjectName("emptySplitPane");
        setAcceptDrops(true);
        setMinimumSize(140, 100);

        auto root = new QVBoxLayout(this);
        root->setContentsMargins(20, 16, 20, 20);
        root->setSpacing(6);

        auto top = new QHBoxLayout;
        top->setContentsMargins(0, 0, 0, 0);
        top->addStretch(1);
        auto closeBtn = new QToolButton(this);
        closeBtn->setObjectName("closeEmptyPane");
        closeBtn->setText(QStringLiteral("×"));
        closeBtn->setAutoRaise(true);
        closeBtn->setFocusPolicy(Qt::NoFocus);
        closeBtn->setCursor(Qt::PointingHandCursor);
        captions.bind(closeBtn, QT_TRANSLATE_NOOP("UiText", "Close empty pane"), "toolTip");
        connect(closeBtn, &QToolButton::clicked, this, [this] {
            if (closeRequested)
                closeRequested(this);
        });
        top->addWidget(closeBtn);
        root->addLayout(top);

        root->addStretch(1);

        auto title = captions.bind(new QLabel(this), QT_TRANSLATE_NOOP("UiText", "Empty split pane"));
        title->setObjectName("emptyPaneTitle");
        title->setAlignment(Qt::AlignCenter);
        root->addWidget(title);

        auto hint = captions.bind(
            new QLabel(this),
            QT_TRANSLATE_NOOP("UiText", "Drag a tab from above and drop it here"));
        hint->setObjectName("emptyPaneHint");
        hint->setWordWrap(true);
        hint->setAlignment(Qt::AlignCenter);
        root->addWidget(hint);

        auto connectBtn =
            captions.bind(new QPushButton(this), QT_TRANSLATE_NOOP("UiText", "New SSH connection"));
        connectBtn->setObjectName("connectEmptyPane");
        connectBtn->setFlat(true);
        connectBtn->setAutoDefault(false);
        connectBtn->setFocusPolicy(Qt::NoFocus);
        connectBtn->setCursor(Qt::PointingHandCursor);
        connect(connectBtn, &QPushButton::clicked, this, [this] {
            if (connectRequested)
                connectRequested(this);
        });
        root->addSpacing(6);
        root->addWidget(connectBtn, 0, Qt::AlignHCenter);

        root->addStretch(1);
    }

    void retranslate() { captions.refresh(); }
};

class SplitCard final : public QAbstractButton {
    SplitPreset kind;
    bool active = false;
    bool hovered = false;

    static QVector<QRectF> layoutRects(SplitPreset preset, const QRectF &box) {
        const qreal gap = 4.0;
        const qreal x = box.x(), y = box.y(), w = box.width(), h = box.height();
        switch (preset) {
        case SplitPreset::Single:
            return {box};
        case SplitPreset::Horizontal2: {
            const qreal pw = (w - gap) / 2.0;
            return {QRectF(x, y, pw, h), QRectF(x + pw + gap, y, pw, h)};
        }
        case SplitPreset::Vertical2: {
            const qreal ph = (h - gap) / 2.0;
            return {QRectF(x, y, w, ph), QRectF(x, y + ph + gap, w, ph)};
        }
        case SplitPreset::Horizontal3: {
            const qreal pw = (w - gap * 2.0) / 3.0;
            return {QRectF(x, y, pw, h), QRectF(x + pw + gap, y, pw, h),
                    QRectF(x + (pw + gap) * 2.0, y, pw, h)};
        }
        case SplitPreset::LeftMainRight2: {
            const qreal pw = (w - gap) / 2.0;
            const qreal ph = (h - gap) / 2.0;
            return {QRectF(x, y, pw, h), QRectF(x + pw + gap, y, pw, ph),
                    QRectF(x + pw + gap, y + ph + gap, pw, ph)};
        }
        case SplitPreset::TopMainBottom2: {
            const qreal pw = (w - gap) / 2.0;
            const qreal ph = (h - gap) / 2.0;
            return {QRectF(x, y, w, ph), QRectF(x, y + ph + gap, pw, ph),
                    QRectF(x + pw + gap, y + ph + gap, pw, ph)};
        }
        case SplitPreset::Grid2x2: {
            const qreal pw = (w - gap) / 2.0;
            const qreal ph = (h - gap) / 2.0;
            return {QRectF(x, y, pw, ph), QRectF(x + pw + gap, y, pw, ph),
                    QRectF(x, y + ph + gap, pw, ph), QRectF(x + pw + gap, y + ph + gap, pw, ph)};
        }
        }
        return {box};
    }

  protected:
    void enterEvent(QEnterEvent *e) override {
        hovered = true;
        update();
        QAbstractButton::enterEvent(e);
    }
    void leaveEvent(QEvent *e) override {
        hovered = false;
        update();
        QAbstractButton::leaveEvent(e);
    }
    void paintEvent(QPaintEvent *) override {
        QPainter p(this);
        p.setRenderHint(QPainter::Antialiasing);

        const QRectF card = QRectF(rect()).adjusted(1.0, 1.0, -1.0, -1.0);
        const QColor bg = hovered   ? QColor("#24394c")
                          : active  ? QColor("#1e3342")
                                    : QColor("#16212e");
        const QColor border = hovered  ? Theme::accent
                              : active ? QColor("#4aa896")
                                       : QColor("#304254");
        p.setPen(QPen(border, hovered || active ? 1.4 : 1.0));
        p.setBrush(bg);
        p.drawRoundedRect(card, 6.0, 6.0);

        const QRectF preview(card.x() + 10.0, card.y() + 9.0, card.width() - 20.0, 44.0);
        const QColor paneFill = hovered  ? QColor("#224954")
                                : active ? QColor("#1b3a44")
                                         : QColor("#101824");
        const QColor panePen = hovered  ? Theme::accent
                               : active ? QColor("#5bc9b0")
                                        : QColor("#4c6178");
        p.setPen(QPen(panePen, 1.2));
        p.setBrush(paneFill);
        for (const QRectF &r : layoutRects(kind, preview))
            p.drawRoundedRect(r, 3.0, 3.0);

        p.setPen(hovered || active ? QColor("#edf6ff") : QColor("#b8c8d8"));
        QFont f = font();
        f.setPointSize(9);
        f.setWeight(active ? QFont::DemiBold : QFont::Normal);
        p.setFont(f);
        const QRectF labelRect(card.x() + 4.0, preview.bottom() + 4.0, card.width() - 8.0,
                               card.bottom() - preview.bottom() - 6.0);
        p.drawText(labelRect, Qt::AlignCenter, text());
    }

  public:
    SplitCard(SplitPreset preset, const QString &label, const QString &objName,
              QWidget *parent = nullptr)
        : QAbstractButton(parent), kind(preset) {
        setObjectName(objName);
        setText(label);
        setAccessibleName(label);
        setCursor(Qt::PointingHandCursor);
        setFixedSize(116, 80);
    }
    SplitPreset preset() const { return kind; }
    void setActivePreset(bool value) {
        if (active != value) {
            active = value;
            update();
        }
    }
};

class SplitPicker final : public QFrame {
    QList<SplitCard *> cards;

  public:
    std::function<void(SplitPreset)> chosen;

    explicit SplitPicker(QWidget *parent = nullptr)
        : QFrame(parent, Qt::Popup | Qt::FramelessWindowHint) {
        setObjectName("splitLayoutPopup");
        setAttribute(Qt::WA_StyledBackground, true);

        auto root = new QVBoxLayout(this);
        root->setContentsMargins(12, 10, 12, 12);
        root->setSpacing(8);

        auto title = new QLabel(UiText::tr("Split layout"), this);
        title->setObjectName("splitPopupTitle");
        root->addWidget(title);

        auto hint = new QLabel(UiText::tr("Drag a tab into an empty pane after splitting"), this);
        hint->setObjectName("splitPopupHint");
        root->addWidget(hint);

        auto grid = new QGridLayout;
        grid->setSpacing(8);
        struct Entry {
            SplitPreset preset;
            const char *name;
            const char *obj;
        };
        static const Entry entries[] = {
            {SplitPreset::Horizontal2, QT_TRANSLATE_NOOP("UiText", "2 Columns"), "splitPreset_h2"},
            {SplitPreset::Vertical2, QT_TRANSLATE_NOOP("UiText", "2 Rows"), "splitPreset_v2"},
            {SplitPreset::Horizontal3, QT_TRANSLATE_NOOP("UiText", "3 Columns"), "splitPreset_h3"},
            {SplitPreset::LeftMainRight2, QT_TRANSLATE_NOOP("UiText", "1 Left · 2 Right"),
             "splitPreset_l1r2"},
            {SplitPreset::TopMainBottom2, QT_TRANSLATE_NOOP("UiText", "1 Top · 2 Bottom"),
             "splitPreset_t1b2"},
            {SplitPreset::Grid2x2, QT_TRANSLATE_NOOP("UiText", "2×2 Grid"), "splitPreset_grid2x2"},
        };
        for (int i = 0; i < 6; ++i) {
            const auto &e = entries[i];
            auto card = new SplitCard(e.preset, UiText::tr(e.name), QString::fromLatin1(e.obj), this);
            connect(card, &QAbstractButton::clicked, this, [this, preset = e.preset] {
                hide();
                if (chosen)
                    chosen(preset);
            });
            cards.append(card);
            grid->addWidget(card, i / 3, i % 3);
        }
        root->addLayout(grid);
        adjustSize();
    }

    void showBelow(QWidget *anchor, SplitPreset active) {
        for (auto card : cards)
            card->setActivePreset(card->preset() == active);
        adjustSize();
        QPoint pos;
        if (anchor && anchor->isVisible()) {
            pos = anchor->mapToGlobal(QPoint(0, anchor->height() + 4));
        } else if (auto pw = parentWidget()) {
            pos = pw->mapToGlobal(QPoint((pw->width() - width()) / 2, 48));
        }
        auto screen = QGuiApplication::screenAt(pos);
        if (!screen)
            screen = QGuiApplication::primaryScreen();
        if (screen) {
            const QRect area = screen->availableGeometry();
            pos.setX(qBound(area.left(), pos.x(), qMax(area.left(), area.right() - width() + 1)));
            pos.setY(qBound(area.top(), pos.y(), qMax(area.top(), area.bottom() - height() + 1)));
        }
        move(pos);
        show();
        raise();
    }
};
