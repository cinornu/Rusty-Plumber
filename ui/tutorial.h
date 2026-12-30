#pragma once
#include "theme.h"
#include "i18n.h"
#include <cmath>

class TutorialOverlay final : public QWidget {
    QPointer<QMainWindow> host;
    QPointer<QAction> securityAction;
    QPointer<QWidget> filesPane;
    QPointer<QToolButton> vaultButton;
    QPointer<QLabel> statusLabel;
    QFrame *headerCard = nullptr;
    QLabel *headerTitle = nullptr;
    QLabel *headerSub = nullptr;
    QPushButton *closeButton = nullptr;

    struct MenuItemBox {
        QString label;
        QRectF rect;
        bool muted = false;
        bool selected = false;
    };

    struct LayoutGeometry {
        QRectF secTabRect;
        QRectF menuRect;
        QVector<QLineF> menuSeps;
        QVector<MenuItemBox> menuItems;
        QRectF sshRect;
        QRectF aiPillRect;
        QRectF sftpRect;
        QPointF lockCenter;
        qreal lockRadius = 22.0;
        bool drawDemoLock = false;
        QRectF card1, card2, card3, card4;
    };

    QSizeF measureCard(const QString &title, const QString &body, qreal maxW) const {
        QFont tf = font();
        tf.setPointSizeF(10.5);
        tf.setWeight(QFont::Bold);
        QFont bf = font();
        bf.setPointSizeF(10.0);
        const QFontMetricsF tfm(tf);
        const QFontMetricsF bfm(bf);
        const qreal innerW = qMax<qreal>(160.0, maxW - 32.0);
        const qreal titleW = tfm.horizontalAdvance(title) + 30.0;
        const QRectF bodyBounds =
            bfm.boundingRect(QRectF(0, 0, innerW, 400.0), Qt::TextWordWrap, body);
        const qreal w = qBound<qreal>(210.0, qMax(titleW, bodyBounds.width()) + 32.0, maxW);
        const QRectF finalBody =
            bfm.boundingRect(QRectF(0, 0, w - 32.0, 400.0), Qt::TextWordWrap, body);
        const qreal h = 14.0 + qMax<qreal>(22.0, tfm.height()) + 8.0 + finalBody.height() + 14.0;
        return {w, h};
    }

