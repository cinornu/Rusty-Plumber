#pragma once
#include <QColor>
#include <QFont>
#include <QFontMetricsF>
#include <QHash>
#include <QPainter>
#include <QPixmap>
#include <QSet>
#include <QWidget>
#include <QtMath>
#include <cmath>
#include <cstdint>
#include <memory>
#include <vector>

struct GlyphAtlasKey {
    uint32_t cp = 0;
    QRgb fg = 0;
    uint8_t flags = 0; // bit 0: bold, bit 1: wide
    bool operator==(const GlyphAtlasKey &o) const {
        return cp == o.cp && fg == o.fg && flags == o.flags;
    }
};

inline size_t qHash(const GlyphAtlasKey &k, size_t seed = 0) noexcept {
    const uint64_t a = (uint64_t(k.cp) << 32) | uint64_t(k.fg);
    return qHashMulti(seed, a, k.flags);
}

inline bool decodeSingleBmpUtf8(const char *data, size_t len, uint32_t &out) noexcept {
    if (len == 0)
        return false;
    const auto b0 = static_cast<unsigned char>(data[0]);
    if (b0 < 0x80) {
        if (len != 1)
            return false;
        out = b0;
        return true;
    }
    if ((b0 & 0xE0) == 0xC0) {
        if (len != 2)
            return false;
        const auto b1 = static_cast<unsigned char>(data[1]);
        if ((b1 & 0xC0) != 0x80)
            return false;
        const uint32_t cp = ((b0 & 0x1Fu) << 6) | (b1 & 0x3Fu);
        if (cp < 0x80)
            return false;
        out = cp;
        return true;
    }
    if ((b0 & 0xF0) == 0xE0) {
        if (len != 3)
            return false;
        const auto b1 = static_cast<unsigned char>(data[1]);
        const auto b2 = static_cast<unsigned char>(data[2]);
        if ((b1 & 0xC0) != 0x80 || (b2 & 0xC0) != 0x80)
            return false;
        const uint32_t cp = ((b0 & 0x0Fu) << 12) | ((b1 & 0x3Fu) << 6) | (b2 & 0x3Fu);
        if (cp < 0x800 || (cp >= 0xD800 && cp <= 0xDFFF))
            return false;
        out = cp;
        return true;
    }
    return false;
}

class GlyphAtlas final {
    static constexpr int kSheetPx = 1024;
    static constexpr int kPadLogX = 1;
    static constexpr int kMaxSharedAtlases = 4;
    static constexpr int kMaxOverflowCache = 4096;

    struct Slot {
        int pxX = 0;
        int pxY = 0;
        int pxW = 0;
        int pxH = 0;
    };

    struct Spec {
        QString fontKey;
        QString boldKey;
        QStringList families;
        int dprMilli = 1000;
        int dpiX = 96;
        int dpiY = 96;
        int cwMilli = 0;
        int chMilli = 0;
        int baseMilli = 0;
        bool operator==(const Spec &o) const {
            return fontKey == o.fontKey && boldKey == o.boldKey && families == o.families &&
                   dprMilli == o.dprMilli && dpiX == o.dpiX && dpiY == o.dpiY &&
                   cwMilli == o.cwMilli && chMilli == o.chMilli && baseMilli == o.baseMilli;
        }
    };

    Spec spec{};
    qreal dpr = 1.0;
    qreal cw = 0;
    qreal ch = 0;
    qreal baseline = 0;
    QFont regularFont;
    QFont boldFont;
    QFontMetricsF regularMetrics{QFont()};
    QFontMetricsF boldMetrics{QFont()};
    int pxTileH = 0;
    int pxNarrowW = 0;
    int pxWideW = 0;
    int penX = 0;
    int penY = 0;
    uint64_t rasterizes = 0;
    uint64_t hits = 0;
    QPixmap sheet;
    QHash<GlyphAtlasKey, Slot> slotsMap;
    QSet<uint64_t> overflowCache;

