#pragma once
#include <QtGlobal>
struct FrameGate {
    qint64 next = 0;
    bool dirty = false, visible = false;
    int fps = 60;
    qint64 waitNs(qint64 now) const {
        if (!dirty || !visible)
            return -1;
        return qMax<qint64>(0, next - now);
    }
    bool take(qint64 now) {
        if (waitNs(now) != 0)
            return false;
        dirty = false;
        next = now + (1000000000LL + fps - 1) / fps;
        return true;
    }
};
