// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once

#include <QStringList>
#include "bridge.h"

class Keyboard final {
public:
    explicit Keyboard(const QString &profile);

    int bit(int qtKey) const;
    QStringList labels() const;
    QString bind(int index, int qtKey);
    QString reset();
    QString warning() const { return m_warning; }

private:
    QString change(bool reset, int index, int qtKey);

    QByteArray m_profile;
    PinchKeys m_keys{};
    QString m_warning;
};