    static uint64_t shapeKey(const GlyphAtlasKey &k) noexcept {
        return (uint64_t(k.cp) << 8) | uint64_t(k.flags);
    }

    void resetStorage() {
        slotsMap.clear();
        overflowCache.clear();
        penX = 0;
        penY = 0;
        if (sheet.isNull() || sheet.width() != kSheetPx || sheet.height() != kSheetPx)
            sheet = QPixmap(kSheetPx, kSheetPx);
        sheet.setDevicePixelRatio(1.0);
        sheet.fill(Qt::transparent);
    }

    bool allocateSlot(int pxW, int pxH, Slot &out) {
        if (pxW <= 0 || pxH <= 0 || pxW > kSheetPx || pxH > kSheetPx)
            return false;
        if (penX + pxW > kSheetPx) {
            penX = 0;
            penY += pxTileH;
        }
        if (penY + pxH > kSheetPx)
            return false;
        out = Slot{penX, penY, pxW, pxH};
        penX += pxW;
        return true;
    }

    bool fitsInSlot(const GlyphAtlasKey &key) const {
        const auto &fm = (key.flags & 1u) ? boldMetrics : regularMetrics;
        const QChar ch16(static_cast<ushort>(key.cp));
        const QRectF tight = fm.tightBoundingRect(QString(&ch16, 1));
        if (tight.isEmpty())
            return true;
        const qreal spanW = (key.flags & 2u) ? cw * 2.0 : cw;
        return tight.left() >= -kPadLogX + 0.25 && tight.right() <= spanW + kPadLogX - 0.25 &&
               baseline + tight.top() >= 0.25 && baseline + tight.bottom() <= ch - 0.25;
    }

    void rasterize(const GlyphAtlasKey &key, const Slot &slot) {
        QPainter ap(&sheet);
        ap.setRenderHint(QPainter::TextAntialiasing);
        ap.setClipRect(slot.pxX, slot.pxY, slot.pxW, slot.pxH);
        ap.translate(slot.pxX, slot.pxY);
        const qreal sheetDpiY = qMax(1, sheet.logicalDpiY());
        const qreal dpiScale = spec.dpiY / sheetDpiY;
        ap.scale(dpr * dpiScale, dpr * dpiScale);
        ap.setPen(QColor::fromRgba(key.fg));
        ap.setFont((key.flags & 1u) ? boldFont : regularFont);
        const QChar ch16(static_cast<ushort>(key.cp));
        ap.drawText(QPointF(kPadLogX / dpiScale, baseline / dpiScale), QString(&ch16, 1));
        ap.end();
        ++rasterizes;
    }

  public:
    void configure(const QWidget *widget, const QFont &regular, const QFont &bold, qreal cellW,
                   qreal cellH, qreal base) {
        const qreal curDpr = qMax<qreal>(1.0, widget->devicePixelRatioF());
        const int curDpiX = qMax(72, widget->logicalDpiX());
        const int curDpiY = qMax(72, widget->logicalDpiY());
        spec = Spec{regular.key(),       bold.key(),          regular.families(),
                    qRound(curDpr * 1000.0), curDpiX,         curDpiY,
                    qRound(cellW * 1000.0),  qRound(cellH * 1000.0), qRound(base * 1000.0)};
        dpr = curDpr;
        cw = cellW;
        ch = cellH;
        baseline = base;
        regularFont = regular;
        boldFont = bold;
        regularMetrics = QFontMetricsF(regular, widget);
        boldMetrics = QFontMetricsF(bold, widget);
        pxTileH = qMax(1, qCeil(cellH * curDpr));
        pxNarrowW = qMax(1, qCeil((cellW + 2 * kPadLogX) * curDpr));
        pxWideW = qMax(1, qCeil((cellW * 2 + 2 * kPadLogX) * curDpr));
        resetStorage();
    }