    LayoutGeometry computeLayout() const {
        LayoutGeometry g;
        const qreal W = width(), H = height();

        QFont mf = font();
        mf.setPointSizeF(10.0);
        const QFontMetricsF mfm(mf);

        QRect secLocal;
        if (host && host->menuBar() && host->menuBar()->isVisible() && securityAction) {
            const QRect ag = host->menuBar()->actionGeometry(securityAction);
            if (!ag.isEmpty())
                secLocal = QRect(host->menuBar()->mapTo(this, ag.topLeft()), ag.size());
        }
        if (secLocal.isEmpty())
            secLocal = QRect(104, 4, 48, 24);
        g.secTabRect = QRectF(secLocal).adjusted(-2.0, 0.0, 2.0, 0.0);

        struct RawItem {
            bool isSep;
            QString text;
            bool muted;
            bool selected;
            int tag; // 1 = SSH, 2 = AI, 3 = MCP
        };
        const QVector<RawItem> entries = {
            {false, UiText::tr("Host keys"), false, false, 0},
            {true, {}, false, false, 0},
            {false, UiText::tr("SSH accounts"), false, true, 1},
            {false, UiText::tr("Change master password"), true, false, 0},
            {false, UiText::tr("Delete master password"), true, false, 0},
            {false, UiText::tr("Lock now"), true, false, 0},
            {true, {}, false, false, 0},
            {false, UiText::tr("AI sharing"), false, false, 2},
            {false, UiText::tr("MCP JSON setup…"), false, false, 3},
        };
        qreal maxLabelW = 0.0;
        for (const auto &e : entries)
            if (!e.isSep)
                maxLabelW = qMax(maxLabelW, mfm.horizontalAdvance(e.text));
        const qreal menuW = qMax<qreal>(188.0, maxLabelW + 40.0);
        const qreal itemH = qMax<qreal>(28.0, mfm.height() + 10.0);
        const qreal sepH = 9.0;
        const qreal padY = 6.0;
        qreal menuH = padY * 2.0;
        for (const auto &e : entries)
            menuH += e.isSep ? sepH : itemH;

        const qreal menuX = qBound<qreal>(6.0, g.secTabRect.left(), qMax<qreal>(6.0, W - menuW - 6.0));
        const qreal menuY = g.secTabRect.bottom() + 1.0;
        g.menuRect = QRectF(menuX, menuY, menuW, menuH);

        qreal cy = menuY + padY;
        QRectF aiTop, aiBot;
        for (const auto &e : entries) {
            if (e.isSep) {
                const qreal sy = cy + sepH * 0.5;
                g.menuSeps.append(QLineF(menuX + 8.0, sy, menuX + menuW - 8.0, sy));
                cy += sepH;
            } else {
                const QRectF box(menuX + 4.0, cy, menuW - 8.0, itemH);
                g.menuItems.append({e.text, box, e.muted, e.selected});
                if (e.tag == 1)
                    g.sshRect = box;
                else if (e.tag == 2)
                    aiTop = box;
                else if (e.tag == 3)
                    aiBot = box;
                cy += itemH;
            }
        }
        g.aiPillRect = QRectF(aiTop.left() - 5.0, aiTop.top() - 3.0, aiTop.width() + 10.0,
                              aiBot.bottom() - aiTop.top() + 6.0);

        if (filesPane && filesPane->isVisible()) {
            const QRect fr(filesPane->mapTo(this, QPoint(0, 0)), filesPane->size());
            g.sftpRect = QRectF(fr.intersected(rect())).adjusted(2.0, 2.0, -2.0, -2.0);
        } else {
            g.sftpRect = QRectF(6.0, H * 0.45, qMin<qreal>(300.0, W * 0.28), H * 0.48);
        }

        if (vaultButton && vaultButton->isVisible()) {
            g.lockCenter = QPointF(vaultButton->mapTo(this, vaultButton->rect().center()));
            g.drawDemoLock = false;
        } else if (statusLabel && statusLabel->isVisible()) {
            const QPoint stLeft = statusLabel->mapTo(this, QPoint(0, statusLabel->height() / 2));
            g.lockCenter = QPointF(stLeft.x() - 22.0, stLeft.y());
            g.drawDemoLock = true;
        } else {
            g.lockCenter = QPointF(W - 88.0, H - 16.0);
            g.drawDemoLock = true;
        }
        g.lockRadius = 21.0;

        const qreal maxCardW = qBound<qreal>(230.0, W * 0.30, 355.0);
        const auto s1 = measureCard(
            UiText::tr("SSH accounts"),
            UiText::tr("Manage your master password and automatic sign-in under SSH accounts."),
            maxCardW);
        const auto s2 = measureCard(
            UiText::tr("AI sharing · MCP JSON setup"),
            UiText::tr("Share session output read-only with multiple AI models via MCP."),
            maxCardW);
        const auto s3 = measureCard(
            UiText::tr("Master password lock"),
            UiText::tr("Immediately lock and unlock once a master password is set."),
            maxCardW);
        const auto s4 = measureCard(
            UiText::tr("SFTP file panel"),
            UiText::tr("Upload and download files via SFTP."),
            qMin<qreal>(maxCardW, 310.0));

        const qreal menuRightX = qMin<qreal>(g.menuRect.right() + 56.0, W - s1.width() - 16.0);
        const qreal c1Y = qMax<qreal>(g.menuRect.top() + 8.0, g.sshRect.center().y() - s1.height() * 0.38);
        g.card1 = QRectF(qMax<qreal>(12.0, menuRightX), c1Y, s1.width(), s1.height());

        const qreal c2Y =
            qMax<qreal>(g.card1.bottom() + 16.0, g.aiPillRect.center().y() - s2.height() * 0.35);
        const qreal c2X = qBound<qreal>(12.0, g.menuRect.right() + 56.0, qMax<qreal>(12.0, W - s2.width() - 16.0));
        g.card2 = QRectF(c2X, c2Y, s2.width(), s2.height());

        const qreal c4X = qBound<qreal>(12.0, g.sftpRect.right() + 56.0, qMax<qreal>(12.0, W - s4.width() - 16.0));
        qreal c4Y = g.sftpRect.center().y() - s4.height() * 0.5;
        c4Y = qBound<qreal>(g.card2.bottom() + 18.0, c4Y, qMax<qreal>(g.card2.bottom() + 18.0, H - s4.height() - 48.0));
        g.card4 = QRectF(c4X, c4Y, s4.width(), s4.height());

        const qreal c3X =
            qBound<qreal>(12.0, g.lockCenter.x() - s3.width() - 36.0, qMax<qreal>(12.0, W - s3.width() - 24.0));
        const qreal c3Y =
            qBound<qreal>(12.0, g.lockCenter.y() - g.lockRadius - s3.height() - 56.0,
                   qMax<qreal>(12.0, H - s3.height() - 48.0));
        g.card3 = QRectF(c3X, c3Y, s3.width(), s3.height());

        return g;
    }

