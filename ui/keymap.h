#pragma once
#include <QKeyEvent>

inline char extendedKeypadKey(int key, Qt::KeyboardModifiers mods) {
    if (mods != Qt::KeypadModifier)
        return 0;
    static constexpr int aliases[] = {Qt::Key_End,      Qt::Key_Down, Qt::Key_PageDown,
                                      Qt::Key_Left,     Qt::Key_Clear, Qt::Key_Right,
                                      Qt::Key_Home,     Qt::Key_Up, Qt::Key_PageUp};
    for (int i = 0; i < 9; ++i)
        if (key == Qt::Key_1 + i || key == aliases[i])
            return "bjnh.lyku"[i];
    return 0;
}

inline QByteArray terminalKey(int key, Qt::KeyboardModifiers mods, bool appCursor) {
    const int modifier = 1 + (mods.testFlag(Qt::ShiftModifier) ? 1 : 0) +
                         (mods.testFlag(Qt::AltModifier) ? 2 : 0) +
                         (mods.testFlag(Qt::ControlModifier) ? 4 : 0);
    auto suffix = modifier > 1 ? ";" + QByteArray::number(modifier) : QByteArray();
    if (key == Qt::Key_Backtab || (key == Qt::Key_Tab && mods.testFlag(Qt::ShiftModifier)))
        return "\x1b[Z";
    if (key == Qt::Key_Backspace && mods.testFlag(Qt::ControlModifier))
        return mods.testFlag(Qt::AltModifier) ? "\x1b\x08" : "\x08";
    char final = 0;
    if (key >= Qt::Key_Left && key <= Qt::Key_Down)
        final = "DACB"[key - Qt::Key_Left];
    else if (key == Qt::Key_Home || key == Qt::Key_End)
        final = key == Qt::Key_Home ? 'H' : 'F';
    else if (key >= Qt::Key_F1 && key <= Qt::Key_F4) {
        final = "PQRS"[key - Qt::Key_F1];
        appCursor = true;
    }
    if (final)
        return modifier > 1 ? "\x1b[1" + suffix + final
                            : QByteArray(appCursor ? "\x1bO" : "\x1b[") + final;
    int number = 0;
    if (key >= Qt::Key_F5 && key <= Qt::Key_F12) {
        constexpr int codes[] = {15, 17, 18, 19, 20, 21, 23, 24};
        number = codes[key - Qt::Key_F5];
    } else if (key == Qt::Key_Insert || key == Qt::Key_Delete)
        number = key == Qt::Key_Insert ? 2 : 3;
    else if (key == Qt::Key_PageUp || key == Qt::Key_PageDown)
        number = key == Qt::Key_PageUp ? 5 : 6;
    return number ? "\x1b[" + QByteArray::number(number) + suffix + "~" : QByteArray();
}

inline int scrollSteps(int &remainder, int delta, int unit) {
    remainder += delta;
    const auto steps = remainder / unit;
    remainder %= unit;
    return steps;
}
