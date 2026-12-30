#pragma once
#include "dialogs.h"

class SessionTabs final : public NoWheelTabBar {
    static constexpr auto mime = "application/x-rusty-plumber-tab";
    struct TabData final : QMimeData {
        QPointer<SessionTabs> owner;
        explicit TabData(SessionTabs *bar) : owner(bar) { setData(mime, QByteArray("1")); }
    };
    int pressed = -1;
    int deferredClick = -1;
    QPoint start;
    bool cancelled = false;
    QPointer<SessionTabs> destination;
    QPointer<QWidget> dropSlot;

  public:
    bool dragging = false;
    std::function<QPointer<QWidget>(int)> tabTarget;
    std::function<int(QWidget *)> tabIndexOf;
    std::function<bool(int)> shouldDeferSwitch;
    std::function<void(int, bool)> preview;
    std::function<void(int, SessionTabs *, QPoint)> moveTabTo;
    std::function<void(int, QWidget *)> moveTabToSlot;
    SessionTabs() {
        setDrawBase(false);
        setObjectName("sessionTabs");
        setContextMenuPolicy(Qt::CustomContextMenu);
        setTabsClosable(true);
        setExpanding(false);
        setElideMode(Qt::ElideMiddle);
        setUsesScrollButtons(true);
        setAcceptDrops(true);
    }
    static SessionTabs *source(const QDropEvent *event) {
        auto bar = dynamic_cast<SessionTabs *>(event->source());
        if (auto data = dynamic_cast<const TabData *>(event->mimeData()))
            bar = data->owner;
        return bar && bar->dragging && event->mimeData()->hasFormat(mime) ? bar : nullptr;
    }
    void receive(QDropEvent *event) {
        if (auto from = source(event)) {
            from->destination = this;
            event->setDropAction(Qt::MoveAction);
            event->accept();
        }
    }
    void receiveSlot(QWidget *slot, QDropEvent *event) {
        if (auto from = source(event); from && slot) {
            from->dropSlot = slot;
            event->setDropAction(Qt::MoveAction);
            event->accept();
        }
    }