    void positionHeader() {
        if (!headerCard)
            return;
        headerCard->adjustSize();
        const int margin = 22;
        const int topOffset =
            (host && host->menuBar() && host->menuBar()->isVisible()) ? host->menuBar()->height() + 18 : 24;
        const int x = qMax(margin, width() - headerCard->width() - margin);
        headerCard->move(x, topOffset);
    }

    static void drawCurvedArrow(QPainter &p, QPointF p0, QPointF p1, QPointF p2) {
        QPainterPath path;
        path.moveTo(p0);
        path.quadTo(p1, p2);
        p.setBrush(Qt::NoBrush);
        p.setPen(QPen(QColor(8, 13, 21, 185), 5.0, Qt::SolidLine, Qt::RoundCap, Qt::RoundJoin));
        p.drawPath(path);
        p.setPen(QPen(Theme::accent, 2.4, Qt::SolidLine, Qt::RoundCap, Qt::RoundJoin));
        p.drawPath(path);

        const qreal dx = p2.x() - p1.x();
        const qreal dy = p2.y() - p1.y();
        const qreal angle = std::atan2(dy, dx);
        const qreal headLen = 11.5;
        const qreal spread = 0.47; // ~27 deg
        QPolygonF head;
        head << p2
             << QPointF(p2.x() - headLen * std::cos(angle - spread),
                        p2.y() - headLen * std::sin(angle - spread))
             << QPointF(p2.x() - headLen * std::cos(angle + spread),
                        p2.y() - headLen * std::sin(angle + spread));
        p.setPen(Qt::NoPen);
        p.setBrush(Theme::accent);
        p.drawPolygon(head);
    }

    void drawCallout(QPainter &p, const QRectF &box, int number, const QString &title,
                     const QString &body) const {
        p.setPen(Qt::NoPen);
        p.setBrush(QColor(0, 0, 0, 125));
        p.drawRoundedRect(box.translated(3.0, 4.0), 9.0, 9.0);

        p.setBrush(QColor(22, 34, 48, 246));
        p.setPen(QPen(QColor(105, 223, 191, 225), 1.6));
        p.drawRoundedRect(box, 9.0, 9.0);

        const QPointF badgeCenter(box.left() + 26.0, box.top() + 24.0);
        p.setPen(Qt::NoPen);
        p.setBrush(Theme::accent);
        p.drawEllipse(badgeCenter, 10.5, 10.5);

        QFont nf = font();
        nf.setPointSizeF(9.5);
        nf.setWeight(QFont::Bold);
        p.setFont(nf);
        p.setPen(QColor(14, 24, 34));
        p.drawText(QRectF(badgeCenter.x() - 11.0, badgeCenter.y() - 11.0, 22.0, 22.0),
                   Qt::AlignCenter, QString::number(number));

        QFont tf = font();
        tf.setPointSizeF(10.5);
        tf.setWeight(QFont::Bold);
        p.setFont(tf);
        p.setPen(Theme::accent);
        const QFontMetricsF tfm(tf);
        const QRectF titleRect(box.left() + 44.0, box.top() + 13.0, box.width() - 56.0,
                               qMax<qreal>(22.0, tfm.height()));
        p.drawText(titleRect, Qt::AlignVCenter | Qt::AlignLeft, title);

        QFont bf = font();
        bf.setPointSizeF(10.0);
        p.setFont(bf);
        p.setPen(QColor("#edf6ff"));
        const QRectF bodyRect(box.left() + 16.0, titleRect.bottom() + 6.0, box.width() - 32.0,
                              box.bottom() - titleRect.bottom() - 14.0);
        p.drawText(bodyRect, Qt::AlignLeft | Qt::AlignTop | Qt::TextWordWrap, body);
    }

  protected:
    bool focusNextPrevChild(bool) override { return false; }
    bool event(QEvent *e) override {
        if (e->type() == QEvent::ShortcutOverride) {
            e->accept();
            return true;
        }
        return QWidget::event(e);
    }
    bool eventFilter(QObject *obj, QEvent *ev) override {
        if (obj == host && ev->type() == QEvent::Resize) {
            setGeometry(host->rect());
            positionHeader();
            update();
        }
        return QWidget::eventFilter(obj, ev);
    }
    void keyPressEvent(QKeyEvent *e) override {
        if (e->key() == Qt::Key_Escape) {
            e->accept();
            dismiss();
            return;
        }
        e->accept();
    }
    void mousePressEvent(QMouseEvent *e) override { e->accept(); }
    void mouseReleaseEvent(QMouseEvent *e) override { e->accept(); }
    void mouseDoubleClickEvent(QMouseEvent *e) override { e->accept(); }
    void wheelEvent(QWheelEvent *e) override { e->accept(); }

