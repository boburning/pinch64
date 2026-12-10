// SPDX-License-Identifier: GPL-3.0-or-later

#include "player.h"

#include <QAccessible>
#include <QFile>
#include <QQmlApplicationEngine>
#include <QQuickStyle>
#include <QQuickWindow>
#include <QSGRendererInterface>
#include <QTemporaryDir>
#include <QTest>

namespace {
QQuickItem *item(QQuickWindow *window, const char *name)
{
    return window->findChild<QQuickItem *>(QString::fromLatin1(name));
}

void press(QQuickItem *button)
{
    QVERIFY(button && button->isVisible() && button->isEnabled());
    auto *accessible = QAccessible::queryAccessibleInterface(button);
    QVERIFY(accessible);
    QCOMPARE(accessible->role(), QAccessible::Button);
    QVERIFY(!accessible->text(QAccessible::Name).isEmpty());
    auto *action = accessible->actionInterface();
    QVERIFY(action && action->actionNames().contains(QAccessibleActionInterface::pressAction()));
    action->doAction(QAccessibleActionInterface::pressAction());
}

// Read a point in the actual Qt scene graph. Compare the five useful bits of
// each channel to the fixture's two independently specified fill colors.
QString center(QQuickWindow *window, QQuickItem *view)
{
    const auto frame = window->grabWindow();
    if (frame.isNull())
        return {};
    const auto point = view->mapToScene(QPointF(view->width() / 2, view->height() / 2));
    const auto color = frame.pixelColor((point * frame.devicePixelRatio()).toPoint());
    return QStringLiteral("%1,%2,%3").arg(color.red() >> 3).arg(color.green() >> 3).arg(color.blue() >> 3);
}
}

class Workflow : public QObject {
    Q_OBJECT

private slots:
    void playPauseAndReturn();
};

void Workflow::playPauseAndReturn()
{
    QQuickStyle::setStyle(QStringLiteral("Basic"));
    QTemporaryDir profile;
    QVERIFY(profile.isValid());
    PlayerModel player(profile.path(), {});
    QVERIFY(player.ready());
    QQmlApplicationEngine engine;
    engine.setInitialProperties({{QStringLiteral("player"), QVariant::fromValue(&player)}});
    engine.loadFromModule(QStringLiteral("Pinch64.Player"), QStringLiteral("Main"));
    QCOMPARE(engine.rootObjects().size(), 1);
    auto *window = qobject_cast<QQuickWindow *>(engine.rootObjects().constFirst());
    QVERIFY(window);
    QVERIFY(QTest::qWaitForWindowExposed(window));
    window->requestActivate();
    QVERIFY(QTest::qWaitForWindowActive(window));

    const auto *open = item(window, "openGameButton");
    QVERIFY(open && open->hasActiveFocus());
    QTest::keyClick(window, Qt::Key_Space);
    auto *picker = window->findChild<QObject *>(QStringLiteral("gamePicker"));
    QVERIFY(picker);
    QTRY_VERIFY(picker->property("visible").toBool());
    QVERIFY(QMetaObject::invokeMethod(picker, "reject"));
    QTRY_VERIFY(!picker->property("visible").toBool());
    // A synthetic rejection can leave activation with the closed platform
    // dialog on QPA plugins without a window manager.
    window->requestActivate();
    QVERIFY(QTest::qWaitForWindowActive(window));
    QTRY_VERIFY(open->hasActiveFocus());
    QCOMPARE(player.phase(), PlayerModel::Home);

    const auto fixture = QUrl::fromLocalFile(QString::fromLocal8Bit(qgetenv("PINCH64_QT_FIXTURE")));
    QVERIFY(QFile::exists(fixture.toLocalFile()));
    // With the native picker closed, set up this half of the test at the same
    // normal open command used by the picker. Gameplay actions are UI events.
    player.openGame(fixture);
    QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Playing, 15000);
    auto *view = item(window, "gameView");
    QVERIFY(view);
    QTRY_VERIFY(view->hasActiveFocus());
    QTRY_COMPARE_WITH_TIMEOUT(center(window, view), QStringLiteral("31,0,0"), 15000);
    QTest::keyPress(window, Qt::Key_X);
    QTRY_COMPARE_WITH_TIMEOUT(center(window, view), QStringLiteral("0,31,0"), 15000);
    QTest::keyClick(window, Qt::Key_Escape);
    QTRY_COMPARE(player.phase(), PlayerModel::Paused);
    const auto pausedAt = player.guestTicks();
    auto *resume = item(window, "resumeButton");
    QTRY_VERIFY(resume && resume->hasActiveFocus());
    QTest::keyRelease(window, Qt::Key_X);
    window->resize(640, 440);
    QTRY_COMPARE(view->width(), 640);
    QCOMPARE(player.guestTicks(), pausedAt);
    press(resume);
    QTRY_COMPARE(player.phase(), PlayerModel::Playing);
    QTRY_VERIFY(view->hasActiveFocus());
    QTRY_VERIFY(player.guestTicks() > pausedAt);
    QTRY_COMPARE_WITH_TIMEOUT(center(window, view), QStringLiteral("31,0,0"), 15000);

    QTest::keyClick(window, Qt::Key_F11);
    QTRY_COMPARE(window->visibility(), QWindow::FullScreen);
    QTRY_COMPARE_WITH_TIMEOUT(center(window, view), QStringLiteral("31,0,0"), 15000);
    QTest::keyClick(window, Qt::Key_F11);
    QTRY_COMPARE(window->visibility(), QWindow::Windowed);

    window->setPersistentSceneGraph(false);
    window->setPersistentGraphics(false);
    window->hide();
    QTRY_VERIFY(!window->isExposed());
    window->releaseResources();
    if (window->rendererInterface()->graphicsApi() != QSGRendererInterface::Software)
        QTRY_VERIFY(!window->isSceneGraphInitialized());
    window->show();
    QVERIFY(QTest::qWaitForWindowExposed(window));
    window->requestActivate();
    QVERIFY(QTest::qWaitForWindowActive(window));
    QTRY_COMPARE_WITH_TIMEOUT(center(window, view), QStringLiteral("31,0,0"), 15000);
    QTest::keyClick(window, Qt::Key_Escape);
    QTRY_COMPARE(player.phase(), PlayerModel::Paused);
    auto *returnButton = item(window, "returnButton");
    press(returnButton);
    QTRY_COMPARE(player.phase(), PlayerModel::Home);
    QTRY_VERIFY(open->hasActiveFocus());
    QCOMPARE(player.pending(), PlayerModel::None);
}

QTEST_MAIN(Workflow)
#include "workflow.moc"