    static GlyphAtlas &sharedFor(const QWidget *widget, const QFont &regular, const QFont &bold,
                                 qreal cellW, qreal cellH, qreal base) {
        const qreal curDpr = qMax<qreal>(1.0, widget->devicePixelRatioF());
        const int curDpiX = qMax(72, widget->logicalDpiX());
        const int curDpiY = qMax(72, widget->logicalDpiY());
        Spec target{regular.key(),       bold.key(),          regular.families(),
                    qRound(curDpr * 1000.0), curDpiX,         curDpiY,
                    qRound(cellW * 1000.0),  qRound(cellH * 1000.0), qRound(base * 1000.0)};
        struct Entry {
            Spec key;
            std::unique_ptr<GlyphAtlas> atlas;
            uint64_t stamp = 0;
        };
        static std::vector<Entry> pool;
        static bool cleanupRegistered = false;
        if (!cleanupRegistered) {
            cleanupRegistered = true;
            qAddPostRoutine([] { pool.clear(); });
        }
        static uint64_t tick = 0;
        ++tick;
        for (auto &entry : pool) {
            if (entry.key == target) {
                entry.stamp = tick;
                return *entry.atlas;
            }
        }
        auto created = std::make_unique<GlyphAtlas>();
        created->configure(widget, regular, bold, cellW, cellH, base);
        GlyphAtlas *ptr = created.get();
        if (int(pool.size()) < kMaxSharedAtlases) {
            pool.push_back(Entry{std::move(target), std::move(created), tick});
        } else {
            auto oldest = pool.begin();
            for (auto it = pool.begin() + 1; it != pool.end(); ++it)
                if (it->stamp < oldest->stamp)
                    oldest = it;
            *oldest = Entry{std::move(target), std::move(created), tick};
        }
        return *ptr;
    }

    void flush(QPainter &p, std::vector<QPainter::PixmapFragment> &fragments) const {
        if (fragments.empty())
            return;
        p.save();
        if (!qFuzzyCompare(dpr, 1.0)) {
            const qreal invDpr = 1.0 / dpr;
            p.scale(invDpr, invDpr);
        }
        p.drawPixmapFragments(fragments.data(), int(fragments.size()), sheet);
        p.restore();
        fragments.clear();
    }

    bool enqueue(QPainter &p, std::vector<QPainter::PixmapFragment> &fragments,
                 const GlyphAtlasKey &key, qreal destX, qreal destY) {
        const int pxW = (key.flags & 2u) ? pxWideW : pxNarrowW;
        if (pxW > kSheetPx || pxTileH > kSheetPx)
            return false;
        const uint64_t sk = shapeKey(key);
        if (overflowCache.contains(sk))
            return false;
        auto it = slotsMap.constFind(key);
        Slot slot{};
        if (it != slotsMap.constEnd()) {
            slot = it.value();
            ++hits;
        } else {
            if (!fitsInSlot(key)) {
                if (overflowCache.size() >= kMaxOverflowCache)
                    overflowCache.clear();
                overflowCache.insert(sk);
                return false;
            }
            if (!allocateSlot(pxW, pxTileH, slot)) {
                flush(p, fragments);
                resetStorage();
                if (!allocateSlot(pxW, pxTileH, slot))
                    return false;
            }
            rasterize(key, slot);
            slotsMap.insert(key, slot);
        }
        const qreal pxDestX = std::round((destX - kPadLogX) * dpr);
        const qreal pxDestY = std::round(destY * dpr);
        const QPointF center(pxDestX + slot.pxW * 0.5, pxDestY + slot.pxH * 0.5);
        const QRectF src(slot.pxX, slot.pxY, slot.pxW, slot.pxH);
        fragments.push_back(QPainter::PixmapFragment::create(center, src));
        return true;
    }

    int cachedCount() const { return int(slotsMap.size()); }
    int overflowCount() const { return int(overflowCache.size()); }
    static constexpr int maxOverflowCount() { return kMaxOverflowCache; }
    uint64_t rasterizeCount() const { return rasterizes; }
    uint64_t hitCount() const { return hits; }
};