    void paintEvent(QPaintEvent *) override {
        QPainter p(this);
        p.setRenderHint(QPainter::Antialiasing);
        const auto g = computeLayout();

        // 1) Semi-transparent dark scrim with crisp vector spotlight cutouts
        QPainterPath scrim;
        scrim.setFillRule(Qt::OddEvenFill);
        scrim.addRect(QRectF(rect()));

        QPainterPath securityCutout;
        securityCutout.addRect(g.secTabRect);
        securityCutout.addRoundedRect(g.menuRect.adjusted(-2.0, -2.0, 2.0, 2.0), 5.0, 5.0);
        scrim.addPath(securityCutout.simplified());

        if (!g.sftpRect.isEmpty())
            scrim.addRoundedRect(g.sftpRect, 6.0, 6.0);
        scrim.addEllipse(g.lockCenter, g.lockRadius, g.lockRadius);

        p.setPen(Qt::NoPen);
        p.setBrush(QColor(8, 13, 21, 168));
        p.drawPath(scrim);

        // 2) Draw simulated open "Security" menu right beneath the Security menu item
        p.setPen(Qt::NoPen);
        p.setBrush(QColor(48, 71, 91));
        p.drawRect(g.secTabRect);
        QFont mf = font();
        mf.setPointSizeF(10.0);
        p.setFont(mf);
        p.setPen(QColor("#edf6ff"));
        p.drawText(g.secTabRect, Qt::AlignCenter, UiText::tr("Security"));

        p.setPen(Qt::NoPen);
        p.setBrush(QColor(0, 0, 0, 115));
        p.drawRoundedRect(g.menuRect.translated(3.0, 4.0), 5.0, 5.0);
        p.setBrush(QColor("#1b2634"));
        p.setPen(QPen(QColor("#405162"), 1.0));
        p.drawRoundedRect(g.menuRect, 4.0, 4.0);

        p.setPen(QPen(QColor("#354657"), 1.0));
        for (const auto &sep : g.menuSeps)
            p.drawLine(sep);

        for (const auto &item : g.menuItems) {
            if (item.selected) {
                p.setPen(Qt::NoPen);
                p.setBrush(QColor(42, 68, 88));
                p.drawRoundedRect(item.rect, 3.0, 3.0);
            }
            p.setPen(item.muted ? QColor("#8ea0b2") : QColor("#e8f1fa"));
            p.drawText(item.rect.adjusted(14.0, 0.0, -8.0, 0.0), Qt::AlignVCenter | Qt::AlignLeft,
                       item.label);
        }

        // 3) Draw demo lock icon in the status bar spotlight if vault is not yet initialized
        if (g.drawDemoLock) {
            const QPixmap pm = toolIcon(Tool::Lock).pixmap(QSize(16, 16), devicePixelRatioF());
            p.drawPixmap(QPointF(g.lockCenter.x() - 8.0, g.lockCenter.y() - 8.0), pm);
        }

        // 4) Draw spotlight highlight borders
        p.setBrush(Qt::NoBrush);
        p.setPen(QPen(Theme::accent, 2.2));
        p.drawRoundedRect(g.sshRect.adjusted(-1.5, -1.0, 1.5, 1.0), 4.5, 4.5);

        const qreal pillR = g.aiPillRect.height() * 0.5;
        p.setPen(QPen(QColor(105, 223, 191, 80), 5.0));
        p.drawRoundedRect(g.aiPillRect.adjusted(-1.5, -1.5, 1.5, 1.5), pillR + 1.5, pillR + 1.5);
        p.setPen(QPen(Theme::accent, 2.4));
        p.drawRoundedRect(g.aiPillRect, pillR, pillR);

        p.setPen(QPen(QColor(105, 223, 191, 85), 5.0));
        p.drawEllipse(g.lockCenter, g.lockRadius + 1.5, g.lockRadius + 1.5);
        p.setPen(QPen(Theme::accent, 2.3));
        p.drawEllipse(g.lockCenter, g.lockRadius, g.lockRadius);

        if (!g.sftpRect.isEmpty()) {
            p.setPen(QPen(Theme::accent, 2.3));
            p.drawRoundedRect(g.sftpRect, 6.0, 6.0);
        }

        // 5) Draw 4 callout cards and curved arrows
        drawCallout(
            p, g.card1, 1, UiText::tr("SSH accounts"),
            UiText::tr("Manage your master password and automatic sign-in under SSH accounts."));
        drawCurvedArrow(
            p, QPointF(g.card1.left() - 4.0, g.card1.center().y() - 4.0),
            QPointF((g.card1.left() + g.sshRect.right()) * 0.5, g.sshRect.center().y() + 8.0),
            QPointF(g.sshRect.right() + 7.0, g.sshRect.center().y()));

        drawCallout(
            p, g.card2, 2, UiText::tr("AI sharing · MCP JSON setup"),
            UiText::tr("Share session output read-only with multiple AI models via MCP."));
        drawCurvedArrow(
            p, QPointF(g.card2.left() - 4.0, g.card2.center().y() - 4.0),
            QPointF((g.card2.left() + g.aiPillRect.right()) * 0.5, g.aiPillRect.center().y() + 18.0),
            QPointF(g.aiPillRect.right() + 7.0, g.aiPillRect.center().y() + 2.0));

        drawCallout(
            p, g.card3, 3, UiText::tr("Master password lock"),
            UiText::tr("Immediately lock and unlock once a master password is set."));
        drawCurvedArrow(
            p, QPointF(g.card3.right() - 44.0, g.card3.bottom() + 4.0),
            QPointF(g.lockCenter.x() - 18.0, (g.card3.bottom() + g.lockCenter.y()) * 0.5),
            QPointF(g.lockCenter.x() - 3.0, g.lockCenter.y() - g.lockRadius - 6.0));

        if (!g.sftpRect.isEmpty()) {
            drawCallout(p, g.card4, 4, UiText::tr("SFTP file panel"),
                        UiText::tr("Upload and download files via SFTP."));
            drawCurvedArrow(
                p, QPointF(g.card4.left() - 4.0, g.card4.center().y()),
                QPointF((g.card4.left() + g.sftpRect.right()) * 0.5, g.card4.center().y()),
                QPointF(g.sftpRect.right() + 7.0, g.card4.center().y()));
        }
    }

