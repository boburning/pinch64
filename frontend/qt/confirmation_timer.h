// SPDX-License-Identifier: GPL-3.0-or-later
#ifndef PINCH64_CONFIRMATION_TIMER_H
#define PINCH64_CONFIRMATION_TIMER_H

#include <QtCore/QTimer>
#include <QtQml/qqmlregistration.h>

struct ConfirmationTimerRegistration {
    Q_GADGET
    QML_FOREIGN(QTimer)
    QML_NAMED_ELEMENT(ConfirmationTimer)
};

#endif
