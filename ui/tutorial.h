#pragma once
#include "theme.h"
#include "i18n.h"
#include <cmath>

class TutorialOverlay final : public QWidget {
    QPointer<QMainWindow> host;
    QPointer<QAction> securityAction;
    QPointer<QAction> settingsAction;
    QPointer<QWidget> filesPane;
    QPointer<QToolButton> vaultButton;
    QPointer<QLabel> statusLabel;
    QPointer<QToolBar> toolBar;
    QPointer<QAction> splitAction;
    QPointer<QWidget> splitButton;
    QPointer<QTabBar> tabBar;
    QFrame *headerCard = nullptr;
    QLabel *headerTitle = nullptr;
    QLabel *pageBadge = nullptr;
    QLabel *headerSub = nullptr;
    QPushButton *prevButton = nullptr;
    QPushButton *nextButton = nullptr;
    QPushButton *closeButton = nullptr;
    int currentPage = 0;
    bool syncQueued = false;

    QPoint mapFromWidget(const QWidget *w, const QPoint &pt) const {
        if (!w)
            return pt;
        if (host && host->isAncestorOf(w) && host->isAncestorOf(this))
            return mapFrom(host, w->mapTo(host, pt));
        return mapFromGlobal(w->mapToGlobal(pt));
    }

    void refreshSplitButton() {
        QWidget *resolved =
            (toolBar && splitAction) ? toolBar->widgetForAction(splitAction) : splitButton.data();
        if (resolved == splitButton)
            return;
        if (splitButton)
            splitButton->removeEventFilter(this);
        splitButton = resolved;
        if (splitButton)
            splitButton->installEventFilter(this);
    }

    void syncOverlay() {
        if (!host)
            return;
        refreshSplitButton();
        setGeometry(host->rect());
        positionHeader();
        raise();
        update();
    }

    void scheduleSync() {
        if (syncQueued)
            return;
        syncQueued = true;
        QTimer::singleShot(0, this, [this] {
            syncQueued = false;
            syncOverlay();
        });
    }

    struct MenuItemBox {
        QString label;
        QRectF rect;
        bool muted = false;
        bool selected = false;
    };

    struct LayoutGeometry {
        QRectF secTabRect;
        QRectF setTabRect;
        QRectF secMenuRect;
        QRectF setMenuRect;
        QVector<QLineF> secMenuSeps;
        QVector<QLineF> setMenuSeps;
        QVector<MenuItemBox> secMenuItems;
        QVector<MenuItemBox> setMenuItems;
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

        QRect secLocal, setLocal;
        if (host && host->menuBar() && host->menuBar()->isVisible()) {
            if (securityAction) {
                const QRect ag = host->menuBar()->actionGeometry(securityAction);
                if (!ag.isEmpty())
                    secLocal = QRect(mapFromWidget(host->menuBar(), ag.topLeft()), ag.size());
            }
            if (settingsAction) {
                const QRect ag = host->menuBar()->actionGeometry(settingsAction);
                if (!ag.isEmpty())
                    setLocal = QRect(mapFromWidget(host->menuBar(), ag.topLeft()), ag.size());
            }
        }
        if (secLocal.isEmpty())
            secLocal = QRect(96, 4, 48, 24);
        if (setLocal.isEmpty())
            setLocal = QRect(secLocal.right() + 2, secLocal.top(), 48, secLocal.height());
        g.secTabRect = QRectF(secLocal).adjusted(-1.0, 0.0, 1.0, 0.0);
        g.setTabRect = QRectF(setLocal).adjusted(-1.0, 0.0, 1.0, 0.0);

        struct RawItem {
            bool isSep;
            QString text;
            bool muted;
            bool selected;
            int tag; // 1 = SSH, 2 = AI, 3 = MCP
        };
        const QVector<RawItem> secEntries = {
            {false, UiText::tr("Host keys"), false, false, 0},
            {true, {}, false, false, 0},
            {false, UiText::tr("SSH accounts"), false, true, 1},
        };
        const QVector<RawItem> setEntries = {
            {false, UiText::tr("Settings"), false, false, 0},
            {true, {}, false, false, 0},
            {false, UiText::tr("AI sharing"), false, false, 2},
            {false, UiText::tr("MCP JSON setup…"), false, false, 3},
        };
        const qreal itemH = qMax<qreal>(28.0, mfm.height() + 10.0);
        const qreal sepH = 9.0;
        const qreal padY = 6.0;
        auto measureMenu = [&](const QVector<RawItem> &entries, qreal minW) {
            qreal maxLabelW = 0.0;
            qreal h = padY * 2.0;
            for (const auto &e : entries) {
                if (e.isSep)
                    h += sepH;
                else {
                    maxLabelW = qMax(maxLabelW, mfm.horizontalAdvance(e.text));
                    h += itemH;
                }
            }
            return QSizeF(qMax<qreal>(minW, maxLabelW + 34.0), h);
        };
        const QSizeF secSize = measureMenu(secEntries, 132.0);
        const QSizeF setSize = measureMenu(setEntries, 168.0);

        const qreal secMenuX = qBound<qreal>(6.0, g.secTabRect.right() - secSize.width(),
                                             qMax<qreal>(6.0, W - secSize.width() - 6.0));
        const qreal secMenuY = g.secTabRect.bottom() + 1.0;
        g.secMenuRect = QRectF(secMenuX, secMenuY, secSize.width(), secSize.height());

        const qreal setMenuX =
            qBound<qreal>(6.0, qMax<qreal>(g.setTabRect.left(), g.secMenuRect.right() + 6.0),
                          qMax<qreal>(6.0, W - setSize.width() - 6.0));
        const qreal setMenuY = g.setTabRect.bottom() + 1.0;
        g.setMenuRect = QRectF(setMenuX, setMenuY, setSize.width(), setSize.height());

        auto populateMenu = [&](const QVector<RawItem> &entries, const QRectF &menuRect,
                                QVector<QLineF> &seps, QVector<MenuItemBox> &items) {
            qreal cy = menuRect.top() + padY;
            QRectF aiTop, aiBot;
            for (const auto &e : entries) {
                if (e.isSep) {
                    const qreal sy = cy + sepH * 0.5;
                    seps.append(QLineF(menuRect.left() + 8.0, sy, menuRect.right() - 8.0, sy));
                    cy += sepH;
                } else {
                    const QRectF box(menuRect.left() + 4.0, cy, menuRect.width() - 8.0, itemH);
                    items.append({e.text, box, e.muted, e.selected});
                    if (e.tag == 1)
                        g.sshRect = box;
                    else if (e.tag == 2)
                        aiTop = box;
                    else if (e.tag == 3)
                        aiBot = box;
                    cy += itemH;
                }
            }
            if (!aiTop.isEmpty() && !aiBot.isEmpty()) {
                g.aiPillRect = QRectF(aiTop.left() - 5.0, aiTop.top() - 3.0, aiTop.width() + 10.0,
                                      aiBot.bottom() - aiTop.top() + 6.0);
            }
        };
        populateMenu(secEntries, g.secMenuRect, g.secMenuSeps, g.secMenuItems);
        populateMenu(setEntries, g.setMenuRect, g.setMenuSeps, g.setMenuItems);