  public:
    std::function<void()> closed;

    TutorialOverlay(QMainWindow *window, QAction *security, QWidget *files, QToolButton *vault,
                    QLabel *status)
        : QWidget(window), host(window), securityAction(security), filesPane(files),
          vaultButton(vault), statusLabel(status) {
        setObjectName("tutorialOverlay");
        setFocusPolicy(Qt::StrongFocus);
        setAttribute(Qt::WA_StyledBackground, false);
        setGeometry(window->rect());
        window->installEventFilter(this);

        headerCard = new QFrame(this);
        headerCard->setObjectName("tutorialHeaderCard");
        headerCard->setAttribute(Qt::WA_StyledBackground, true);
        auto row = new QHBoxLayout(headerCard);
        row->setContentsMargins(14, 10, 12, 10);
        row->setSpacing(14);

        auto textCol = new QVBoxLayout;
        textCol->setContentsMargins(0, 0, 0, 0);
        textCol->setSpacing(2);
        headerTitle = new QLabel(UiText::tr("Rusty Plumber Quick Guide"), headerCard);
        headerTitle->setObjectName("tutorialHeaderTitle");
        headerSub = new QLabel(UiText::tr("Press Esc or the button on the right to close"), headerCard);
        headerSub->setObjectName("tutorialHeaderSub");
        textCol->addWidget(headerTitle);
        textCol->addWidget(headerSub);
        row->addLayout(textCol);

        closeButton = new QPushButton(UiText::tr("Close guide"), headerCard);
        closeButton->setObjectName("tutorialCloseButton");
        closeButton->setCursor(Qt::PointingHandCursor);
        closeButton->setAutoDefault(false);
        connect(closeButton, &QPushButton::clicked, this, [this] { dismiss(); });
        row->addWidget(closeButton, 0, Qt::AlignVCenter);

        positionHeader();
        show();
        raise();
        setFocus();
    }

    ~TutorialOverlay() override {
        if (host)
            host->removeEventFilter(this);
    }

    void retranslate() {
        if (headerTitle)
            headerTitle->setText(UiText::tr("Rusty Plumber Quick Guide"));
        if (headerSub)
            headerSub->setText(UiText::tr("Press Esc or the button on the right to close"));
        if (closeButton)
            closeButton->setText(UiText::tr("Close guide"));
        positionHeader();
        update();
    }

    void dismiss() {
        if (host)
            host->removeEventFilter(this);
        hide();
        auto cb = std::move(closed);
        deleteLater();
        if (cb)
            cb();
    }
};