  protected:
    void paintEvent(QPaintEvent *event) override {
        {
            QPainter painter(this);
            for (int i = 0; i < count(); ++i) {
                const auto area = tabRect(i);
                if (!area.intersects(event->rect()))
                    continue;
                bool selected = i == currentIndex();
                auto color = tabData(i).value<QColor>();
                painter.fillRect(area, selected ? QColor("#121925") : QColor("#1b2634"));
                if (color.isValid()) {
                    painter.fillRect(area.left(), area.top(), 3, area.height(), color);
                    color.setAlpha(selected ? 110 : 76);
                    painter.fillRect(area, color);
                }
            }
        }
        QTabBar::paintEvent(event);
    }
    void mousePressEvent(QMouseEvent *e) override {
        deferredClick = -1;
        pressed = e->button() == Qt::LeftButton ? tabAt(e->pos()) : -1;
        if (pressed >= 0 &&
            (tabData(pressed).toString() == "locked" || tabData(pressed).toString() == "home"))
            pressed = -1;
        start = e->pos();
        if (pressed >= 0 && pressed != currentIndex() && shouldDeferSwitch &&
            shouldDeferSwitch(pressed)) {
            bool onTabButton = false;
            for (auto side : {QTabBar::LeftSide, QTabBar::RightSide}) {
                if (auto btn = tabButton(pressed, side);
                    btn && btn->isVisible() && btn->geometry().contains(e->pos())) {
                    onTabButton = true;
                    break;
                }
            }
            if (!onTabButton) {
                deferredClick = pressed;
                e->accept();
                return;
            }
        }
        QTabBar::mousePressEvent(e);
    }
    void mouseMoveEvent(QMouseEvent *e) override {
        if (pressed < 0 || pressed >= count() || !(e->buttons() & Qt::LeftButton) ||
            (e->pos() - start).manhattanLength() < QApplication::startDragDistance()) {
            QTabBar::mouseMoveEvent(e);
            return;
        }
        deferredClick = -1;
        const int index = std::exchange(pressed, -1);
        const QPointer<QWidget> dragged = tabTarget ? tabTarget(index) : QPointer<QWidget>();
        if (tabTarget && !dragged)
            return;
        auto drag = new QDrag(this);
        drag->setMimeData(new TabData(this));
        drag->setPixmap(grab(tabRect(index)));
        drag->setHotSpot(start - tabRect(index).topLeft());
        destination.clear();
        dropSlot.clear();
        cancelled = false;
        dragging = true;
        if (preview)
            preview(index, true);
        QPointer<SessionTabs> guard(this);
        qApp->installEventFilter(this);
        const auto action = drag->exec(Qt::MoveAction);
        if (!guard)
            return;
        qApp->removeEventFilter(this);
        dragging = false;
        const int currentIdx =
            (tabTarget && tabIndexOf) ? (dragged ? tabIndexOf(dragged) : -1) : index;
        if (preview && currentIdx >= 0 && currentIdx < count())
            preview(currentIdx, false);
        if (!cancelled && dropSlot && moveTabToSlot && currentIdx >= 0 &&
            currentIdx < count() && tabData(currentIdx).toString() != "locked" &&
            tabData(currentIdx).toString() != "home") {
            moveTabToSlot(currentIdx, dropSlot);
        } else if (!cancelled && destination != this && moveTabTo && currentIdx >= 0 &&
                   currentIdx < count() && tabData(currentIdx).toString() != "locked" &&
                   tabData(currentIdx).toString() != "home" &&
                   (destination || action == Qt::IgnoreAction)) {
            moveTabTo(currentIdx, destination, QCursor::pos());
        }
    }
    bool eventFilter(QObject *object, QEvent *event) override {
        if (dragging &&
            (event->type() == QEvent::KeyPress || event->type() == QEvent::ShortcutOverride) &&
            static_cast<QKeyEvent *>(event)->key() == Qt::Key_Escape)
            cancelled = true;
        return QTabBar::eventFilter(object, event);
    }
    void mouseReleaseEvent(QMouseEvent *e) override {
        pressed = -1;
        const int pending = std::exchange(deferredClick, -1);
        if (pending >= 0 && e->button() == Qt::LeftButton && tabAt(e->pos()) == pending) {
            setCurrentIndex(pending);
            e->accept();
            return;
        }
        QTabBar::mouseReleaseEvent(e);
    }
    void dragEnterEvent(QDragEnterEvent *event) override {
        if (source(event))
            event->acceptProposedAction();
    }
    void dropEvent(QDropEvent *event) override { receive(event); }
};

struct Layout {
    QSplitter *outer, *left;
    QTabWidget *book;
    QListWidget *history, *favorites;
    QStackedWidget *files, *pages;
    SessionTabs *tabs;
    QToolBar *tools;
    QToolButton *dock;
};

