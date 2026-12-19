// SPDX-License-Identifier: GPL-3.0-or-later

#include "keyboard.h"

#include <QCoreApplication>
#include <QKeySequence>
#include <algorithm>

namespace {
PinchText borrowed(const QByteArray &bytes)
{
    return {reinterpret_cast<const std::uint8_t *>(bytes.data()), std::size_t(bytes.size())};
}

// Translate Qt events to the portable codes used by pinch64-sdl.
std::uint8_t code(int key)
{
    switch (key) {
    case Qt::Key_Left: return '<';
    case Qt::Key_Right: return '>';
    case Qt::Key_Up: return '^';
    case Qt::Key_Down: return 'v';
    case Qt::Key_Enter:
    case Qt::Key_Return: return '\r';
    default:
        if ((key >= Qt::Key_A && key <= Qt::Key_Z)
            || (key >= Qt::Key_0 && key <= Qt::Key_9) || key == Qt::Key_Space)
            return std::uint8_t(key);
        return 0;
    }
}

int qtKey(std::uint8_t value)
{
    switch (value) {
    case '<': return Qt::Key_Left;
    case '>': return Qt::Key_Right;
    case '^': return Qt::Key_Up;
    case 'v': return Qt::Key_Down;
    case '\r': return Qt::Key_Return;
    default: return value;
    }
}
}

Keyboard::Keyboard(const QString &profile) : m_profile(profile.toUtf8())
{
    if (!pinch_keyboard_load(borrowed(m_profile), &m_keys))
        m_warning = QCoreApplication::translate("Keyboard",
            "Pinch64 used default keys at startup. Check keyboard.bin in the profile folder.");
}

int Keyboard::bit(int key) const
{
    const auto end = std::end(m_keys.codes);
    const auto match = std::find(m_keys.codes, end, code(key));
    return match == end ? -1 : int(match - m_keys.codes);
}

QStringList Keyboard::labels() const
{
    QStringList labels;
    for (auto key : m_keys.codes)
        labels.append(QKeySequence(qtKey(key)).toString(QKeySequence::NativeText));
    return labels;
}

QString Keyboard::bind(int index, int key)
{
    return change(false, index, key);
}

QString Keyboard::reset()
{
    return change(true, 0, 0);
}

QString Keyboard::change(bool reset, int index, int key)
{
    switch (pinch_keyboard_change(borrowed(m_profile), &m_keys, reset, std::size_t(index), code(key))) {
    case PinchKeyChange::Saved:
        return {};
    case PinchKeyChange::Invalid:
        return QCoreApplication::translate("Keyboard", "Press A–Z, a digit, an arrow key, Space or Enter.");
    case PinchKeyChange::Unsynced:
        return QCoreApplication::translate("Keyboard", "Keys changed, but disk sync failed. Retry to confirm the save.");
    default:
        return QCoreApplication::translate("Keyboard",
            "Keys unchanged. Check the profile folder or restart if another window changed the bindings.");
    }
}