        if (filesPane && filesPane->isVisible()) {
            const QRect fr(mapFromWidget(filesPane, QPoint(0, 0)), filesPane->size());
            g.sftpRect = QRectF(fr.intersected(rect())).adjusted(2.0, 2.0, -2.0, -2.0);
        } else {
            g.sftpRect = QRectF(6.0, H * 0.45, qMin<qreal>(300.0, W * 0.28), H * 0.48);
        }

        if (vaultButton && vaultButton->isVisible()) {
            g.lockCenter = QPointF(mapFromWidget(vaultButton, vaultButton->rect().center()));
            g.drawDemoLock = false;
        } else if (statusLabel && statusLabel->isVisible()) {
            const QPoint stLeft = mapFromWidget(statusLabel, QPoint(0, statusLabel->height() / 2));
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

        const qreal c1X =
            qBound<qreal>(12.0, g.secMenuRect.left(), qMax<qreal>(12.0, W - s1.width() - 16.0));
        const qreal c1MinY = qMax<qreal>(g.secMenuRect.bottom() + 26.0, g.setMenuRect.bottom() + 14.0);
        const qreal c1Y = qBound<qreal>(12.0, c1MinY, qMax<qreal>(12.0, H - s1.height() - 48.0));
        g.card1 = QRectF(c1X, c1Y, s1.width(), s1.height());

        const qreal c2X = qBound<qreal>(12.0, g.setMenuRect.right() + 56.0,
                                        qMax<qreal>(12.0, W - s2.width() - 16.0));
        const qreal c2MinY = g.setMenuRect.top() + 8.0;
        const qreal c2Y =
            qBound<qreal>(c2MinY, g.aiPillRect.center().y() - s2.height() * 0.42,
                          qMax<qreal>(c2MinY, H - s2.height() - 48.0));
        g.card2 = QRectF(c2X, c2Y, s2.width(), s2.height());

        const qreal c4X = qBound<qreal>(12.0, g.sftpRect.right() + 56.0,
                                        qMax<qreal>(12.0, W - s4.width() - 16.0));
        qreal c4Y = g.sftpRect.center().y() - s4.height() * 0.5;
        c4Y = qBound<qreal>(g.card2.bottom() + 18.0, c4Y,
                            qMax<qreal>(g.card2.bottom() + 18.0, H - s4.height() - 48.0));
        g.card4 = QRectF(c4X, c4Y, s4.width(), s4.height());

        const qreal c3X = qBound<qreal>(12.0, g.lockCenter.x() - s3.width() - 36.0,
                                        qMax<qreal>(12.0, W - s3.width() - 24.0));
        const qreal c3Y = qBound<qreal>(12.0, g.lockCenter.y() - g.lockRadius - s3.height() - 56.0,
                                        qMax<qreal>(12.0, H - s3.height() - 48.0));
        g.card3 = QRectF(c3X, c3Y, s3.width(), s3.height());

        return g;
    }

    void positionHeader() {
        if (!headerCard)
            return;
        const bool compact = width() < 540;
        if (headerSub)
            headerSub->setVisible(!compact);
        const int margin = compact ? 8 : 22;
        headerCard->setMaximumWidth(qMax(160, width() - margin * 2));
        headerCard->adjustSize();
        const int topOffset =
            (host && host->menuBar() && host->menuBar()->isVisible()) ? host->menuBar()->height() + 18 : 24;
        const int x = qMax(margin, width() - headerCard->width() - margin);
        headerCard->move(x, topOffset);
    }

    void updateHeaderControls() {
        if (pageBadge)
            pageBadge->setText(QStringLiteral("%1 / 2").arg(currentPage + 1));
        if (prevButton)
            prevButton->setVisible(currentPage == 1);
        if (nextButton)
            nextButton->setVisible(currentPage == 0);
        positionHeader();
    }

    static void drawCurvedArrowColor(QPainter &p, QPointF p0, QPointF p1, QPointF p2,
                                     const QColor &color, bool dashed = false) {
        QPainterPath path;
        path.moveTo(p0);
        path.quadTo(p1, p2);
        p.setBrush(Qt::NoBrush);
        p.setPen(QPen(QColor(8, 13, 21, 185), 5.0, Qt::SolidLine, Qt::RoundCap, Qt::RoundJoin));
        p.drawPath(path);
        QPen pen(color, 2.4, dashed ? Qt::DashLine : Qt::SolidLine, Qt::RoundCap, Qt::RoundJoin);
        if (dashed)
            pen.setDashPattern({5.0, 4.0});
        p.setPen(pen);
        p.drawPath(path);

        const qreal dx = p2.x() - p1.x();
        const qreal dy = p2.y() - p1.y();
        const qreal angle = std::atan2(dy, dx);
        const qreal headLen = 11.5;
        const qreal spread = 0.47;
        QPolygonF head;
        head << p2
             << QPointF(p2.x() - headLen * std::cos(angle - spread),
                        p2.y() - headLen * std::sin(angle - spread))
             << QPointF(p2.x() - headLen * std::cos(angle + spread),
                        p2.y() - headLen * std::sin(angle + spread));
        p.setPen(Qt::NoPen);
        p.setBrush(color);
        p.drawPolygon(head);
    }

    static void drawCurvedArrow(QPainter &p, QPointF p0, QPointF p1, QPointF p2) {
        drawCurvedArrowColor(p, p0, p1, p2, Theme::accent, false);
    }

    static void drawCubicArrowColor(QPainter &p, const QPainterPath &path, QPointF tangentDir,
                                    QPointF tip, const QColor &color, bool dashed = true) {
        p.setBrush(Qt::NoBrush);
        p.setPen(QPen(QColor(8, 13, 21, 185), 5.0, Qt::SolidLine, Qt::RoundCap, Qt::RoundJoin));
        p.drawPath(path);
        QPen pen(color, 2.4, dashed ? Qt::DashLine : Qt::SolidLine, Qt::RoundCap, Qt::RoundJoin);
        if (dashed)
            pen.setDashPattern({5.0, 4.0});
        p.setPen(pen);
        p.drawPath(path);

        const qreal angle = std::atan2(tangentDir.y(), tangentDir.x());
        const qreal headLen = 11.5;
        const qreal spread = 0.47;
        QPolygonF head;
        head << tip
             << QPointF(tip.x() - headLen * std::cos(angle - spread),
                        tip.y() - headLen * std::sin(angle - spread))
             << QPointF(tip.x() - headLen * std::cos(angle + spread),
                        tip.y() - headLen * std::sin(angle + spread));
        p.setPen(Qt::NoPen);
        p.setBrush(color);
        p.drawPolygon(head);
    }