inline Layout buildLayout(QMainWindow &w, Captions &captions, const QList<QAction *> &actions) {
    captions.bind(w.menuBar()->addMenu(QString()), QT_TRANSLATE_NOOP("UiText", "Session"), "title")
        ->addActions(actions.mid(0, 4));
    captions.bind(w.menuBar()->addMenu(QString()), QT_TRANSLATE_NOOP("UiText", "View"), "title")
        ->addActions(actions.mid(4, 4));
    auto bar =
        captions.bind(w.addToolBar(QString()), QT_TRANSLATE_NOOP("UiText", "Shortcuts"), "windowTitle");
    bar->setToolButtonStyle(Qt::ToolButtonTextBesideIcon);
    bar->setIconSize({16, 16});
    bar->addActions(actions.mid(0, 3));
    bar->addSeparator();
    bar->addActions(actions.mid(3, 5));
    bar->addSeparator();
    bar->addActions(actions.mid(8));
    bar->widgetForAction(actions.first())->setObjectName("connect");
    if (actions.size() > 7)
        if (auto *splitWidget = bar->widgetForAction(actions.at(7)))
            splitWidget->setObjectName("splitView");
    auto outer = new QSplitter(Qt::Horizontal);
    auto left = new QSplitter(Qt::Vertical);
    outer->setObjectName("workspace");
    left->setObjectName("sidebar");
    outer->setHandleWidth(1);
    left->setHandleWidth(1);
    w.setCentralWidget(outer);
    outer->addWidget(left);
    auto book = new TabPanel;
    book->setObjectName("sessions");
    book->tabBar()->setExpanding(false);
    book->tabBar()->setDrawBase(false);
    auto history = new QListWidget, favorites = new QListWidget;
    book->addTab(history, UiText::tr("History"));
    book->addTab(favorites, UiText::tr("Favorites"));
    for (auto list : {history, favorites}) {
        list->setContextMenuPolicy(Qt::CustomContextMenu);
        captions.bind(list,
                      QT_TRANSLATE_NOOP("UiText", "Double-click to connect · Right-click to manage"),
                      "toolTip");
    }
    auto files = new QStackedWidget;
    files->setObjectName("files");
    auto pages = new QStackedWidget;
    pages->setObjectName("terminal");
    auto tabs = new SessionTabs;
    auto right = new QWidget;
    auto column = new QVBoxLayout(right);
    column->setContentsMargins(0, 0, 0, 0);
    column->setSpacing(0);
    auto header = new QHBoxLayout;
    auto dock = new QToolButton;
    dock->setObjectName("dock");
    captions.bind(dock, QT_TRANSLATE_NOOP("UiText", "Dock"));
    captions.bind(dock, QT_TRANSLATE_NOOP("UiText", "Return the session to its original window"),
                  "toolTip");
    dock->hide();
    header->addWidget(tabs, 1);
    header->addWidget(dock);
    column->addLayout(header);
    column->addWidget(pages, 1);
    left->addWidget(book);
    left->addWidget(files);
    outer->addWidget(right);
    outer->setChildrenCollapsible(false);
    left->setChildrenCollapsible(false);
    left->setSizes({235, 435});
    outer->setSizes({320, 800});
    outer->setStretchFactor(1, 1);
    return {outer, left, book, history, favorites, files, pages, tabs, bar, dock};
}

inline void fillTabColors(QMenu *menu, QColor current, std::function<void(QColor)> apply) {
    struct Tag {
        const char *name;
        QRgb rgb;
    };
    static const Tag tags[] = {
        {QT_TRANSLATE_NOOP("UiText", "Red"), 0xff646e},
        {QT_TRANSLATE_NOOP("UiText", "Orange"), 0xff9651},
        {QT_TRANSLATE_NOOP("UiText", "Yellow"), 0xf6cc4a},
        {QT_TRANSLATE_NOOP("UiText", "Green"), 0x45d785},
        {QT_TRANSLATE_NOOP("UiText", "Teal"), 0x34cfce},
        {QT_TRANSLATE_NOOP("UiText", "Blue"), 0x529aff},
        {QT_TRANSLATE_NOOP("UiText", "Purple"), 0xb487ff},
        {QT_TRANSLATE_NOOP("UiText", "Pink"), 0xff78bd},
    };
    for (const auto &tag : tags) {
        const auto color = QColor::fromRgb(tag.rgb);
        QPixmap swatch(14, 14);
        swatch.fill(color);
        auto action =
            menu->addAction(QIcon(swatch), UiText::tr(tag.name), [apply, color] { apply(color); });
        action->setCheckable(true);
        action->setChecked(current == color);
    }
    menu->addSeparator();
    auto reset = menu->addAction(UiText::tr("Default color"), [apply] { apply({}); });
    reset->setCheckable(true);
    reset->setChecked(!current.isValid());
}