    void drawGhostChip(QPainter &p, QPointF center, const QString &label,
                       const QColor &borderColor) const {
        QFont gf = font();
        gf.setPointSizeF(9.0);
        gf.setWeight(QFont::DemiBold);
        const QFontMetricsF fm(gf);
        const qreal w = fm.horizontalAdvance(label) + 22.0;
        const qreal h = qMax<qreal>(22.0, fm.height() + 8.0);
        const QRectF chip(center.x() - w * 0.5, center.y() - h * 0.5, w, h);
        p.setPen(Qt::NoPen);
        p.setBrush(QColor(0, 0, 0, 140));
        p.drawRoundedRect(chip.translated(2.0, 3.0), 5.0, 5.0);
        p.setBrush(QColor(22, 34, 48, 240));
        p.setPen(QPen(borderColor, 1.8));
        p.drawRoundedRect(chip, 5.0, 5.0);
        p.setFont(gf);
        p.setPen(QColor("#edf6ff"));
        p.drawText(chip, Qt::AlignCenter, label);
    }

    void paintPage2(QPainter &p) const {
        const qreal W = width(), H = height();
        const QColor yellow("#f6dd7a");

        // Locate Split view toolbar button
        QRectF splitRect;
        bool hasSplitAnchor = false;
        if (splitButton && splitButton->isVisible()) {
            const QRect sr(mapFromWidget(splitButton, QPoint(0, 0)), splitButton->size());
            splitRect = QRectF(sr.intersected(rect()));
            hasSplitAnchor = !splitRect.isEmpty() && splitRect.width() >= 12.0 &&
                             splitRect.height() >= 12.0;
        }
        if (!hasSplitAnchor) {
            const qreal menuH =
                (host && host->menuBar() && host->menuBar()->isVisible()) ? host->menuBar()->height() : 24.0;
            splitRect = QRectF(qBound<qreal>(12.0, 260.0, qMax<qreal>(12.0, W - 96.0)),
                               qMin<qreal>(menuH + 6.0, qMax<qreal>(6.0, H - 32.0)),
                               qMin<qreal>(84.0, qMax<qreal>(24.0, W - 24.0)), 26.0);
        }

        // Locate session tabBar
        QRectF tabsRect;
        bool hasTabsAnchor = false;
        if (tabBar && tabBar->isVisible()) {
            const QRect tr(mapFromWidget(tabBar, QPoint(0, 0)), tabBar->size());
            tabsRect = QRectF(tr.intersected(rect()));
            hasTabsAnchor = !tabsRect.isEmpty() && tabsRect.width() >= 80.0 &&
                            tabsRect.height() >= 18.0;
        }
        if (!hasTabsAnchor) {
            const qreal ty = qMin<qreal>(splitRect.bottom() + 6.0, qMax<qreal>(10.0, H - 36.0));
            const qreal tx = qBound<qreal>(12.0, 280.0, qMax<qreal>(12.0, W - 260.0));
            tabsRect = QRectF(tx, ty, qMax<qreal>(80.0, qMin<qreal>(440.0, W - tx - 16.0)), 30.0);
        }

        // 1) Scrim with spotlight cutouts only on real visible anchors
        QPainterPath scrim;
        scrim.setFillRule(Qt::OddEvenFill);
        scrim.addRect(QRectF(rect()));
        if (hasSplitAnchor)
            scrim.addRoundedRect(splitRect.adjusted(-3.0, -3.0, 3.0, 3.0), 6.0, 6.0);
        if (hasTabsAnchor)
            scrim.addRoundedRect(tabsRect.adjusted(-2.0, -2.0, 2.0, 2.0), 5.0, 5.0);
        p.setPen(Qt::NoPen);
        p.setBrush(QColor(8, 13, 21, 168));
        p.drawPath(scrim);

        // Spotlight borders (or simulated Split view pill when anchor is hidden/overflowed)
        if (!hasSplitAnchor) {
            p.setBrush(QColor("#152c36"));
            p.setPen(QPen(Theme::accent, 1.5));
            p.drawRoundedRect(splitRect, 5.0, 5.0);
            QFont sf = font();
            sf.setPointSizeF(8.5);
            sf.setWeight(QFont::Bold);
            p.setFont(sf);
            p.setPen(QColor("#edf6ff"));
            p.drawText(splitRect.adjusted(4.0, 0.0, -4.0, 0.0), Qt::AlignCenter,
                       QFontMetricsF(sf).elidedText(UiText::tr("Split view"), Qt::ElideRight,
                                                    qMax<qreal>(10.0, splitRect.width() - 8.0)));
        } else {
            p.setBrush(Qt::NoBrush);
            p.setPen(QPen(QColor(105, 223, 191, 80), 5.0));
            p.drawRoundedRect(splitRect.adjusted(-3.0, -3.0, 3.0, 3.0), 6.0, 6.0);
            p.setPen(QPen(Theme::accent, 2.3));
            p.drawRoundedRect(splitRect.adjusted(-2.0, -2.0, 2.0, 2.0), 5.0, 5.0);
        }

        p.setPen(QPen(QColor(105, 223, 191, 60), 4.0));
        p.drawRoundedRect(tabsRect.adjusted(-2.0, -2.0, 2.0, 2.0), 5.0, 5.0);
        p.setPen(QPen(Theme::accent, 1.8));
        p.drawRoundedRect(tabsRect.adjusted(-1.0, -1.0, 1.0, 1.0), 4.0, 4.0);

        // 2) Virtual demo tabs drawn inside tabBar spotlight (home + server-a:22 + server-b:22)
        QFont tabFont = font();
        tabFont.setPointSizeF(9.0);
        const QFontMetricsF tfm(tabFont);
        const qreal tabH = qMax<qreal>(20.0, qMin<qreal>(28.0, tabsRect.height() - 4.0));
        const qreal tabY = tabsRect.center().y() - tabH * 0.5;
        qreal tx = tabsRect.left() + 4.0;
        const QString homeLabel = UiText::tr("Home");
        const qreal homeW = qMin<qreal>(qMax<qreal>(44.0, tfm.horizontalAdvance(homeLabel) + 18.0),
                                        qMax<qreal>(36.0, tabsRect.width() * 0.25));
        const QRectF homeTab(tx, tabY, homeW, tabH);
        tx += homeW + 4.0;
        const qreal remW = qMax<qreal>(0.0, tabsRect.right() - 4.0 - tx);
        const qreal demoW = qMin<qreal>(122.0, qMax<qreal>(54.0, (remW - 6.0) * 0.5));
        const QRectF tabA(tx, tabY, demoW, tabH);
        const QRectF tabB(tabA.right() + 5.0, tabY, demoW, tabH);

        auto drawDemoTab = [&](const QRectF &r, const QString &label, const QColor &border,
                               const QColor &bg, bool active) {
            if (r.width() < 16.0 || r.height() < 12.0 || r.right() > tabsRect.right() + 1.0)
                return;
            p.setBrush(bg);
            p.setPen(QPen(border, active ? 1.8 : 1.0));
            p.drawRoundedRect(r, 4.0, 4.0);
            p.setFont(tabFont);
            p.setPen(active ? QColor("#edf6ff") : QColor("#9dafc2"));
            p.drawText(r.adjusted(5.0, 0.0, -5.0, 0.0), Qt::AlignCenter,
                       tfm.elidedText(label, Qt::ElideRight, qMax<qreal>(10.0, r.width() - 10.0)));
        };
        drawDemoTab(homeTab, homeLabel, QColor("#354657"), QColor("#1b2634"), false);
        drawDemoTab(tabA, QStringLiteral("server-a:22"), Theme::accent, QColor("#152c36"), true);
        drawDemoTab(tabB, QStringLiteral("server-b:22"), yellow, QColor("#2c2a1e"), true);

        // Measure 3 cards early so compact and full layouts share exact copy & bounds
        const QString t1 = UiText::tr("Detach tab (floating window)");
        const QString b1 = UiText::tr(
            "Drag a session tab to detach it into a separate window.\n"
            "It runs as an independent window, and you can click Dock to merge it back.");
        const QString t2 = UiText::tr("Split view · Choose layout");
        const QString b2 = UiText::tr(
            "Click Split view to choose one of 6 layouts.\n"
            "Panes split into the chosen layout, and you can click Unsplit to restore.");
        const QString t3 = UiText::tr("Place tabs in split panes");
        const QString b3 = UiText::tr(
            "Drag a session tab into a split pane, or click New session in an empty pane to start one.\n"
            "Keyboard input is sent only to the focused pane.");

        const qreal headerBottom = headerCard ? (headerCard->geometry().bottom() + 1.0) : 96.0;
        auto drawCompactCards = [&] {
            const qreal cardW = qMax<qreal>(160.0, qMin<qreal>(520.0, W - 24.0));
            const qreal cx = qMax<qreal>(12.0, (W - cardW) * 0.5);
            qreal cy = qMax<qreal>(headerBottom + 10.0, tabsRect.bottom() + 10.0);
            const struct {
                int num;
                const QString *title;
                const QString *body;
            } items[3] = {{1, &t1, &b1}, {2, &t2, &b2}, {3, &t3, &b3}};
            for (const auto &it : items) {
                const auto sz = measureCard(*it.title, *it.body, cardW);
                if (cy + sz.height() > H - 8.0)
                    break;
                drawCallout(p, QRectF(cx, cy, cardW, sz.height()), it.num, *it.title, *it.body);
                cy += sz.height() + 8.0;
            }
        };

        // 3) Simulated SplitPicker mini popup positioned safely relative to splitBtn
        const qreal pickerW = qMin<qreal>(216.0, qMax<qreal>(160.0, W * 0.24));
        const qreal pickerH = 114.0;
        const qreal pickerMaxX = qMax<qreal>(16.0, W - pickerW - 24.0);
        const qreal pickerX = qBound<qreal>(16.0, splitRect.left(), pickerMaxX);
        const qreal belowY = qMax<qreal>(splitRect.bottom() + 8.0, tabsRect.bottom() + 8.0);
        const qreal pickerMaxY = qMax<qreal>(16.0, H - pickerH - 24.0);
        const bool pickerBelow = (belowY + pickerH + 24.0 <= H);
        const qreal pickerY = pickerBelow
                                  ? qBound<qreal>(16.0, belowY, pickerMaxY)
                                  : qBound<qreal>(16.0, splitRect.top() - pickerH - 8.0, pickerMaxY);
        const QRectF pickerRect(pickerX, pickerY, pickerW, pickerH);

        const qreal sideMargin = 24.0;
        const qreal colGap = 36.0;
        const qreal leftW = qBound<qreal>(230.0, (W - sideMargin * 2.0 - colGap) * 0.44, 460.0);
        const qreal rightW = qBound<qreal>(250.0, (W - sideMargin * 2.0 - colGap) * 0.56, 560.0);
        const auto s1 = measureCard(t1, b1, leftW);
        const auto s3 = measureCard(t3, b3, rightW);

        // Place Card 2 without overlapping pickerRect
        const qreal availRight = W - pickerRect.right() - 28.0 - sideMargin;
        const qreal availLeft = pickerRect.left() - 28.0 - sideMargin;
        enum class Card2Side { Right, Left, Above } c2Side = Card2Side::Right;
        QSizeF s2;
        qreal c2X = sideMargin;
        qreal c2Y = headerBottom + 12.0;
        if (pickerBelow && availRight >= 210.0) {
            c2Side = Card2Side::Right;
            s2 = measureCard(t2, b2, qMin<qreal>(400.0, availRight));
            c2X = pickerRect.right() + 28.0;
            c2Y = qMax<qreal>(headerBottom + 12.0, pickerRect.top() + 2.0);
        } else if (pickerBelow && availLeft >= 210.0) {
            c2Side = Card2Side::Left;
            s2 = measureCard(t2, b2, qMin<qreal>(400.0, availLeft));
            c2X = qMax<qreal>(sideMargin, pickerRect.left() - 28.0 - s2.width());
            c2Y = qMax<qreal>(headerBottom + 12.0, pickerRect.top() + 2.0);
        } else {
            c2Side = Card2Side::Above;
            s2 = measureCard(t2, b2, qBound<qreal>(180.0, W - sideMargin * 2.0, 420.0));
            c2X = sideMargin;
            c2Y = headerBottom + 12.0;
        }
        const QRectF card2(c2X, c2Y, s2.width(), s2.height());

        const qreal bottomCardH = qMax(s1.height(), s3.height());
        const qreal previewTopMin =
            pickerBelow ? qMax<qreal>(pickerRect.bottom() + 28.0, card2.bottom() + 20.0)
                        : card2.bottom() + 20.0;
        const qreal previewBottomLimit =
            pickerBelow ? (H - bottomCardH - 42.0) : (pickerRect.top() - bottomCardH - 42.0);
        const qreal availPreviewH = previewBottomLimit - previewTopMin;

        // Compact non-overlapping fallback when viewport cannot fit full diagrams
        if (W < 640.0 || H < 440.0 || availPreviewH < 120.0) {
            drawCompactCards();
            return;
        }

        p.setPen(Qt::NoPen);
        p.setBrush(QColor(0, 0, 0, 130));
        p.drawRoundedRect(pickerRect.translated(3.0, 4.0), 8.0, 8.0);
        p.setBrush(QColor("#1b2634"));
        p.setPen(QPen(QColor("#405c72"), 1.3));
        p.drawRoundedRect(pickerRect, 8.0, 8.0);

        QFont pf = font();
        pf.setPointSizeF(8.5);
        pf.setWeight(QFont::Bold);
        p.setFont(pf);
        p.setPen(QColor("#edf6ff"));
        p.drawText(QRectF(pickerRect.left() + 10.0, pickerRect.top() + 5.0, pickerRect.width() - 20.0, 16.0),
                   Qt::AlignVCenter | Qt::AlignLeft, UiText::tr("Split layout"));

        const QString presetLabels[6] = {
            UiText::tr("2 col"), UiText::tr("2 row"), UiText::tr("3 col"),
            UiText::tr("1L·2R"), UiText::tr("1T·2B"), UiText::tr("2×2"),
        };
        const qreal padX = 10.0, gridTop = pickerRect.top() + 24.0, gap = 6.0;
        const qreal tileW = (pickerRect.width() - padX * 2.0 - gap * 2.0) / 3.0;
        const qreal tileH = (pickerRect.height() - 32.0 - gap) / 2.0;

        auto drawMiniPreset = [&](int idx, const QRectF &tr, const QString &lbl, bool active) {
            p.setBrush(active ? QColor("#1e3944") : QColor("#131d29"));
            p.setPen(QPen(active ? Theme::accent : QColor("#33475c"), active ? 1.5 : 1.0));
            p.drawRoundedRect(tr, 4.0, 4.0);
            const QRectF box(tr.left() + 7.0, tr.top() + 5.0, tr.width() - 14.0,
                             qMax<qreal>(10.0, tr.height() - 20.0));
            p.setBrush(active ? QColor("#214c54") : QColor("#0d1520"));
            p.setPen(QPen(active ? Theme::accent : QColor("#4d647b"), 1.0));
            const qreal g2 = 2.0;
            const qreal bx = box.x(), by = box.y(), bw = box.width(), bh = box.height();
            switch (idx) {
            case 0:
                p.drawRect(QRectF(bx, by, (bw - g2) * 0.5, bh));
                p.drawRect(QRectF(bx + (bw + g2) * 0.5, by, (bw - g2) * 0.5, bh));
                break;
            case 1:
                p.drawRect(QRectF(bx, by, bw, (bh - g2) * 0.5));
                p.drawRect(QRectF(bx, by + (bh + g2) * 0.5, bw, (bh - g2) * 0.5));
                break;
            case 2: {
                const qreal cw = (bw - g2 * 2.0) / 3.0;
                p.drawRect(QRectF(bx, by, cw, bh));
                p.drawRect(QRectF(bx + cw + g2, by, cw, bh));
                p.drawRect(QRectF(bx + (cw + g2) * 2.0, by, cw, bh));
                break;
            }
            case 3:
                p.drawRect(QRectF(bx, by, (bw - g2) * 0.5, bh));
                p.drawRect(QRectF(bx + (bw + g2) * 0.5, by, (bw - g2) * 0.5, (bh - g2) * 0.5));
                p.drawRect(QRectF(bx + (bw + g2) * 0.5, by + (bh + g2) * 0.5, (bw - g2) * 0.5, (bh - g2) * 0.5));
                break;
            case 4:
                p.drawRect(QRectF(bx, by, bw, (bh - g2) * 0.5));
                p.drawRect(QRectF(bx, by + (bh + g2) * 0.5, (bw - g2) * 0.5, (bh - g2) * 0.5));
                p.drawRect(QRectF(bx + (bw + g2) * 0.5, by + (bh + g2) * 0.5, (bw - g2) * 0.5, (bh - g2) * 0.5));
                break;
            default:
                p.drawRect(QRectF(bx, by, (bw - g2) * 0.5, (bh - g2) * 0.5));
                p.drawRect(QRectF(bx + (bw + g2) * 0.5, by, (bw - g2) * 0.5, (bh - g2) * 0.5));
                p.drawRect(QRectF(bx, by + (bh + g2) * 0.5, (bw - g2) * 0.5, (bh - g2) * 0.5));
                p.drawRect(QRectF(bx + (bw + g2) * 0.5, by + (bh + g2) * 0.5, (bw - g2) * 0.5, (bh - g2) * 0.5));
                break;
            }
            QFont lf = font();
            lf.setPointSizeF(7.8);
            p.setFont(lf);
            p.setPen(active ? QColor("#edf6ff") : QColor("#b8c8d8"));
            p.drawText(QRectF(tr.left() + 2.0, box.bottom() + 1.0, tr.width() - 4.0,
                              qMax<qreal>(10.0, tr.bottom() - box.bottom() - 2.0)),
                       Qt::AlignCenter, lbl);
        };
        for (int i = 0; i < 6; ++i) {
            const int r = i / 3, c = i % 3;
            const QRectF tile(pickerRect.left() + padX + c * (tileW + gap),
                              gridTop + r * (tileH + gap), tileW, tileH);
            drawMiniPreset(i, tile, presetLabels[i], i == 0);
        }

        const qreal previewH = qMin<qreal>(224.0, availPreviewH);
        const qreal previewY = previewTopMin;

        const qreal totalRowW = leftW + colGap + rightW;
        const qreal leftX = qMax<qreal>(sideMargin, (W - totalRowW) * 0.5);
        const qreal rightX = leftX + leftW + colGap;

        const QRectF floatRect(leftX, previewY, leftW, previewH);
        const QRectF splitPreviewRect(rightX, previewY, rightW, previewH);

        // 4) Draw Floating Window Preview (left)
        p.setPen(Qt::NoPen);
        p.setBrush(QColor(0, 0, 0, 135));
        p.drawRoundedRect(floatRect.translated(4.0, 5.0), 8.0, 8.0);
        p.setBrush(QColor("#121925"));
        p.setPen(QPen(Theme::accent, 1.8));
        p.drawRoundedRect(floatRect, 8.0, 8.0);

        const qreal tbH = 26.0;
        const QRectF fTitle(floatRect.left() + 1.0, floatRect.top() + 1.0, floatRect.width() - 2.0, tbH);
        p.setPen(Qt::NoPen);
        p.setBrush(QColor("#1b2634"));
        p.drawRoundedRect(fTitle, 7.0, 7.0);
        p.fillRect(QRectF(fTitle.left(), fTitle.center().y(), fTitle.width(), tbH * 0.5), QColor("#1b2634"));
        QFont smf = font();
        smf.setPointSizeF(8.5);
        p.setFont(smf);
        p.setPen(QColor("#dceaf7"));
        p.drawText(fTitle.adjusted(10.0, 0.0, -56.0, 0.0), Qt::AlignVCenter | Qt::AlignLeft,
                   UiText::tr("Rusty Plumber — Floating window"));

        // Tab strip inside floating window + Dock button
        const QRectF fStrip(floatRect.left() + 1.0, fTitle.bottom(), floatRect.width() - 2.0, 28.0);
        p.fillRect(fStrip, QColor("#15202e"));
        const QString dockLabel = UiText::tr("Dock");
        const QFontMetricsF sfm(smf);
        const qreal dockW = qMax<qreal>(56.0, sfm.horizontalAdvance(dockLabel) + 20.0);
        const QRectF dockBtn(fStrip.right() - dockW - 8.0, fStrip.top() + 4.0, dockW, 20.0);
        p.setBrush(Theme::accent);
        p.setPen(Qt::NoPen);
        p.drawRoundedRect(dockBtn, 4.0, 4.0);
        p.setPen(QColor("#0f1b26"));
        QFont dbf = smf;
        dbf.setWeight(QFont::Bold);
        p.setFont(dbf);
        p.drawText(dockBtn, Qt::AlignCenter, dockLabel);

        const QRectF fTab(fStrip.left() + 8.0, fStrip.top() + 4.0, 102.0, 22.0);
        p.setBrush(QColor("#121925"));
        p.setPen(QPen(Theme::accent, 1.3));
        p.drawRoundedRect(fTab, 3.0, 3.0);
        p.setPen(QColor("#edf6ff"));
        p.setFont(smf);
        p.drawText(fTab, Qt::AlignCenter, QStringLiteral("server-a:22"));

        // Sample terminal output
        QFont mono = QFontDatabase::systemFont(QFontDatabase::FixedFont);
        mono.setPointSizeF(8.5);
        p.setFont(mono);
        const qreal termX = floatRect.left() + 12.0;
        qreal termY = fStrip.bottom() + 14.0;
        p.setPen(Theme::accent);
        p.drawText(QPointF(termX, termY), QStringLiteral("user@server-a:~$ tail -f /var/log/app.log"));
        termY += 18.0;
        p.setPen(QColor("#9dafc2"));
        p.drawText(QPointF(termX, termY), QStringLiteral("[OK] worker pool ready (4 threads)"));
        termY += 16.0;
        p.drawText(QPointF(termX, termY), QStringLiteral("[INFO] listening on 0.0.0.0:8080"));

        // Bottom badge
        const QString badgeText = UiText::tr("Session kept · Moves independently");
        const qreal bw = qMin<qreal>(floatRect.width() - 24.0, sfm.horizontalAdvance(badgeText) + 20.0);
        const QRectF fBadge(floatRect.left() + 12.0, floatRect.bottom() - 28.0, bw, 20.0);
        p.setBrush(QColor("#1a313c"));
        p.setPen(QPen(QColor("#3d6d6e"), 1.0));
        p.drawRoundedRect(fBadge, 10.0, 10.0);
        p.setFont(smf);
        p.setPen(Theme::accent);
        p.drawText(fBadge, Qt::AlignCenter, badgeText);

        // 5) Draw 2-pane Split Preview (right)
        p.setPen(Qt::NoPen);
        p.setBrush(QColor(0, 0, 0, 135));
        p.drawRoundedRect(splitPreviewRect.translated(4.0, 5.0), 8.0, 8.0);
        p.setBrush(QColor("#121925"));
        p.setPen(QPen(QColor("#405c72"), 1.5));
        p.drawRoundedRect(splitPreviewRect, 8.0, 8.0);

        const qreal midX = splitPreviewRect.center().x();
        const QRectF leftPane(splitPreviewRect.left() + 6.0, splitPreviewRect.top() + 6.0,
                              midX - splitPreviewRect.left() - 9.0, splitPreviewRect.height() - 12.0);
        const QRectF rightPane(midX + 3.0, splitPreviewRect.top() + 6.0,
                               splitPreviewRect.right() - midX - 9.0, splitPreviewRect.height() - 12.0);

        // Center divider
        p.setPen(QPen(QColor("#d2d7dd"), 2.0));
        p.drawLine(QPointF(midX, splitPreviewRect.top() + 6.0),
                   QPointF(midX, splitPreviewRect.bottom() - 6.0));

        // Left active pane (#1 db-main:22 · Connected)
        p.setBrush(QColor("#121925"));
        p.setPen(QPen(Theme::accent, 1.5));
        p.drawRoundedRect(leftPane, 5.0, 5.0);
        const QRectF lpHead(leftPane.left() + 1.0, leftPane.top() + 1.0, leftPane.width() - 2.0, 22.0);
        p.setBrush(QColor("#1d3642"));
        p.setPen(Qt::NoPen);
        p.drawRoundedRect(lpHead, 4.0, 4.0);
        p.setFont(smf);
        p.setPen(Theme::accent);
        p.drawText(lpHead.adjusted(8.0, 0.0, -6.0, 0.0), Qt::AlignVCenter | Qt::AlignLeft,
                   sfm.elidedText(UiText::tr("#1 db-main:22 · Connected"), Qt::ElideRight,
                                  qMax<qreal>(20.0, lpHead.width() - 14.0)));
        p.setFont(mono);
        p.setPen(QColor("#dceaf7"));
        p.drawText(QPointF(leftPane.left() + 10.0, lpHead.bottom() + 20.0),
                   QStringLiteral("root@db-main:~#"));
        p.setPen(QColor("#8ea3b8"));
        p.drawText(QPointF(leftPane.left() + 10.0, lpHead.bottom() + 38.0),
                   QStringLiteral("uptime: 42 days"));

        // Right dashed empty pane
        p.setBrush(QColor("#121925"));
        QPen dash(yellow, 1.6, Qt::DashLine);
        p.setPen(dash);
        p.drawRoundedRect(rightPane.adjusted(4.0, 4.0, -4.0, -4.0), 6.0, 6.0);

        QFont eTitleF = font();
        eTitleF.setPointSizeF(9.5);
        eTitleF.setWeight(QFont::Bold);
        p.setFont(eTitleF);
        p.setPen(QColor("#dceaf7"));
        const qreal rpCy = rightPane.center().y();
        p.drawText(QRectF(rightPane.left() + 10.0, rpCy - 36.0, rightPane.width() - 20.0, 20.0),
                   Qt::AlignCenter, UiText::tr("Empty pane"));
        p.setFont(smf);
        p.setPen(QColor("#8ea3b8"));
        p.drawText(QRectF(rightPane.left() + 12.0, rpCy - 16.0, rightPane.width() - 24.0, 34.0),
                   Qt::AlignCenter | Qt::TextWordWrap,
                   UiText::tr("Drag a session tab here or start a new session."));
        const QString newSessLabel = UiText::tr("New session");
        const qreal nsW = qMax<qreal>(64.0, sfm.horizontalAdvance(newSessLabel) + 20.0);
        const QRectF nsBtn(rightPane.center().x() - nsW * 0.5, rpCy + 22.0, nsW, 22.0);
        p.setBrush(Qt::NoBrush);
        p.setPen(QPen(QColor("#3c5c63"), 1.2));
        p.drawRoundedRect(nsBtn, 4.0, 4.0);
        p.setPen(Theme::accent);
        p.drawText(nsBtn, Qt::AlignCenter, newSessLabel);

        // 6) Drag arrows with ghost chips
        // Mint arrow: server-a:22 tab -> floating window top
        const QPointF aStart(tabA.center().x(), tabA.bottom() + 2.0);
        const QPointF aEnd(floatRect.center().x() - 20.0, floatRect.top() - 4.0);
        const QPointF aCtrl(qMin(aStart.x(), aEnd.x()) - 40.0,
                            (aStart.y() + aEnd.y()) * 0.5);
        drawCurvedArrowColor(p, aStart, aCtrl, aEnd, Theme::accent, true);
        const QPointF aMid = 0.25 * aStart + 0.5 * aCtrl + 0.25 * aEnd;
        drawGhostChip(p, aMid, QStringLiteral("server-a:22"), Theme::accent);

        // Yellow arrow: server-b:22 tab -> bypass SplitPicker bottom -> right empty pane top
        const QPointF bStart(tabB.center().x(), tabB.bottom() + 2.0);
        const QPointF bEnd(rightPane.center().x(), rightPane.top() + 2.0);
        const qreal safeY = qMax<qreal>(pickerRect.bottom() + 18.0, bStart.y() + 24.0);
        QPainterPath bPath;
        bPath.moveTo(bStart);
        const QPointF bC1(bStart.x(), safeY);
        const QPointF bC2(bEnd.x(), qMin(safeY, bEnd.y() - 34.0));
        bPath.cubicTo(bC1, bC2, bEnd);
        const QPointF bTangent = bEnd - bC2;
        drawCubicArrowColor(p, bPath, bTangent.manhattanLength() > 0.1 ? bTangent : QPointF(0, 1),
                            bEnd, yellow, true);
        const QPointF bMid = bPath.pointAtPercent(0.55);
        drawGhostChip(p, bMid, QStringLiteral("server-b:22"), yellow);

        // 7) Draw 3 callout cards and pointer arrows
        const QRectF card1(floatRect.left(), qMin<qreal>(floatRect.bottom() + 28.0, H - s1.height() - 12.0),
                           qMax(s1.width(), floatRect.width()), s1.height());
        drawCallout(p, card1, 1, t1, b1);
        drawCurvedArrowColor(p, QPointF(card1.center().x(), card1.top() - 4.0),
                             QPointF(card1.center().x(), (card1.top() + floatRect.bottom()) * 0.5),
                             QPointF(floatRect.center().x(), floatRect.bottom() + 6.0),
                             Theme::accent, false);

        drawCallout(p, card2, 2, t2, b2);
        if (c2Side == Card2Side::Right) {
            drawCurvedArrowColor(
                p, QPointF(card2.left() - 4.0, card2.center().y()),
                QPointF((card2.left() + pickerRect.right()) * 0.5, card2.center().y()),
                QPointF(pickerRect.right() + 7.0,
                        qBound(pickerRect.top() + 18.0, card2.center().y(), pickerRect.bottom() - 18.0)),
                Theme::accent, false);
        } else if (c2Side == Card2Side::Left) {
            drawCurvedArrowColor(
                p, QPointF(card2.right() + 4.0, card2.center().y()),
                QPointF((card2.right() + pickerRect.left()) * 0.5, card2.center().y()),
                QPointF(pickerRect.left() - 7.0,
                        qBound(pickerRect.top() + 18.0, card2.center().y(), pickerRect.bottom() - 18.0)),
                Theme::accent, false);
        }

        const QRectF card3(splitPreviewRect.left(),
                           qMin<qreal>(splitPreviewRect.bottom() + 28.0, H - s3.height() - 12.0),
                           qMax(s3.width(), splitPreviewRect.width()), s3.height());
        drawCallout(p, card3, 3, t3, b3);
        drawCurvedArrowColor(p, QPointF(rightPane.center().x(), card3.top() - 4.0),
                             QPointF(rightPane.center().x(), (card3.top() + rightPane.bottom()) * 0.5),
                             QPointF(rightPane.center().x(), rightPane.bottom() + 5.0),
                             yellow, false);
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
        if (obj == host && (ev->type() == QEvent::Resize ||
                            ev->type() == QEvent::WindowStateChange ||
                            ev->type() == QEvent::LayoutRequest)) {
            syncOverlay();
            scheduleSync();
        } else if ((obj == filesPane || obj == toolBar || obj == splitButton || obj == tabBar) &&
                   (ev->type() == QEvent::Resize || ev->type() == QEvent::Move ||
                    ev->type() == QEvent::LayoutRequest || ev->type() == QEvent::ChildAdded ||
                    ev->type() == QEvent::ChildRemoved)) {
            scheduleSync();
        }
        return QWidget::eventFilter(obj, ev);
    }
    void keyPressEvent(QKeyEvent *e) override {
        if (e->key() == Qt::Key_Escape) {
            e->accept();
            dismiss();
            return;
        }
        if (e->key() == Qt::Key_Right || e->key() == Qt::Key_PageDown) {
            e->accept();
            setPage(1);
            return;
        }
        if (e->key() == Qt::Key_Left || e->key() == Qt::Key_PageUp) {
            e->accept();
            setPage(0);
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
        if (currentPage == 1) {
            paintPage2(p);
            return;
        }
        const auto g = computeLayout();

        // 1) Semi-transparent dark scrim with crisp vector spotlight cutouts
        QPainterPath scrim;
        scrim.setFillRule(Qt::OddEvenFill);
        scrim.addRect(QRectF(rect()));

        QPainterPath menuCutout;
        menuCutout.addRect(g.secTabRect);
        menuCutout.addRoundedRect(g.secMenuRect.adjusted(-2.0, -2.0, 2.0, 2.0), 5.0, 5.0);
        menuCutout.addRect(g.setTabRect);
        menuCutout.addRoundedRect(g.setMenuRect.adjusted(-2.0, -2.0, 2.0, 2.0), 5.0, 5.0);
        scrim.addPath(menuCutout.simplified());

        if (!g.sftpRect.isEmpty())
            scrim.addRoundedRect(g.sftpRect, 6.0, 6.0);
        scrim.addEllipse(g.lockCenter, g.lockRadius, g.lockRadius);

        p.setPen(Qt::NoPen);
        p.setBrush(QColor(8, 13, 21, 168));
        p.drawPath(scrim);

        // 2) Draw simulated open "Security" and "Settings" menus right beneath their menu bar tabs
        QFont mf = font();
        mf.setPointSizeF(10.0);
        auto drawMockMenu = [&](const QRectF &tabRect, const QString &tabTitle,
                                const QRectF &menuRect, const QVector<QLineF> &seps,
                                const QVector<MenuItemBox> &items) {
            p.setPen(Qt::NoPen);
            p.setBrush(QColor(48, 71, 91));
            p.drawRect(tabRect);
            p.setFont(mf);
            p.setPen(QColor("#edf6ff"));
            p.drawText(tabRect, Qt::AlignCenter, tabTitle);

            p.setPen(Qt::NoPen);
            p.setBrush(QColor(0, 0, 0, 115));
            p.drawRoundedRect(menuRect.translated(3.0, 4.0), 5.0, 5.0);
            p.setBrush(QColor("#1b2634"));
            p.setPen(QPen(QColor("#405162"), 1.0));
            p.drawRoundedRect(menuRect, 4.0, 4.0);

            p.setPen(QPen(QColor("#354657"), 1.0));
            for (const auto &sep : seps)
                p.drawLine(sep);

            for (const auto &item : items) {
                if (item.selected) {
                    p.setPen(Qt::NoPen);
                    p.setBrush(QColor(42, 68, 88));
                    p.drawRoundedRect(item.rect, 3.0, 3.0);
                }
                p.setPen(item.muted ? QColor("#8ea0b2") : QColor("#e8f1fa"));
                p.drawText(item.rect.adjusted(14.0, 0.0, -8.0, 0.0),
                           Qt::AlignVCenter | Qt::AlignLeft, item.label);
            }
        };
        drawMockMenu(g.secTabRect, UiText::tr("Security"), g.secMenuRect, g.secMenuSeps,
                     g.secMenuItems);
        drawMockMenu(g.setTabRect, UiText::tr("Settings"), g.setMenuRect, g.setMenuSeps,
                     g.setMenuItems);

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
            p, QPointF(g.card1.left() + 56.0, g.card1.top() - 4.0),
            QPointF(g.sshRect.center().x() - 10.0, (g.card1.top() + g.sshRect.bottom()) * 0.5),
            QPointF(g.sshRect.center().x(), g.sshRect.bottom() + 6.0));

        drawCallout(
            p, g.card2, 2, UiText::tr("AI sharing · MCP JSON setup"),
            UiText::tr("Share session output read-only with multiple AI models via MCP."));
        drawCurvedArrow(
            p, QPointF(g.card2.left() - 4.0, g.card2.center().y() - 4.0),
            QPointF((g.card2.left() + g.aiPillRect.right()) * 0.5, g.aiPillRect.center().y() + 14.0),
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

    TutorialOverlay(QMainWindow *window, QAction *security, QAction *settings, QWidget *files,
                    QToolButton *vault, QLabel *status, QWidget *split = nullptr,
                    QTabBar *tabs = nullptr, QToolBar *bar = nullptr, QAction *splitAct = nullptr)
        : QWidget(window), host(window), securityAction(security), settingsAction(settings),
          filesPane(files), vaultButton(vault), statusLabel(status), toolBar(bar),
          splitAction(splitAct), splitButton(split), tabBar(tabs) {
        setObjectName("tutorialOverlay");
        setFocusPolicy(Qt::StrongFocus);
        setAttribute(Qt::WA_StyledBackground, false);
        setGeometry(window->rect());
        window->installEventFilter(this);
        if (filesPane)
            filesPane->installEventFilter(this);
        if (toolBar)
            toolBar->installEventFilter(this);
        refreshSplitButton();
        if (splitButton)
            splitButton->installEventFilter(this);
        if (tabBar)
            tabBar->installEventFilter(this);

        headerCard = new QFrame(this);
        headerCard->setObjectName("tutorialHeaderCard");
        headerCard->setAttribute(Qt::WA_StyledBackground, true);
        auto row = new QHBoxLayout(headerCard);
        row->setContentsMargins(14, 10, 12, 10);
        row->setSpacing(10);

        auto textCol = new QVBoxLayout;
        textCol->setContentsMargins(0, 0, 0, 0);
        textCol->setSpacing(2);
        auto titleRow = new QHBoxLayout;
        titleRow->setContentsMargins(0, 0, 0, 0);
        titleRow->setSpacing(8);
        headerTitle = new QLabel(UiText::tr("Rusty Plumber Quick Guide"), headerCard);
        headerTitle->setObjectName("tutorialHeaderTitle");
        pageBadge = new QLabel(QStringLiteral("1 / 2"), headerCard);
        pageBadge->setObjectName("tutorialPageBadge");
        titleRow->addWidget(headerTitle);
        titleRow->addWidget(pageBadge, 0, Qt::AlignVCenter);
        titleRow->addStretch(1);
        headerSub = new QLabel(UiText::tr("Use ←/→ to switch pages · Esc to close"), headerCard);
        headerSub->setObjectName("tutorialHeaderSub");
        textCol->addLayout(titleRow);
        textCol->addWidget(headerSub);
        row->addLayout(textCol);

        prevButton = new QPushButton(UiText::tr("‹ Previous"), headerCard);
        prevButton->setObjectName("tutorialPrevButton");
        prevButton->setCursor(Qt::PointingHandCursor);
        prevButton->setAutoDefault(false);
        prevButton->setFocusPolicy(Qt::NoFocus);
        connect(prevButton, &QPushButton::clicked, this, [this] { setPage(0); });
        row->addWidget(prevButton, 0, Qt::AlignVCenter);

        nextButton = new QPushButton(UiText::tr("Next ›"), headerCard);
        nextButton->setObjectName("tutorialNextButton");
        nextButton->setCursor(Qt::PointingHandCursor);
        nextButton->setAutoDefault(false);
        nextButton->setFocusPolicy(Qt::NoFocus);
        connect(nextButton, &QPushButton::clicked, this, [this] { setPage(1); });
        row->addWidget(nextButton, 0, Qt::AlignVCenter);

        closeButton = new QPushButton(UiText::tr("Close guide"), headerCard);
        closeButton->setObjectName("tutorialCloseButton");
        closeButton->setCursor(Qt::PointingHandCursor);
        closeButton->setAutoDefault(false);
        closeButton->setFocusPolicy(Qt::NoFocus);
        connect(closeButton, &QPushButton::clicked, this, [this] { dismiss(); });
        row->addWidget(closeButton, 0, Qt::AlignVCenter);

        updateHeaderControls();
        show();
        raise();
        setFocus();
        scheduleSync();
    }

    ~TutorialOverlay() override {
        if (host)
            host->removeEventFilter(this);
        if (filesPane)
            filesPane->removeEventFilter(this);
        if (toolBar)
            toolBar->removeEventFilter(this);
        if (splitButton)
            splitButton->removeEventFilter(this);
        if (tabBar)
            tabBar->removeEventFilter(this);
    }

    int page() const { return currentPage; }
    void setPage(int p) {
        const int next = qBound(0, p, 1);
        if (currentPage == next)
            return;
        currentPage = next;
        updateHeaderControls();
        setFocus(Qt::OtherFocusReason);
        update();
    }

#ifdef RP_SELF_TEST
    struct AnchorSnapshot {
        QRectF secTab;
        QRectF setTab;
        QRectF sftp;
        QPointF lockCenter;
    };
    AnchorSnapshot debugAnchors() const {
        const auto g = computeLayout();
        return {g.secTabRect, g.setTabRect, g.sftpRect, g.lockCenter};
    }
#endif

    void retranslate() {
        if (headerTitle)
            headerTitle->setText(UiText::tr("Rusty Plumber Quick Guide"));
        if (headerSub)
            headerSub->setText(UiText::tr("Use ←/→ to switch pages · Esc to close"));
        if (prevButton)
            prevButton->setText(UiText::tr("‹ Previous"));
        if (nextButton)
            nextButton->setText(UiText::tr("Next ›"));
        if (closeButton)
            closeButton->setText(UiText::tr("Close guide"));
        updateHeaderControls();
        update();
    }

    void dismiss() {
        if (host)
            host->removeEventFilter(this);
        if (filesPane)
            filesPane->removeEventFilter(this);
        if (toolBar)
            toolBar->removeEventFilter(this);
        if (splitButton)
            splitButton->removeEventFilter(this);
        if (tabBar)
            tabBar->removeEventFilter(this);
        hide();
        auto cb = std::move(closed);
        deleteLater();
        if (cb)
            cb();
    }
};
