// SPDX-License-Identifier: GPL-3.0-or-later

#include "player.h"
#include "pseudolocale.h"

#include <QAccessible>
#include <QColor>
#include <QCryptographicHash>
#include <QDir>
#include <QDirIterator>
#include <QDragEnterEvent>
#include <QFile>
#include <QGuiApplication>
#include <QJsonDocument>
#include <QJsonObject>
#include <QKeyEvent>
#include <QMap>
#include <QMimeData>
#include <QPointer>
#include <QScopeGuard>
#include <QQmlApplicationEngine>
#include <QQuickStyle>
#include <QQuickWindow>
#include <QRegularExpression>
#include <QSGRendererInterface>
#include <QDateTime>
#include <QSet>
#include <QSignalSpy>
#include <QStringList>
#include <QTemporaryDir>
#include <QXmlStreamReader>
#include <QTest>
#include <QtEndian>
#include <QThread>
#include <algorithm>
#include <utility>
#include <cmath>
#include <limits>

#ifdef Q_OS_LINUX
#include <QAbstractEventDispatcher>
#include <xcb/xcb.h>
#endif

namespace {
constexpr int UseProfile = 3;

QQuickItem *item(QQuickWindow *window, const char *name)
{
    return window->findChild<QQuickItem *>(QString::fromLatin1(name));
}

// QML Repeater delegates belong to the visual tree, which can differ
// from the QObject ownership tree searched by item().
QQuickItem *visualItem(QQuickItem *root, const QString &name)
{
    if (root->objectName() == name)
        return root;
    for (auto *child : root->childItems()) {
        if (auto *found = visualItem(child, name))
            return found;
    }
    return nullptr;
}

// XCB can activate a separate dialog window after visible becomes
// true. Dismissing it too early can leave that window holding focus.
bool pickerReady(QQuickWindow *window, QObject *dialog, QWindow *previous = nullptr)
{
    auto *focused = QGuiApplication::focusWindow();
    return dialog->property("visible").toBool()
        && (QGuiApplication::platformName() != QStringLiteral("xcb")
            || (focused && focused != window && focused != previous));
}

bool visibleFocus(QQuickItem *control, const QQuickItem *viewport = nullptr)
{
    const auto *ring = control->findChild<QQuickItem *>(QStringLiteral("focusRing"));
    return control->hasActiveFocus() && ring && ring->isVisible()
        && (!viewport || viewport->boundingRect().contains(ring->mapRectToItem(viewport, ring->boundingRect())));
}

// Screen readers announce every accessible item that receives focus, so a
// transition should not pass through another control on its way.
class FocusTrail
{
public:
    explicit FocusTrail(QQuickWindow *window)
        : m_connection(QObject::connect(window, &QQuickWindow::activeFocusItemChanged, window, [this, window] {
              m_items.append(window->activeFocusItem());
          }))
    {
    }
    ~FocusTrail() { QObject::disconnect(m_connection); }
    bool visited(const QQuickItem *item) const
    {
        return std::any_of(m_items.cbegin(), m_items.cend(), [item](const auto &visited) { return visited == item; });
    }
    QString describe() const
    {
        QStringList names;
        for (const auto &item : m_items)
            names << (item ? item->objectName().isEmpty() ? QString::fromLatin1(item->metaObject()->className()) : item->objectName()
                           : QStringLiteral("null"));
        return names.join(QStringLiteral(" > "));
    }

private:
    QList<QPointer<QQuickItem>> m_items;
    QMetaObject::Connection m_connection;
};

// A temporary folder template with accents, CJK, an emoji and a space.
QString unicodeTemplate(const QString &stem)
{
    return QDir::temp().filePath(QStringLiteral("pinch64 %1 ü ゲーム 🎮-XXXXXX").arg(stem));
}

qsizetype nonzeroAudioBytes(const QString &path)
{
    QFile file(path);
    if (!file.open(QIODevice::ReadOnly))
        return 0;
    const QByteArray bytes = file.readAll();
    return std::count_if(bytes.cbegin(), bytes.cend(), [](char byte) { return byte != 0; });
}

QByteArray receiptEntry(const QByteArray &bytes, const QString &name)
{
    return QCryptographicHash::hash(bytes, QCryptographicHash::Sha256).toHex()
        + "  " + name.toLatin1() + '\n';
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

void pickerClosed(QQuickWindow *window, QObject *dialog)
{
    QTRY_VERIFY(!dialog->property("visible").toBool());
    if (QGuiApplication::platformName() == QStringLiteral("offscreen"))
        window->requestActivate();
    QTRY_COMPARE(QGuiApplication::focusWindow(), window);
}

void verifySetupFocus(QQuickWindow *window, QQuickItem *button)
{
    auto *view = item(window, "homeView");
    QVERIFY(view);
    // Offscreen can give the button transient focus before the queued
    // restoration runs. Sending Space then can lose its release.
    QTRY_VERIFY(!window->property("focusRestorePending").toBool() && visibleFocus(button));
    QTRY_VERIFY(view->boundingRect().contains(button->mapRectToItem(view, button->boundingRect())));
}

void cancelSetupPicker(QQuickWindow *window, QObject *picker, QQuickItem *button)
{
    press(button);
    QTRY_VERIFY(pickerReady(window, picker));
    if (QGuiApplication::platformName() == QStringLiteral("xcb"))
        QTest::keyClick(QGuiApplication::focusWindow(), Qt::Key_Escape);
    else
        QVERIFY(QMetaObject::invokeMethod(picker, "reject"));
    pickerClosed(window, picker);
    verifySetupFocus(window, button);
}

// Retry from the keyboard after cancelling both the picker and a ZIP choice.
// A retry that falls back to ordinary Open can write saves before Pause.
void retrySetupOpen(QQuickWindow *window, QQuickItem *button, const QUrl &file)
{
    auto *picker = window->findChild<QObject *>(QStringLiteral("gamePicker"));
    auto *games = item(window, "archiveGames");
    QVERIFY(picker && games);
    cancelSetupPicker(window, picker, button);

    const auto archive = QUrl::fromLocalFile(QString::fromLocal8Bit(qgetenv("PINCH64_QT_ZIP_FIXTURE")));
    QVERIFY(picker->setProperty("selectedFile", archive));
    QTest::keyClick(window, Qt::Key_Space);
    QTRY_VERIFY(pickerReady(window, picker));
    QVERIFY(QMetaObject::invokeMethod(picker, "accept"));
    pickerClosed(window, picker);
    QTRY_VERIFY(games->hasActiveFocus());
    QTest::keyClick(window, Qt::Key_Escape);
    verifySetupFocus(window, button);

    QVERIFY(picker->setProperty("selectedFile", file));
    QTest::keyClick(window, Qt::Key_Space);
    QTRY_VERIFY(pickerReady(window, picker));
    QVERIFY(QMetaObject::invokeMethod(picker, "accept"));
    pickerClosed(window, picker);
}

void verifyRecoveryDescriptions(QQuickWindow *window, QQuickItem *cancel, QQuickItem *replace,
                                const QString &identity, const QString &warningStart)
{
    const auto *warning = item(window, "recoveryConfirmationWarning");
    QVERIFY(warning);
    const auto warningText = warning->property("text").toString();
    QVERIFY(warningText.startsWith(warningStart));
    for (auto *button : {cancel, replace}) {
        const auto *accessible = QAccessible::queryAccessibleInterface(button);
        QVERIFY(accessible);
        const auto description = accessible->text(QAccessible::Description);
        QVERIFY2(description.contains(identity), qPrintable(button->objectName() + QStringLiteral(": ") + description));
        QVERIFY2(description.contains(warningText), qPrintable(button->objectName() + QStringLiteral(": ") + description));
    }
}

// Compare the five useful bits of each channel to the fixture's fill colors.
QString rgb5(const QColor &color)
{
    return QStringLiteral("%1,%2,%3").arg(color.red() >> 3).arg(color.green() >> 3).arg(color.blue() >> 3);
}

// Read a point in the actual Qt scene graph.
QString center(QQuickWindow *window, QQuickItem *view)
{
    const auto frame = window->grabWindow();
    if (frame.isNull())
        return {};
    const auto point = view->mapToScene(QPointF(view->width() / 2, view->height() / 2));
    return rgb5(frame.pixelColor((point * frame.devicePixelRatio()).toPoint()));
}

// Profile files by relative path, except the disk audio output and the
// advisory lock files, which stay by design (crates/pinch64-qt/src/progress.rs).
QMap<QString, QByteArray> profileContents(const QTemporaryDir &profile)
{
    QMap<QString, QByteArray> files;
    QDirIterator it(profile.path(), QDir::Files | QDir::Hidden, QDirIterator::Subdirectories);
    while (it.hasNext()) {
        QFile file(it.next());
        if (file.fileName().endsWith(QStringLiteral("audio.raw"))
            || file.fileName().endsWith(QStringLiteral(".lock")))
            continue;
        const auto name = QDir(profile.path()).relativeFilePath(file.fileName());
        files.insert(name, file.open(QIODevice::ReadOnly) ? file.readAll() : QByteArray("unreadable"));
    }
    return files;
}

// Visible text that skipped translation, or that a longer translation or
// larger font pushes past its item or the window's width. Data such as the
// game name is passed in. Repeater delegates and popups are in the visual
// tree.
QStringList localeProblems(QQuickWindow *window, const QStringList &data, bool translated)
{
    QStringList problems;
    QList<QQuickItem *> pending{window->contentItem()};
    while (!pending.isEmpty()) {
        auto *item = pending.takeLast();
        if (!item->isVisible() || item->opacity() == 0)
            continue;
        pending.append(item->childItems());
        // A control can leave the window while its text still fits it.
        if (item->inherits("QQuickControl") && !item->objectName().isEmpty()) {
            const auto box = item->mapRectToScene(item->boundingRect());
            if (box.left() < -1 || box.right() > window->width() + 1)
                problems << QStringLiteral("outside the window: %1 at %2..%3 of %4").arg(item->objectName(),
                    QString::number(box.left()), QString::number(box.right()), QString::number(window->width()));
        }
        if (!item->inherits("QQuickText"))
            continue;
        const auto text = item->property("text").toString();
        if (text.isEmpty() || data.contains(text))
            continue;
        const auto where = QStringLiteral("%1 (%2)").arg(text, item->parentItem()
            ? item->parentItem()->objectName() : QString());
        if (translated && !text.contains(u'⟦'))
            problems << QStringLiteral("untranslated: ") + where;
        // Wrapped text still overflows when one word is wider than the item.
        const auto scene = item->mapRectToScene(QRectF(0, 0, item->width(), item->height()));
        if (item->property("truncated").toBool())
            problems << QStringLiteral("truncated: ") + where;
        else if (item->property("contentWidth").toReal() > item->width() + 1
            || scene.left() < -1 || scene.right() > window->width() + 1)
            problems << QStringLiteral("overflows: %1 at %2..%3 of %4").arg(where,
                QString::number(scene.left()), QString::number(scene.right()),
                QString::number(window->width()));
    }
    return problems;
}

void verifyGuestVulkan(const QJsonObject &report)
{
    const auto guest = report.value("backend").toObject().value("guest_vulkan");
    QVERIFY(guest.isObject());
    const auto vulkan = guest.toObject();
    for (const auto *key : {"api_version", "vendor_id", "device_id", "driver_id", "driver_version"}) {
        const auto value = vulkan.value(QLatin1StringView(key)).toInteger(-1);
        QVERIFY2(value >= 0 && value <= std::numeric_limits<quint32>::max(), key);
    }
    // Vulkan packs the major version into bits 28 through 22.
    QVERIFY(((vulkan.value("api_version").toInteger() >> 22) & 0x7f) > 0);
    const QStringList types{QStringLiteral("cpu"), QStringLiteral("integrated_gpu"),
        QStringLiteral("discrete_gpu"), QStringLiteral("virtual_gpu"), QStringLiteral("other"),
        QStringLiteral("unknown")};
    QVERIFY(types.contains(vulkan.value("device_type").toString()));
    const auto rdram = vulkan.value("rdram").toString();
    QVERIFY(rdram == QStringLiteral("imported") || rdram == QStringLiteral("mirrored"));
    if (qEnvironmentVariable("PARALLEL_RDP_ALLOW_EXTERNAL_HOST") == QStringLiteral("0"))
        QCOMPARE(rdram, QStringLiteral("mirrored"));
}

void verifyNativeCpu(const QJsonValue &cpu, bool hasRun, bool reused = false)
{
#ifdef PINCH64_QT_NATIVE_CPU
    QVERIFY(cpu.isObject());
    const auto counters = cpu.toObject();
    for (const auto *key : {"native_retired", "reference_retired", "entries", "compiled_bytes"}) {
        const auto count = counters.value(QLatin1StringView(key)).toInteger(-1);
        QVERIFY2(hasRun ? count > 0 : count == 0, key);
    }
    const auto compilationNs = counters.value("compilation_ns").toInteger(-1);
    QVERIFY(hasRun ? compilationNs >= 0 : compilationNs == 0);
    const auto blocks = counters.value("reused_blocks").toInteger(-1);
    const auto retired = counters.value("reused_retired").toInteger(-1);
    QVERIFY(reused ? blocks > 0 : blocks == 0);
    QVERIFY(reused ? retired >= blocks : retired == 0);
    QVERIFY(retired <= counters.value("native_retired").toInteger(-1));
#else
    Q_UNUSED(hasRun);
    Q_UNUSED(reused);
    QVERIFY(cpu.isUndefined());
#endif
}
}

class Workflow : public QObject {
    Q_OBJECT

public:
    static void initMain()
    {
        configurePlayerWindowUpdates();
        // QTest sends synthetic accept/reject to the in-process Qt Quick
        // picker. Exercise the packaged platform picker through native UI.
        QCoreApplication::setAttribute(Qt::AA_DontUseNativeDialogs);
    }

private:
    QTranslator m_plurals;

private slots:
    void initTestCase();
    void keyboardProfile();
    void requestInputDigest();
    void windowTransitionsKeepPlay();
    void playPauseAndReturn();
    void explainMissingPicture();
    void retryAfterRendererFailure();
    void cancelOpening();
    void recoverAudioWhilePaused();
    void compactCardConfirmation();
    void compactArchiveChoice();
    void declaredExpansionPak();
    void titlePorts();
    void titleCardBinding();
    void unreadableTitleCardBinding();
    void unsupportedSetupPaks();
    void refuseUnmatchedSave_data();
    void refuseUnmatchedSave();
    void openPausedAndCopySaves();
    void restartGame();
    void endDuringCartridgeSave();
    void rejectedEepromWrite();
    void closeWithExternallyEditedProgress_data();
    void closeWithExternallyEditedProgress();
    void copyAndEndAfterFailedReturn();
    void createControllerCards();
    void refuseCartridgeSaveAsCard();
    void importRecoverySave();
    void importForeignSave();
    void endWithExternallyEditedClock();
    void pseudoLocale_data();
    void pseudoLocale();
    void pluralForms();
    void contrastPalettes_data();
    void contrastPalettes();

private:
    void exercise(const QTemporaryDir &profile, const QString &pcm, const QUrl &fixture, const QUrl &archive);
};

void Workflow::initTestCase()
{
    QVERIFY(installPluralForms(m_plurals));
}

void Workflow::keyboardProfile()
{
    QTemporaryDir profile;
    QVERIFY(profile.isValid());
    {
        Keyboard keys(profile.path());
        QCOMPARE(keys.bit(Qt::Key_X), 8);
        QCOMPARE(keys.bit(Qt::Key_Enter), 17);
        QVERIFY(!keys.bind(8, Qt::Key_Escape).isEmpty());
        QVERIFY(!keys.bind(18, Qt::Key_U).isEmpty());
        QVERIFY(keys.bind(8, Qt::Key_Enter).isEmpty());
        QCOMPARE(keys.bit(Qt::Key_Return), 8);
        QCOMPARE(keys.bit(Qt::Key_X), 17);
    }
    Keyboard reopened(profile.path());
    Keyboard stale(profile.path());
    QCOMPARE(reopened.bit(Qt::Key_Enter), 8);
    QCOMPARE(reopened.bit(Qt::Key_X), 17);
    QVERIFY(reopened.reset().isEmpty());
    QVERIFY(!stale.bind(8, Qt::Key_Q).isEmpty());
    QCOMPARE(Keyboard(profile.path()).bit(Qt::Key_X), 8);

    QFile file(profile.filePath(QStringLiteral("keyboard.bin")));
    QVERIFY(file.open(QIODevice::WriteOnly));
    const QByteArray future = "P64KEY\x02" "<>v^TGFHXCASZIKJL\r";
    QCOMPARE(file.write(future), future.size());
    file.close();
    Keyboard unknown(profile.path());
    QVERIFY(!unknown.warning().isEmpty());
    QVERIFY(!unknown.bind(8, Qt::Key_U).isEmpty());
    QCOMPARE(unknown.bit(Qt::Key_X), 8);
    QVERIFY(file.open(QIODevice::ReadOnly));
    QCOMPARE(file.readAll(), future);
}

void Workflow::compactArchiveChoice()
{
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
    auto font = window->property("font").value<QFont>();
    font.setPointSize(14);
    QVERIFY(window->setProperty("font", font));
    window->resize(420, 400);
    QVERIFY(QTest::qWaitForWindowExposed(window));
    window->requestActivate();
    QVERIFY(QTest::qWaitForWindowActive(window));

    // The only distinguishing text is in the middle of each member name.
    auto *dialog = window->findChild<QObject *>(QStringLiteral("archiveDialog"));
    auto *games = item(window, "archiveGames");
    QVERIFY(dialog && games);
    const QString path = QStringLiteral("Controller Test for Nintendo 64 - Revision %1 - Gameplay Edition with Audio.z64");
    const QString tall = QString(220, QLatin1Char('W'))
        + QStringLiteral(" - Revision 4.z64");
    QVERIFY(games->setProperty("model", QStringList{path.arg(1), path.arg(2), path.arg(3), tall, path.arg(5)}));
    QVERIFY(QMetaObject::invokeMethod(dialog, "open"));
    QTRY_VERIFY(games->hasActiveFocus());
    QCOMPARE(games->property("currentIndex").toInt(), -1);
    auto *openGame = item(window, "openArchiveGame");
    QVERIFY(openGame && !openGame->isEnabled());
    for (int i = 0; i < 3; ++i) {
        QTest::keyClick(window, Qt::Key_Down);
        QTRY_COMPARE(games->property("currentIndex").toInt(), i);
        auto *row = games->property("currentItem").value<QQuickItem *>();
        QVERIFY(row);
        QVERIFY(openGame->isEnabled());
        const auto *choice = QAccessible::queryAccessibleInterface(row);
        QVERIFY(choice);
        QVERIFY(choice->state().selected);
        QCOMPARE(choice->childCount(), 0);
        QCOMPARE(choice->text(QAccessible::Name), QStringLiteral("%1 of 5. %2").arg(i + 1).arg(path.arg(i + 1)));
        auto *label = row->property("contentItem").value<QQuickItem *>();
        QVERIFY(label);
        QVERIFY(label->property("text").toString().contains(path.arg(i + 1)));
        QTRY_VERIFY(label->property("lineCount").toInt() > 1);
        QVERIFY(!label->property("truncated").toBool());
        QTRY_VERIFY(games->boundingRect().contains(label->mapRectToItem(games, label->boundingRect())));
    }

    // Read an oversized name in both directions before crossing the row boundary.
    QTest::keyClick(window, Qt::Key_Down);
    QTRY_COMPARE(games->property("currentIndex").toInt(), 3);
    auto *row = games->property("currentItem").value<QQuickItem *>();
    QVERIFY(row);
    auto *label = row->property("contentItem").value<QQuickItem *>();
    QVERIFY(label);
    // Navigation includes the delegate padding, even when the last line just fits.
    const auto rowRect = [&] { return row->mapRectToItem(games, row->boundingRect()); };
    const auto nameRect = [&] { return label->mapRectToItem(games, label->boundingRect()); };
    QTRY_VERIFY(nameRect().top() >= -0.5);
    QTRY_VERIFY(nameRect().bottom() > games->height());
    for (int i = 0; i < 20 && rowRect().bottom() > games->height() + 0.5; ++i) {
        const auto before = nameRect().bottom();
        QVERIFY(QMetaObject::invokeMethod(dialog, "controllerCommand", Q_ARG(QVariant, int(PlayerModel::NextControl))));
        QCOMPARE(games->property("currentIndex").toInt(), 3);
        QTRY_VERIFY(nameRect().bottom() < before);
    }
    QVERIFY(nameRect().bottom() <= games->height());
    QTest::keyClick(window, Qt::Key_Down);
    QTRY_COMPARE(games->property("currentIndex").toInt(), 4);
    QTest::keyClick(window, Qt::Key_Up);
    QTRY_COMPARE(games->property("currentIndex").toInt(), 3);
    QCOMPARE(games->property("currentItem").value<QQuickItem *>(), row);
    QTRY_VERIFY(nameRect().bottom() <= games->height());
    for (int i = 0; i < 20 && rowRect().top() < -0.5; ++i) {
        const auto before = nameRect().top();
        QTest::keyClick(window, Qt::Key_Up);
        QCOMPARE(games->property("currentIndex").toInt(), 3);
        QTRY_VERIFY(nameRect().top() > before);
    }
    QVERIFY(nameRect().top() >= -0.5);
    QTest::keyClick(window, Qt::Key_Up);
    QTRY_COMPARE(games->property("currentIndex").toInt(), 2);
    QTest::keyClick(window, Qt::Key_Escape);
    QTRY_VERIFY(!dialog->property("visible").toBool());
}

void Workflow::compactCardConfirmation()
{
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
    auto font = window->property("font").value<QFont>();
    font.setPointSize(26);
    QVERIFY(window->setProperty("font", font));
    window->resize(420, 400);
    QVERIFY(QTest::qWaitForWindowExposed(window));
    window->requestActivate();
    QVERIFY(QTest::qWaitForWindowActive(window));

    // Exercise the layout without a game or a writable card. The model
    // has no pending warning, so the destructive action must stay disabled.
    auto *dialog = window->findChild<QObject *>(QStringLiteral("cardFormatConfirmDialog"));
    auto *warning = item(window, "cardConfirmationWarning");
    auto *stay = item(window, "stayPausedButton");
    auto *resume = item(window, "resumeAtCardRiskButton");
    QVERIFY(dialog && warning && stay && resume);
    QVERIFY(warning->setProperty("text", QStringLiteral(
        "Can’t verify Card 1 on controller 1. The game may erase saves or format the card.")));
    QVERIFY(QMetaObject::invokeMethod(dialog, "open"));
    QTRY_VERIFY(visibleFocus(stay));
    QVERIFY(!resume->isEnabled());
    auto *label = resume->property("contentItem").value<QQuickItem *>();
    QVERIFY(label);
    QTRY_VERIFY(label->property("lineCount").toInt() > 1);
    QTRY_VERIFY(label->property("paintedWidth").toReal() <= label->width());
    QTRY_VERIFY(label->property("paintedHeight").toReal() <= label->height());
    QTRY_VERIFY(window->contentItem()->boundingRect().contains(stay->mapRectToScene(stay->boundingRect())));
    QTest::keyClick(window, Qt::Key_Space);
    QTRY_VERIFY(!dialog->property("visible").toBool());
}

void Workflow::playPauseAndReturn()
{
    QQuickStyle::setStyle(QStringLiteral("Basic"));
    // Players keep profiles and games under non-ASCII folders and names.
    QTemporaryDir profile(unicodeTemplate(QStringLiteral("Profil")));
    QVERIFY(profile.isValid());
    QTemporaryDir games(unicodeTemplate(QStringLiteral("Spiele")));
    QVERIFY(games.isValid());
    const auto fixture = games.filePath(QStringLiteral("Füll-Eingabe ゲーム.z64"));
    const auto archive = games.filePath(QStringLiteral("Sammlung ñ 🎮.zip"));
    QVERIFY(QFile::copy(QString::fromLocal8Bit(qgetenv("PINCH64_QT_FIXTURE")), fixture));
    QVERIFY(QFile::copy(QString::fromLocal8Bit(qgetenv("PINCH64_QT_ZIP_FIXTURE")), archive));
    const auto pcm = profile.filePath(QStringLiteral("playback.raw"));
    qputenv("SDL_AUDIO_DRIVER", "disk");
    qputenv("SDL_AUDIO_DISK_OUTPUT_FILE", QFile::encodeName(pcm));
    exercise(profile, pcm, QUrl::fromLocalFile(fixture), QUrl::fromLocalFile(archive));
}

void Workflow::recoverAudioWhilePaused()
{
    if (QQuickStyle::name() != QStringLiteral("Basic"))
        QQuickStyle::setStyle(QStringLiteral("Basic"));
    QTemporaryDir profile;
    QVERIFY(profile.isValid());
    // SDL can initialize, but cannot open its device until the folder exists.
    const auto output = profile.filePath(QStringLiteral("output"));
    const auto pcm = output + QStringLiteral("/playback.raw");
    qputenv("SDL_AUDIO_DRIVER", "disk");
    qputenv("SDL_AUDIO_DISK_OUTPUT_FILE", QFile::encodeName(pcm));

    PlayerModel player(profile.path(), {});
    QVERIFY(player.ready());
    QQmlApplicationEngine engine;
    engine.setInitialProperties({{QStringLiteral("player"), QVariant::fromValue(&player)}});
    engine.loadFromModule(QStringLiteral("Pinch64.Player"), QStringLiteral("Main"));
    QCOMPARE(engine.rootObjects().size(), 1);
    auto *window = qobject_cast<QQuickWindow *>(engine.rootObjects().constFirst());
    QVERIFY(window);
    window->resize(420, 400);
    QVERIFY(QTest::qWaitForWindowExposed(window));
    window->requestActivate();
    QVERIFY(QTest::qWaitForWindowActive(window));

    auto *status = item(window, "playStatus");
    auto *view = item(window, "gameView");
    auto *resume = item(window, "resumeButton");
    QVERIFY(status && view && resume);
    QVERIFY(!player.audioUnavailable());
    const auto game = QUrl::fromLocalFile(QString::fromLocal8Bit(qgetenv("PINCH64_QT_FIXTURE")));
    player.openGame(game);
    QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Playing, 15000);
    QTRY_VERIFY(view->hasActiveFocus());
    QTRY_COMPARE_WITH_TIMEOUT(center(window, view), QStringLiteral("0,0,31"), 15000);
    QVERIFY(player.audioUnavailable());
    QTRY_VERIFY(status->isVisible() && status->property("text").toString().contains(QStringLiteral("sound settings")));
    // Start held in the game must not activate Resume on release.
    QTest::keyPress(window, Qt::Key_Return);
    QTest::keyClick(window, Qt::Key_Escape);
    QTRY_COMPARE(player.phase(), PlayerModel::Paused);
    QVERIFY(player.audioUnavailable());
    auto *viewport = item(window, "pauseScroll");
    auto *help = item(window, "audioHelp");
    QVERIFY(viewport && help);
    QTRY_VERIFY(visibleFocus(resume, viewport) && help->isVisible() && help->height() > 0
                && viewport->boundingRect().contains(help->mapRectToItem(viewport, help->boundingRect())));
    const auto *paragraph = QAccessible::queryAccessibleInterface(help);
    const auto *action = QAccessible::queryAccessibleInterface(resume);
    QVERIFY(paragraph && action);
    QVERIFY(paragraph->text(QAccessible::Name).contains(QStringLiteral("sound settings")));
    QCOMPARE(action->text(QAccessible::Description), paragraph->text(QAccessible::Name));
    QVERIFY(!QFile::exists(pcm));
    QSignalSpy resumes(resume, SIGNAL(clicked()));
    QVERIFY(resumes.isValid());
    QTest::keyRelease(window, Qt::Key_Return);
    QTest::keyClick(window, Qt::Key_Return, Qt::ShiftModifier);
    QCOMPARE(resumes.count(), 0);

    const auto pausedAt = player.fields();
    QVERIFY(QDir().mkdir(output));
    QTRY_VERIFY(!player.audioUnavailable());
    QTRY_VERIFY(!help->isVisible());
    QVERIFY(!action->text(QAccessible::Description).contains(QStringLiteral("sound settings")));
    QCOMPARE(player.phase(), PlayerModel::Paused);
    QCOMPARE(player.fields(), pausedAt);
    QTRY_VERIFY(visibleFocus(resume, viewport));
    // Ignore repeats and activate Resume on the matching release.
    QTest::keyPress(window, Qt::Key_Enter, Qt::KeypadModifier);
    for (auto type : {QEvent::KeyRelease, QEvent::KeyPress}) {
        QKeyEvent repeat(type, Qt::Key_Enter, Qt::KeypadModifier, {}, true);
        QGuiApplication::sendEvent(window, &repeat);
        QCOMPARE(resumes.count(), 0);
    }
    QCOMPARE(player.pending(), PlayerModel::None);
    QCOMPARE(player.fields(), pausedAt);
    QTest::keyRelease(window, Qt::Key_Enter, Qt::KeypadModifier);
    QTRY_COMPARE(resumes.count(), 1);
    QTRY_VERIFY(view->hasActiveFocus());
    QTRY_VERIFY(!status->property("text").toString().contains(QStringLiteral("sound settings")));
    QTRY_VERIFY_WITH_TIMEOUT(player.fields() >= pausedAt + 20, 15000);
    QTest::keyClick(window, Qt::Key_Escape);
    QTRY_COMPARE(player.phase(), PlayerModel::Paused);
    QVERIFY(!help->isVisible());
    press(item(window, "returnButton"));
    QTRY_COMPARE(player.phase(), PlayerModel::Home);
    QVERIFY(!player.audioUnavailable());
    QVERIFY(nonzeroAudioBytes(pcm) > 0);

    // A new unavailable device also matters before the first guest field.
    QVERIFY(QDir().rename(output, profile.filePath(QStringLiteral("previous"))));
    player.openPaused(game);
    QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Paused, 15000);
    QTRY_VERIFY(help->isVisible() && visibleFocus(resume, viewport));
    QCOMPARE(player.guestTicks(), qulonglong(0));
    press(item(window, "returnButton"));
    QTRY_COMPARE(player.phase(), PlayerModel::Home);
    QVERIFY(!player.audioUnavailable());
    QVERIFY(!help->isVisible());
}

void Workflow::declaredExpansionPak()
{
    if (QQuickStyle::name() != QStringLiteral("Basic"))
        QQuickStyle::setStyle(QStringLiteral("Basic"));
    QTemporaryDir profile;
    QVERIFY(profile.isValid());
    qputenv("SDL_AUDIO_DRIVER", "disk");
    qputenv("SDL_AUDIO_DISK_OUTPUT_FILE", QFile::encodeName(profile.filePath(QStringLiteral("audio.raw"))));

    QFile fixture(QString::fromLocal8Bit(qgetenv("PINCH64_QT_FIXTURE")));
    QVERIFY(fixture.open(QIODevice::ReadOnly));
    QByteArray rom = fixture.readAll();
    QCOMPARE(rom.mid(0x3c, 4), QByteArray("EDE\x30"));
    rom[0x3f] = '\x3c'; // Keep 32 KiB SRAM and declare the Expansion Pak required.
    QFile cartridge(profile.filePath(QStringLiteral("expansion-required.z64")));
    QVERIFY(cartridge.open(QIODevice::WriteOnly | QIODevice::NewOnly));
    QCOMPARE(cartridge.write(rom), rom.size());
    cartridge.close();
    const auto game = QUrl::fromLocalFile(cartridge.fileName());

    {
        PlayerModel player(profile.path(), {});
        QVERIFY(player.ready() && player.setupWarning().isEmpty());
        QCOMPARE(player.requestedMemoryMiB(), 0);
        QQmlApplicationEngine engine;
        engine.setInitialProperties({{QStringLiteral("player"), QVariant::fromValue(&player)}});
        engine.loadFromModule(QStringLiteral("Pinch64.Player"), QStringLiteral("Main"));
        QCOMPARE(engine.rootObjects().size(), 1);
        auto *window = qobject_cast<QQuickWindow *>(engine.rootObjects().constFirst());
        QVERIFY(window);
        QVERIFY(QTest::qWaitForWindowExposed(window));
        window->requestActivate();
        QVERIFY(QTest::qWaitForWindowActive(window));

        player.openGame(game);
        QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Playing, 15000);
        QVERIFY(player.expansionActive());
        QVERIFY(!player.expansionConflict());
        auto *view = item(window, "gameView");
        QVERIFY(view);
        QTRY_VERIFY(view->hasActiveFocus());
        // The fixture draws blue only when the guest detects 8 MiB and scans out above 4 MiB.
        QTRY_COMPARE_WITH_TIMEOUT(center(window, view), QStringLiteral("0,0,31"), 15000);
        QTest::keyClick(window, Qt::Key_Escape);
        QTRY_COMPARE(player.phase(), PlayerModel::Paused);
        press(item(window, "returnButton"));
        QTRY_COMPARE(player.phase(), PlayerModel::Home);

        press(item(window, "gameSetupButton"));
        auto *memory = item(window, "expansionPak");
        QVERIFY(memory && memory->isVisible() && memory->isEnabled());
        memory->forceActiveFocus(Qt::TabFocusReason);
        QTest::keyClick(window, Qt::Key_Down);
        QTRY_COMPARE(player.requestedMemoryMiB(), 4);

        player.openGame(game);
        QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Playing, 15000);
        QVERIFY(!player.expansionActive());
        QVERIFY(player.expansionConflict());
        const auto report = QJsonDocument::fromJson(player.diagnosticReport(window).toUtf8()).object();
        const auto session = report.value("session").toObject();
        QCOMPARE(session.value("requested_memory_mib").toInt(), 4);
        QCOMPARE(session.value("active_memory_mib").toInt(), 4);
        QVERIFY(session.value("expansion_conflict").toBool());
        const auto board = session.value("save_board").toObject();
        QCOMPARE(board.value("device").toString(), QStringLiteral("sram"));
        QCOMPARE(board.value("bytes").toInt(), 32768);
        QCOMPARE(board.value("source").toString(), QStringLiteral("homebrew"));
        auto *status = item(window, "playStatus");
        QTRY_VERIFY(status && status->isVisible()
                    && status->property("text").toString().contains(QStringLiteral("Auto")));
        QTRY_COMPARE_WITH_TIMEOUT(center(window, view), QStringLiteral("31,0,0"), 15000);
        QTRY_VERIFY(view->hasActiveFocus());
        QTest::keyClick(window, Qt::Key_Escape);
        QTRY_COMPARE(player.phase(), PlayerModel::Paused);
        auto *hardware = item(window, "gameHardware");
        QTRY_VERIFY(hardware && hardware->isVisible()
                    && hardware->property("text").toString().contains(QStringLiteral("Auto")));
        QVERIFY(hardware->property("text").toString().contains(QStringLiteral("SRAM (32 KiB) declared by the game")));
        press(item(window, "returnButton"));
        QTRY_COMPARE(player.phase(), PlayerModel::Home);

        if (!memory->isVisible())
            press(item(window, "gameSetupButton"));
        QTRY_VERIFY(memory->isVisible() && memory->isEnabled());
        memory->forceActiveFocus(Qt::TabFocusReason);
        QTest::keyClick(window, Qt::Key_Up);
        QTRY_COMPARE(player.requestedMemoryMiB(), 0);
        press(item(window, "saveSetupButton"));
        QFile setup(profile.filePath(QStringLiteral("setup.bin")));
        QTRY_VERIFY(setup.exists());
        QVERIFY(setup.open(QIODevice::ReadOnly));
        QCOMPARE(setup.readAll(),
            QByteArrayLiteral("P64SET\x04\x02" "\x00\x00\x00\x00" "\x04\x04\x04\x04" "\x00"));
    }

    PlayerModel reopened(profile.path(), {});
    QVERIFY(reopened.ready() && reopened.setupWarning().isEmpty());
    QCOMPARE(reopened.requestedMemoryMiB(), 0);
    QCOMPARE(reopened.requestedPaks(), QList<int>(4, PlayerModel::AutoPak));
    reopened.openGame(game);
    QTRY_COMPARE_WITH_TIMEOUT(reopened.phase(), PlayerModel::Playing, 15000);
    QVERIFY(reopened.expansionActive());
    QVERIFY(!reopened.expansionConflict());
    reopened.endSession();
    QTRY_COMPARE(reopened.phase(), PlayerModel::Home);

    // Only a declared unused Pak keeps the base console under Auto.
    rom[0x3f] = '\x34';
    QFile unused(profile.filePath(QStringLiteral("expansion-unused.z64")));
    QVERIFY(unused.open(QIODevice::WriteOnly | QIODevice::NewOnly));
    QCOMPARE(unused.write(rom), rom.size());
    unused.close();
    reopened.openGame(QUrl::fromLocalFile(unused.fileName()));
    QTRY_COMPARE_WITH_TIMEOUT(reopened.phase(), PlayerModel::Playing, 15000);
    QVERIFY(!reopened.expansionActive());
    QVERIFY(!reopened.expansionConflict());
    reopened.endSession();
    QTRY_COMPARE(reopened.phase(), PlayerModel::Home);
}

void Workflow::cancelOpening()
{
    QTemporaryDir profile;
    QVERIFY(profile.isValid());
    qputenv("SDL_AUDIO_DRIVER", "disk");
    qputenv("SDL_AUDIO_DISK_OUTPUT_FILE", QFile::encodeName(profile.filePath(QStringLiteral("audio.raw"))));
    const auto game = QUrl::fromLocalFile(QString::fromLocal8Bit(qgetenv("PINCH64_QT_FIXTURE")));
    const auto contents = [&profile] { return profileContents(profile); };
    PlayerModel player(profile.path(), {});
    player.openGame(game);
    QTRY_COMPARE_WITH_TIMEOUT(player.picture(), PlayerModel::PictureShown, 15000);
    player.endSession();
    QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Home, 15000);
    const auto before = contents();
    QVERIFY(!before.isEmpty());
    // Cancel at once. The worker checks before and after booting the game
    // and starting the renderer, typically catching it after, and discards
    // the prepared session instead of publishing it.
    player.openGame(game);
    QCOMPARE(player.pending(), PlayerModel::Opening);
    player.cancelOpen();
    QTRY_COMPARE_WITH_TIMEOUT(player.pending(), PlayerModel::None, 15000);
    QTest::qWait(500);
    QCOMPARE(player.phase(), PlayerModel::Home);
    QCOMPARE(player.pending(), PlayerModel::None);
    QCOMPARE(player.problem(), QString());
    QCOMPARE(contents(), before);
    // The game's locks were released: the next open plays normally.
    player.openGame(game);
    QTRY_COMPARE_WITH_TIMEOUT(player.picture(), PlayerModel::PictureShown, 15000);
    QCOMPARE(player.problem(), QString());
    player.endSession();
    QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Home, 15000);
}

void Workflow::retryAfterRendererFailure()
{
    QTemporaryDir profile;
    QVERIFY(profile.isValid());
    qputenv("SDL_AUDIO_DRIVER", "disk");
    qputenv("SDL_AUDIO_DISK_OUTPUT_FILE", QFile::encodeName(profile.filePath(QStringLiteral("audio.raw"))));
    const auto game = QUrl::fromLocalFile(QString::fromLocal8Bit(qgetenv("PINCH64_QT_FIXTURE")));
    const auto contents = [&profile] { return profileContents(profile); };
    PlayerModel player(profile.path(), {});
    // Commit ordinary progress first, so the failed attempt has a save to keep.
    player.openGame(game);
    QTRY_COMPARE_WITH_TIMEOUT(player.picture(), PlayerModel::PictureShown, 15000);
    player.endSession();
    QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Home, 15000);
    const auto before = contents();
    QVERIFY(std::any_of(before.keyBegin(), before.keyEnd(),
        [](const QString &name) { return name.startsWith(QStringLiteral("saves/")) && name.endsWith(QStringLiteral(".sav")); }));
    {
        // The Vulkan loader finds no driver, as on a host without one.
        const QByteArrayList names{"VK_DRIVER_FILES", "VK_ICD_FILENAMES", "VK_ADD_DRIVER_FILES"};
        QList<QByteArray> previous;
        for (const auto &name : names)
            previous.append(qgetenv(name));
        const auto restore = qScopeGuard([&] {
            for (qsizetype i = 0; i < names.size(); ++i) {
                if (previous[i].isNull())
                    qunsetenv(names[i]);
                else
                    qputenv(names[i], previous[i]);
            }
        });
        const auto missing = QFile::encodeName(profile.filePath(QStringLiteral("no-driver.json")));
        for (const auto &name : names)
            qputenv(name, missing);
        player.openGame(game);
        QTRY_VERIFY_WITH_TIMEOUT(!player.problem().isEmpty(), 15000);
        // A missing driver is not an Expansion Pak problem, although Auto
        // installs the optional Pak for this fixture.
        const auto renderer = QStringLiteral(
            "Graphics couldn’t start. Check that your graphics driver supports Vulkan, then try again.");
        QVERIFY2(player.problem() == renderer, qPrintable(player.problem()));
        // Nothing retries in the background.
        QTest::qWait(500);
        QCOMPARE(player.phase(), PlayerModel::Home);
        QCOMPARE(player.pending(), PlayerModel::None);
        QVERIFY2(player.problem() == renderer, qPrintable(player.problem()));
        // The failed attempt leaves the profile as it was.
        QCOMPARE(contents().keys(), before.keys());
        QCOMPARE(contents(), before);
    }
    // One attempt, no automatic retry. The player's own retry opens normally.
    player.openGame(game);
    QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Playing, 15000);
    QTRY_COMPARE_WITH_TIMEOUT(player.picture(), PlayerModel::PictureShown, 15000);
    QCOMPARE(player.problem(), QString());
    player.endSession();
    QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Home, 15000);
}

void Workflow::explainMissingPicture()
{
    QTemporaryDir profile;
    QVERIFY(profile.isValid());
    qputenv("SDL_AUDIO_DRIVER", "disk");
    qputenv("SDL_AUDIO_DISK_OUTPUT_FILE", QFile::encodeName(profile.filePath(QStringLiteral("audio.raw"))));
    const auto session = [](PlayerModel &player) {
        return QJsonDocument::fromJson(player.diagnosticReport(nullptr).toUtf8()).object()
            .value("session").toObject();
    };
    // A game that starts its VI shows a picture well before the bound,
    // including one whose first fields are entirely black.
    {
        PlayerModel player(profile.path(), {});
        player.openGame(QUrl::fromLocalFile(QString::fromLocal8Bit(qgetenv("PINCH64_QT_DARK_FIXTURE"))));
        QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Playing, 15000);
        QTRY_COMPARE_WITH_TIMEOUT(player.picture(), PlayerModel::PictureShown, 15000);
        QCOMPARE(player.problem(), QString());
        player.endSession();
        QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Home, 15000);
    }
    {
        PlayerModel player(profile.path(), {});
        player.openGame(QUrl::fromLocalFile(QString::fromLocal8Bit(qgetenv("PINCH64_QT_FIXTURE"))));
        QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Playing, 15000);
        QTRY_COMPARE_WITH_TIMEOUT(player.picture(), PlayerModel::PictureShown, 15000);
        QCOMPARE(session(player).value("first_picture").toString(), QStringLiteral("shown"));
        player.endSession();
        QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Home, 15000);
    }
    PlayerModel player(profile.path(), {});
    player.openGame(QUrl::fromLocalFile(QString::fromLocal8Bit(qgetenv("PINCH64_QT_BLANK_FIXTURE"))));
    QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Playing, 15000);
    QCOMPARE(player.picture(), PlayerModel::PictureStarting);
    QCOMPARE(session(player).value("first_picture").toString(), QStringLiteral("starting"));
    // Ten seconds of paced guest time, then the note. The session keeps
    // running and nothing retries or changes a setting.
    QTRY_COMPARE_WITH_TIMEOUT(player.picture(), PlayerModel::PictureMissing, 30000);
    QVERIFY(player.guestTicks() >= 10 * 93'750'000ull);
    QCOMPARE(player.fields(), 0ull);
    QCOMPARE(player.phase(), PlayerModel::Playing);
    QCOMPARE(player.problem(), QString());
    QCOMPARE(session(player).value("first_picture").toString(), QStringLiteral("missing"));
    // Pausing keeps the observation; Restart starts a new wait.
    player.pause();
    QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Paused, 15000);
    QCOMPARE(player.picture(), PlayerModel::PictureMissing);
    QVERIFY(player.restartGame());
    QTRY_COMPARE_WITH_TIMEOUT(player.stateResult(), PlayerModel::Restarted, 15000);
    QCOMPARE(player.picture(), PlayerModel::PictureStarting);
    player.endSession();
    QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Home, 15000);
}

void Workflow::requestInputDigest()
{
    QTemporaryDir profile;
    QVERIFY(profile.isValid());
    const auto previous = qgetenv("PINCH64_INPUT_DIGEST");
    const auto restore = qScopeGuard([previous] {
        if (previous.isNull())
            qunsetenv("PINCH64_INPUT_DIGEST");
        else
            qputenv("PINCH64_INPUT_DIGEST", previous);
    });
    qputenv("SDL_AUDIO_DRIVER", "disk");
    qputenv("SDL_AUDIO_DISK_OUTPUT_FILE", QFile::encodeName(profile.filePath(QStringLiteral("audio.raw"))));
    const auto game = QUrl::fromLocalFile(QString::fromLocal8Bit(qgetenv("PINCH64_QT_FIXTURE")));
    for (bool enabled : {false, true}) {
        qputenv("PINCH64_INPUT_DIGEST", enabled ? "1" : "0");
        PlayerModel player(profile.path(), {});
        for (int port = 0; port < 4; ++port)
            player.setPresence(port, PlayerModel::Empty);
        player.openPaused(game);
        QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Paused, 15000);
        const auto session = [&] {
            const auto report = QJsonDocument::fromJson(player.diagnosticReport(nullptr).toUtf8()).object();
            return report.value("session").toObject();
        };
        const auto initial = session();
        const auto keyboardSamples = [](const QJsonObject &snapshot) {
            return snapshot.value("input_sampling").toObject().value("keyboard").toObject()
                .value("samples").toInteger(-1);
        };
        QCOMPARE(keyboardSamples(initial), 0);
        QCOMPARE(initial.contains("input_sha256"), enabled);
        if (enabled)
            QCOMPARE(initial.value("input_sha256").toString(),
                QString::fromLatin1(QCryptographicHash::hash({}, QCryptographicHash::Sha256).toHex()));
        player.resume();
        QTRY_VERIFY_WITH_TIMEOUT(player.guestTicks() > 0, 15000);
        // Changes reach the worker independently of the empty guest ports.
        // The four-port digest below must still reflect only absent controllers.
        player.keys(1, true, true);
        player.keys(1, true, true);
        QTRY_COMPARE_WITH_TIMEOUT(keyboardSamples(session()), 1, 15000);
        player.keys(0, true, true);
        QTRY_COMPARE_WITH_TIMEOUT(keyboardSamples(session()), 2, 15000);
        player.pause();
        QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Paused, 15000);
        const auto paused = session();
        QCOMPARE(keyboardSamples(paused), 2);
        const auto requests = paused.value("worker_pacing").toObject().value("requests").toInteger();
        QVERIFY(requests > 0);
        QCOMPARE(paused.contains("input_sha256"), enabled);
        if (enabled) {
            const QByteArray samples(requests * 20, '\0');
            QCOMPARE(paused.value("input_sha256").toString(),
                QString::fromLatin1(QCryptographicHash::hash(samples, QCryptographicHash::Sha256).toHex()));
        }
        player.endSession();
        QTRY_COMPARE(player.phase(), PlayerModel::Home);
        QVERIFY(!session().contains("input_sha256"));
    }
}

void Workflow::windowTransitionsKeepPlay()
{
    QTemporaryDir profile;
    QVERIFY(profile.isValid());
    const auto previous = qgetenv("PINCH64_INPUT_DIGEST");
    const auto restore = qScopeGuard([previous] {
        if (previous.isNull())
            qunsetenv("PINCH64_INPUT_DIGEST");
        else
            qputenv("PINCH64_INPUT_DIGEST", previous);
    });
    qputenv("PINCH64_INPUT_DIGEST", "1");
    qputenv("SDL_AUDIO_DRIVER", "disk");
    qputenv("SDL_AUDIO_DISK_OUTPUT_FILE", QFile::encodeName(profile.filePath(QStringLiteral("audio.raw"))));
    PlayerModel player(profile.path(), {});
    QVERIFY(player.ready());
    player.setPresence(0, PlayerModel::Connected);
    for (int port = 1; port < 4; ++port)
        player.setPresence(port, PlayerModel::Empty);
    QQmlApplicationEngine engine;
    engine.setInitialProperties({{QStringLiteral("player"), QVariant::fromValue(&player)}});
    engine.loadFromModule(QStringLiteral("Pinch64.Player"), QStringLiteral("Main"));
    QCOMPARE(engine.rootObjects().size(), 1);
    auto *window = qobject_cast<QQuickWindow *>(engine.rootObjects().constFirst());
    QVERIFY(window);
    QVERIFY(QTest::qWaitForWindowExposed(window));
    window->requestActivate();
    QVERIFY(QTest::qWaitForWindowActive(window));
    player.openGame(QUrl::fromLocalFile(QString::fromLocal8Bit(qgetenv("PINCH64_QT_FIXTURE"))));
    QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Playing, 15000);
    auto *view = item(window, "gameView");
    QVERIFY(view);
    QTRY_VERIFY(view->hasActiveFocus());

    // The input-digest counterpart to exercise()'s pixel checks: each window
    // change during play leaves the guest advancing in the same session, and
    // none reaches the guest as controller input. A gamepad assigned to port
    // 1 on a development machine would also enter the digest.
    QSignalSpy phases(&player, &PlayerModel::phaseChanged);
    QSignalSpy pendings(&player, &PlayerModel::pendingChanged);
    const auto advances = [&] {
        const auto before = player.guestTicks();
        return QTest::qWaitFor([&] { return player.guestTicks() > before; }, 15000);
    };
    QVERIFY2(advances(), "the guest stopped advancing");
    window->resize(420, 400);
    QTRY_COMPARE(view->width(), 420);
    QVERIFY2(advances(), "the guest stopped advancing");
    QTest::keyClick(window, Qt::Key_F11);
    QTRY_COMPARE(window->visibility(), QWindow::FullScreen);
    QVERIFY2(advances(), "the guest stopped advancing");
    QTest::keyClick(window, Qt::Key_F11);
    QTRY_COMPARE(window->visibility(), QWindow::Windowed);
    QVERIFY2(advances(), "the guest stopped advancing");
    window->setPersistentSceneGraph(false);
    window->setPersistentGraphics(false);
    window->hide();
    QTRY_VERIFY(!window->isExposed());
    window->releaseResources();
    QVERIFY2(advances(), "the guest stopped advancing");
    window->show();
    QVERIFY(QTest::qWaitForWindowExposed(window));
    window->requestActivate();
    QVERIFY(QTest::qWaitForWindowActive(window));
    QTRY_VERIFY(view->hasActiveFocus());
    QVERIFY2(advances(), "the guest stopped advancing");
    QWindow other;
    if (QGuiApplication::platformName() == QStringLiteral("xcb")) {
        other.resize(160, 90);
        other.show();
        QVERIFY(QTest::qWaitForWindowExposed(&other));
        other.requestActivate();
        QTRY_COMPARE(QGuiApplication::focusWindow(), &other);
        QVERIFY2(advances(), "the guest stopped advancing");
        window->requestActivate();
        QTRY_COMPARE(QGuiApplication::focusWindow(), window);
        QTRY_VERIFY(view->hasActiveFocus());
        QVERIFY2(advances(), "the guest stopped advancing");
    }

    QCOMPARE(phases.count(), 0);
    QCOMPARE(pendings.count(), 0);
    QCOMPARE(player.phase(), PlayerModel::Playing);
    QTest::keyClick(window, Qt::Key_Escape);
    QTRY_COMPARE(player.phase(), PlayerModel::Paused);
    const auto session = QJsonDocument::fromJson(player.diagnosticReport(nullptr).toUtf8())
        .object().value("session").toObject();
    const auto requests = session.value("worker_pacing").toObject().value("requests").toInteger();
    QVERIFY(requests > 0);
    // Every request saw controller 1 connected and neutral, then three
    // absent ports: presence 1 and four zero bytes, then fifteen zeros.
    QByteArray samples(requests * 20, '\0');
    for (qint64 request = 0; request < requests; ++request)
        samples[request * 20] = 1;
    QCOMPARE(session.value("input_sha256").toString(),
        QString::fromLatin1(QCryptographicHash::hash(samples, QCryptographicHash::Sha256).toHex()));
    player.endSession();
    QTRY_COMPARE(player.phase(), PlayerModel::Home);
}

void Workflow::titlePorts()
{
    QTemporaryDir profile;
    QVERIFY(profile.isValid());
    const auto fixture = QUrl::fromLocalFile(QString::fromLocal8Bit(qgetenv("PINCH64_QT_FIXTURE")));
    const auto alternate = fixture.resolved(QUrl(QStringLiteral("alternate.z64")));
    qputenv("SDL_AUDIO_DRIVER", "disk");
    qputenv("SDL_AUDIO_DISK_OUTPUT_FILE", QFile::encodeName(profile.filePath(QStringLiteral("audio.raw"))));
    const QList<int> defaults{0, 2, 1, 0};
    const QList<int> defaultPaks{
        PlayerModel::RumblePak, PlayerModel::ControllerPak, PlayerModel::AutoPak, PlayerModel::AutoPak};
    QVERIFY(QDir(profile.path()).mkdir(QStringLiteral("paks")));
    QFile card(profile.filePath(QStringLiteral("paks/controller-2.mpk")));
    const QByteArray original(32768, char(0x5a));
    QVERIFY(card.open(QIODevice::WriteOnly | QIODevice::NewOnly));
    QCOMPARE(card.write(original), original.size());
    card.close();
    {
        PlayerModel player(profile.path(), {});
        player.setPresence(1, PlayerModel::Empty);
        player.setPresence(2, PlayerModel::Connected);
        player.setRequestedPak(0, PlayerModel::RumblePak);
        player.setRequestedPak(1, PlayerModel::ControllerPak);
        player.saveSetup();
        QVERIFY(!player.saveGamePort(2, PlayerModel::RumblePak, true).isEmpty());
        QVERIFY(!player.saveGamePort(1, PlayerModel::Auto).isEmpty());
        player.openGame(fixture);
        QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Playing, 15000);
        QCOMPARE(player.presence(), defaults);
        QCOMPARE(player.installedPaks()[0], PlayerModel::RumblePak);
        QCOMPARE(player.installedPaks()[1], PlayerModel::NoPak);
        player.pause();
        QTRY_COMPARE(player.phase(), PlayerModel::Paused);
        QVERIFY(player.saveGamePort(1, PlayerModel::Auto).isEmpty());
        QVERIFY(player.saveGamePort(2, PlayerModel::RumblePak, true).isEmpty());
        QVERIFY(player.saveGamePort(0, PlayerModel::AutoPak, true).isEmpty());
        QCOMPARE(player.gamePaks()[0], PlayerModel::AutoPak);
        QCOMPARE(player.autoPaks()[0], PlayerModel::NoPak);
        QCOMPARE(player.installedPaks()[0], PlayerModel::RumblePak);
        QCOMPARE(player.installedPaks()[2], PlayerModel::NoPak);
        QCOMPARE(player.presence(), defaults);
        QCOMPARE(player.installedPaks()[1], PlayerModel::NoPak);
        player.endSession();
        QTRY_COMPARE(player.phase(), PlayerModel::Home);
    }
    {
        PlayerModel player(profile.path(), {});
        QCOMPARE(player.presence(), defaults);
        QCOMPARE(player.requestedPaks(), defaultPaks);
        QCOMPARE(player.sessionPaks(), 0u);
        player.openGame(alternate);
        QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Playing, 15000);
        QCOMPARE(player.presence(), defaults);
        QCOMPARE(player.gamePorts()[1], 3);
        QCOMPARE(player.gamePaks()[0], UseProfile);
        QCOMPARE(player.gamePaks()[2], UseProfile);
        QCOMPARE(player.installedPaks()[0], PlayerModel::RumblePak);
        QCOMPARE(player.installedPaks()[2], PlayerModel::NoPak);
        player.endSession();
        QTRY_COMPARE(player.phase(), PlayerModel::Home);
        player.openGame(QUrl::fromLocalFile(QString::fromLocal8Bit(qgetenv("PINCH64_QT_ZIP_FIXTURE"))));
        QTRY_COMPARE(player.archiveGames().size(), 2);
        QCOMPARE(player.phase(), PlayerModel::Home);
        QCOMPARE(player.pending(), PlayerModel::Choosing);
        QVERIFY(!player.clearControllerOverrides());
        player.selectGame(1);
        QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Playing, 15000);
        QCOMPARE(player.gamePaks()[0], PlayerModel::AutoPak);
        QCOMPARE(player.autoPaks()[0], PlayerModel::NoPak);
        QCOMPARE(player.installedPaks()[0], PlayerModel::NoPak);
        QCOMPARE(player.gamePaks()[2], PlayerModel::RumblePak);
        QCOMPARE(player.installedPaks()[2], PlayerModel::RumblePak);
        const QList<int> resolved{0, 0, 1, 0};
        QCOMPARE(player.presence(), resolved);
        QCOMPARE(player.installedPaks()[1], PlayerModel::ControllerPak);
        QCOMPARE(player.cards()[1], 2);
        player.endSession();
        QTRY_COMPARE(player.phase(), PlayerModel::Home);
        QCOMPARE(player.presence(), defaults);
        player.setPresence(1, PlayerModel::Connected);
        player.setRequestedPak(0, PlayerModel::RumblePak);
        player.setRequestedPak(1, PlayerModel::NoPak);
        // Choosing Home Auto sets an override even when the profile also uses Auto.
        player.setRequestedPak(2, PlayerModel::AutoPak);
        QCOMPARE(player.sessionPorts(), 1u << 1);
        constexpr quint32 sessionPakPorts = (1u << 0) | (1u << 1) | (1u << 2);
        QCOMPARE(player.sessionPaks(), sessionPakPorts);
        const QList<int> sessionPaks{
            PlayerModel::RumblePak, PlayerModel::NoPak, PlayerModel::AutoPak, PlayerModel::AutoPak};
        QCOMPARE(player.requestedPaks(), sessionPaks);
        player.openGame(fixture);
        QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Playing, 15000);
        QCOMPARE(player.presence()[1], PlayerModel::Connected);
        QCOMPARE(player.gamePorts()[1], PlayerModel::Auto);
        QCOMPARE(player.gamePaks()[0], PlayerModel::AutoPak);
        QCOMPARE(player.gamePaks()[2], PlayerModel::RumblePak);
        QCOMPARE(player.installedPaks()[0], PlayerModel::RumblePak);
        QCOMPARE(player.installedPaks()[1], PlayerModel::NoPak);
        QCOMPARE(player.installedPaks()[2], PlayerModel::NoPak);
        QVERIFY(!player.clearControllerOverrides());
        QCOMPARE(player.sessionPorts(), 1u << 1);
        QCOMPARE(player.sessionPaks(), sessionPakPorts);
        QCOMPARE(player.requestedPaks(), sessionPaks);
        player.endSession();
        QTRY_COMPARE(player.phase(), PlayerModel::Home);
        QTRY_COMPARE(player.pending(), PlayerModel::None);
        QCOMPARE(player.presence()[1], PlayerModel::Connected);
        QVERIFY(player.clearControllerOverrides());
        QCOMPARE(player.sessionPorts(), 0u);
        QCOMPARE(player.sessionPaks(), 0u);
        QCOMPARE(player.presence(), defaults);
        QCOMPARE(player.requestedPaks(), defaultPaks);

        player.openGame(fixture);
        QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Playing, 15000);
        QCOMPARE(player.presence(), resolved);
        QCOMPARE(player.gamePorts()[1], PlayerModel::Auto);
        QCOMPARE(player.gamePaks()[0], PlayerModel::AutoPak);
        QCOMPARE(player.gamePaks()[2], PlayerModel::RumblePak);
        QCOMPARE(player.installedPaks()[0], PlayerModel::NoPak);
        QCOMPARE(player.installedPaks()[1], PlayerModel::ControllerPak);
        QCOMPARE(player.cards()[1], 2);
        QCOMPARE(player.installedPaks()[2], PlayerModel::RumblePak);
        player.pause();
        QTRY_COMPARE(player.phase(), PlayerModel::Paused);
        QVERIFY(player.saveGamePort(0, UseProfile, true).isEmpty());
        QCOMPARE(player.gamePaks()[0], UseProfile);
        QCOMPARE(player.installedPaks()[0], PlayerModel::NoPak);
        QCOMPARE(player.cards()[1], 2);
        QCOMPARE(player.installedPaks()[2], PlayerModel::RumblePak);
        QVERIFY(player.saveGamePort(1, 3).isEmpty());
        QVERIFY(player.saveGamePort(2, UseProfile, true).isEmpty());
        player.endSession();
        QTRY_COMPARE(player.phase(), PlayerModel::Home);
    }
    PlayerModel inherited(profile.path(), {});
    inherited.openGame(fixture);
    QTRY_COMPARE_WITH_TIMEOUT(inherited.phase(), PlayerModel::Playing, 15000);
    QCOMPARE(inherited.presence(), defaults);
    QCOMPARE(inherited.gamePaks()[0], UseProfile);
    QCOMPARE(inherited.gamePaks()[2], UseProfile);
    QCOMPARE(inherited.installedPaks()[0], PlayerModel::RumblePak);
    QCOMPARE(inherited.installedPaks()[2], PlayerModel::NoPak);
    QCOMPARE(inherited.installedPaks()[1], PlayerModel::NoPak);
    inherited.endSession();
    QTRY_COMPARE(inherited.phase(), PlayerModel::Home);
    QVERIFY(card.open(QIODevice::ReadOnly));
    QCOMPARE(card.readAll(), original);
}

void Workflow::titleCardBinding()
{
    constexpr int Card2Preference = 7;
    QTemporaryDir profile;
    QVERIFY(profile.isValid());
    const auto fixture = QUrl::fromLocalFile(QString::fromLocal8Bit(qgetenv("PINCH64_QT_FIXTURE")));
    qputenv("SDL_AUDIO_DRIVER", "disk");
    qputenv("SDL_AUDIO_DISK_OUTPUT_FILE", QFile::encodeName(profile.filePath(QStringLiteral("audio.raw"))));
    const QDir paks(profile.filePath(QStringLiteral("paks")));
    QVERIFY(QDir().mkpath(paks.path()));
    const auto cardName = QStringLiteral("controller-2.mpk");
    const auto cardPath = paks.filePath(cardName);
    QFile card(cardPath);
    const QByteArray original(32 * 1024, char(0x5a));
    QVERIFY(card.open(QIODevice::WriteOnly | QIODevice::NewOnly));
    QCOMPARE(card.write(original), original.size());
    card.close();

    {
        PlayerModel player(profile.path(), {});
        QVERIFY(player.ready());
        player.setRequestedPak(0, PlayerModel::NoPak);
        player.saveSetup();
        QVERIFY(player.clearControllerOverrides());
        player.openPaused(fixture);
        QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Paused, 15000);
        QCOMPARE(player.installedPaks().first(), PlayerModel::NoPak);
        QVERIFY(!player.saveGamePort(0, Card2Preference, true).isEmpty());
        QCOMPARE(player.gamePaks().first(), UseProfile);
        // A new blank card has no durable contents to reopen yet.
        player.changePak(0, PlayerModel::ControllerPak, 2);
        QTRY_COMPARE(player.cards().first(), 3);
        QVERIFY(!player.saveGamePort(0, 8, true).isEmpty());
        QCOMPARE(player.gamePaks().first(), UseProfile);
        QVERIFY(!QFile::exists(paks.filePath(QStringLiteral("controller-3.mpk"))));
        player.changePak(0, PlayerModel::NoPak, 0);
        QTRY_COMPARE(player.cards().first(), 0);
        player.changePak(0, PlayerModel::ControllerPak, 1);
        QTRY_COMPARE(player.cards().first(), 2);
        QCOMPARE(player.installedPaks().first(), PlayerModel::ControllerPak);
        QVERIFY(!player.saveGamePort(0, 5, true).isEmpty());
        QVERIFY(player.saveGamePort(0, Card2Preference, true).isEmpty());
        QCOMPARE(player.gamePaks().first(), Card2Preference);
        QCOMPARE(player.cards().first(), 2);
        QCOMPARE(player.guestTicks(), qulonglong(0));

        QVERIFY(player.nextCardConflict().isEmpty());
        QVERIFY(player.saveGamePort(1, PlayerModel::Connected).isEmpty());
        QVERIFY(player.saveGamePort(1, PlayerModel::ControllerPak, true).isEmpty());
        const auto conflict = player.nextCardConflict();
        QVERIFY2(conflict.contains(QStringLiteral("Card 2"), Qt::CaseInsensitive), qPrintable(conflict));
        QVERIFY2(conflict.contains(QStringLiteral("controllers 1 and 2"), Qt::CaseInsensitive), qPrintable(conflict));
        QCOMPARE(player.cards(), (QList<int>{2, 0, 0, 0}));
        QCOMPARE(player.guestTicks(), qulonglong(0));
        QVERIFY(player.saveGamePort(1, PlayerModel::Empty).isEmpty());
        QVERIFY(player.nextCardConflict().isEmpty());
        QCOMPARE(player.cards(), (QList<int>{2, 0, 0, 0}));
        QCOMPARE(player.guestTicks(), qulonglong(0));
        QVERIFY(player.saveGamePort(1, UseProfile, true).isEmpty());
        QVERIFY(player.saveGamePort(1, UseProfile).isEmpty());
        player.endSession();
        QTRY_COMPARE(player.phase(), PlayerModel::Home);
    }

    {
        PlayerModel player(profile.path(), {});
        QVERIFY(player.ready());
        QCOMPARE(player.requestedPaks().first(), PlayerModel::NoPak);
        QCOMPARE(player.sessionPaks(), 0u);

        player.setRequestedPak(0, PlayerModel::NoPak);
        player.openPaused(fixture);
        QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Paused, 15000);
        QCOMPARE(player.gamePaks().first(), Card2Preference);
        QCOMPARE(player.installedPaks().first(), PlayerModel::NoPak);
        QCOMPARE(player.cards().first(), 0);
        // The Home override still wins when previewing the next launch.
        QVERIFY(player.saveGamePort(1, PlayerModel::Connected).isEmpty());
        QVERIFY(player.saveGamePort(1, PlayerModel::ControllerPak, true).isEmpty());
        QVERIFY(player.nextCardConflict().isEmpty());
        QVERIFY(player.saveGamePort(1, UseProfile, true).isEmpty());
        QVERIFY(player.saveGamePort(1, UseProfile).isEmpty());
        player.endSession();
        QTRY_COMPARE(player.phase(), PlayerModel::Home);
        QVERIFY(player.clearControllerOverrides());

        // Home Controller Pak on port 2 would claim card 2 as well.
        player.setPresence(1, PlayerModel::Connected);
        player.setRequestedPak(1, PlayerModel::ControllerPak);
        player.openPaused(fixture);
        QTRY_COMPARE(player.pending(), PlayerModel::None);
        QCOMPARE(player.phase(), PlayerModel::Home);
        QVERIFY(!player.problem().isEmpty());
        auto report = QJsonDocument::fromJson(player.diagnosticReport(nullptr).toUtf8()).object();
        QCOMPARE(report.value("failure_category").toString(), QStringLiteral("card_conflict"));
        QVERIFY(player.clearControllerOverrides());

        player.setPresence(1, PlayerModel::Empty);
        player.setRequestedPak(1, PlayerModel::ControllerPak);
        player.openPaused(fixture);
        QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Paused, 15000);
        QCOMPARE(player.cards(), (QList<int>{2, 0, 0, 0}));
        QVERIFY(player.nextCardConflict().isEmpty());
        player.endSession();
        QTRY_COMPARE(player.phase(), PlayerModel::Home);
        QVERIFY(player.clearControllerOverrides());

        const auto movedCard = profile.filePath(QStringLiteral("moved.mpk"));
        QVERIFY(QFile::rename(cardPath, movedCard));
        player.openPaused(fixture);
        QTRY_COMPARE(player.pending(), PlayerModel::None);
        QCOMPARE(player.phase(), PlayerModel::Home);
        QVERIFY(!player.problem().isEmpty());
        report = QJsonDocument::fromJson(player.diagnosticReport(nullptr).toUtf8()).object();
        QCOMPARE(report.value("failure_category").toString(), QStringLiteral("missing_card"));
        QVERIFY(!QFile::exists(cardPath));
        // Recover card 2 on port 1. Following a prompt to set up port 2
        // would recreate the duplicate assignment checked above.
        const QDir history(cardPath + QStringLiteral(".previous"));
        QVERIFY(QDir().mkpath(history.path()));
        const auto digest = QCryptographicHash::hash(original, QCryptographicHash::Sha256).toHex();
        const auto retained = history.filePath(QStringLiteral("pinch64-%1.raw").arg(QString::fromLatin1(digest)));
        QVERIFY(QFile::rename(movedCard, retained));
        player.openPaused(fixture);
        QTRY_COMPARE(player.pending(), PlayerModel::None);
        QCOMPARE(player.phase(), PlayerModel::Home);
        report = QJsonDocument::fromJson(player.diagnosticReport(nullptr).toUtf8()).object();
        QCOMPARE(report.value("failure_category").toString(), QStringLiteral("missing_card_with_history"));

        const auto imported = player.importCard(QUrl::fromLocalFile(retained));
        QVERIFY2(imported.startsWith(QStringLiteral("Copied to card 2.")), qPrintable(imported));
        QVERIFY(imported.contains(QStringLiteral("reopen the game")));
        QVERIFY(!imported.contains(QStringLiteral("port 2")));
        for (const auto &path : {cardPath, retained}) {
            QFile copy(path);
            QVERIFY(copy.open(QIODevice::ReadOnly));
            QCOMPARE(copy.readAll(), original);
        }
        QVERIFY(!QFile::exists(paks.filePath(QStringLiteral("controller-1.mpk"))));

        player.openPaused(fixture);
        QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Paused, 15000);
        QCOMPARE(player.gamePaks().first(), Card2Preference);
        QCOMPARE(player.installedPaks().first(), PlayerModel::ControllerPak);
        QCOMPARE(player.cards().first(), 2);
        QCOMPARE(player.guestTicks(), qulonglong(0));
        QVERIFY(player.saveGamePort(0, UseProfile, true).isEmpty());
        QCOMPARE(player.gamePaks().first(), UseProfile);
        QCOMPARE(player.cards().first(), 2);
        player.endSession();
        QTRY_COMPARE(player.phase(), PlayerModel::Home);
    }

    PlayerModel inherited(profile.path(), {});
    QVERIFY(inherited.ready());
    inherited.openPaused(fixture);
    QTRY_COMPARE_WITH_TIMEOUT(inherited.phase(), PlayerModel::Paused, 15000);
    QCOMPARE(inherited.gamePaks().first(), UseProfile);
    QCOMPARE(inherited.installedPaks().first(), PlayerModel::NoPak);
    QCOMPARE(inherited.cards().first(), 0);
    inherited.endSession();
    QTRY_COMPARE(inherited.phase(), PlayerModel::Home);
    QCOMPARE(paks.entryList({QStringLiteral("*.mpk")}, QDir::Files), QStringList{cardName});
    QVERIFY(card.open(QIODevice::ReadOnly));
    QCOMPARE(card.readAll(), original);
    card.close();

    // A mounted blank card owns its slot even before the guest first writes it.
    inherited.openPaused(fixture);
    QTRY_COMPARE_WITH_TIMEOUT(inherited.phase(), PlayerModel::Paused, 15000);
    inherited.changePak(0, PlayerModel::ControllerPak, 2);
    QTRY_COMPARE(inherited.cards().first(), 3);
    QVERIFY(inherited.createCard().startsWith(QStringLiteral("Created card 1.")));
    QVERIFY(inherited.createCard().startsWith(QStringLiteral("Created card 4.")));
    QVERIFY(inherited.createCard().startsWith(QStringLiteral("No unused card")));
    QCOMPARE(inherited.cards().first(), 3);
    QCOMPARE(inherited.guestTicks(), qulonglong(0));
    inherited.endSession();
    QTRY_COMPARE(inherited.phase(), PlayerModel::Home);
    QVERIFY(!QFile::exists(paks.filePath(QStringLiteral("controller-3.mpk"))));
}

void Workflow::unreadableTitleCardBinding()
{
    QTemporaryDir profile;
    QVERIFY(profile.isValid());
    qputenv("SDL_AUDIO_DRIVER", "disk");
    qputenv("SDL_AUDIO_DISK_OUTPUT_FILE", QFile::encodeName(profile.filePath(QStringLiteral("audio.raw"))));
    const auto readBytes = [](const QString &path) {
        QFile file(path);
        return file.open(QIODevice::ReadOnly) ? file.readAll() : QByteArray{};
    };
    const auto fixturePath = QString::fromLocal8Bit(qgetenv("PINCH64_QT_FIXTURE"));
    const auto fixture = QUrl::fromLocalFile(fixturePath);
    const auto rom = readBytes(fixturePath);
    QVERIFY(!rom.isEmpty());
    const auto digest = QCryptographicHash::hash(rom, QCryptographicHash::Sha256);
    const auto titlePath = profile.filePath(QStringLiteral("ports-%1.bin").arg(QString::fromLatin1(digest.toHex())));
    const auto setupPath = profile.filePath(QStringLiteral("setup.bin"));
    const QDir paks(profile.filePath(QStringLiteral("paks")));

    {
        PlayerModel setup(profile.path(), {});
        QVERIFY(setup.ready());
        setup.setPresence(0, PlayerModel::Connected);
        setup.setRequestedPak(0, PlayerModel::ControllerPak);
        setup.saveSetup();
    }
    const auto savedSetup = readBytes(setupPath);
    QVERIFY(!savedSetup.isEmpty());
    QFile title(titlePath);
    const QByteArray future = QByteArray("P64PRT\x7f") + digest + QByteArray(8, '\x03');
    QVERIFY(title.open(QIODevice::WriteOnly | QIODevice::NewOnly));
    QCOMPARE(title.write(future), future.size());
    title.close();

    PlayerModel player(profile.path(), {});
    QVERIFY(player.ready());
    QCOMPARE(player.presence().first(), PlayerModel::Connected);
    QCOMPARE(player.requestedPaks().first(), PlayerModel::ControllerPak);
    QCOMPARE(player.sessionPaks(), 0u);
    player.openPaused(fixture);
    QTRY_COMPARE(player.pending(), PlayerModel::None);
    QCOMPARE(player.phase(), PlayerModel::Home);
    QVERIFY(!player.problem().isEmpty());
    const auto report = QJsonDocument::fromJson(player.diagnosticReport(nullptr).toUtf8()).object();
    QCOMPARE(report.value("failure_category").toString(), QStringLiteral("unreadable_card_binding"));
    QVERIFY(!paks.exists());
    QCOMPARE(readBytes(titlePath), future);
    QCOMPARE(readBytes(setupPath), savedSetup);

    player.setRequestedPak(0, PlayerModel::NoPak);
    player.openPaused(fixture);
    QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Paused, 15000);
    QCOMPARE(player.installedPaks().first(), PlayerModel::NoPak);
    QCOMPARE(player.cards().first(), 0);
    player.endSession();
    QTRY_COMPARE(player.phase(), PlayerModel::Home);
    QVERIFY(!paks.exists());
    QVERIFY(player.clearControllerOverrides());
    QCOMPARE(player.requestedPaks().first(), PlayerModel::ControllerPak);

    // Selecting the same Pak as the profile still explicitly chooses card 1.
    player.setRequestedPak(0, PlayerModel::ControllerPak);
    QCOMPARE(player.sessionPaks(), 1u);
    player.openPaused(fixture);
    QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Paused, 15000);
    QCOMPARE(player.installedPaks().first(), PlayerModel::ControllerPak);
    QCOMPARE(player.cards().first(), 1);
    player.endSession();
    QTRY_COMPARE(player.phase(), PlayerModel::Home);
    QCOMPARE(readBytes(titlePath), future);
    QCOMPARE(readBytes(setupPath), savedSetup);

    QVERIFY(title.remove());
    QVERIFY(player.clearControllerOverrides());
    player.openPaused(fixture);
    QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Paused, 15000);
    QCOMPARE(player.gamePaks().first(), UseProfile);
    QCOMPARE(player.cards().first(), 1);
    player.endSession();
    QTRY_COMPARE(player.phase(), PlayerModel::Home);
    QVERIFY(!QFile::exists(titlePath));
    QVERIFY(paks.entryList({QStringLiteral("*.mpk")}, QDir::Files).isEmpty());
}

void Workflow::unsupportedSetupPaks()
{
    QTemporaryDir profile;
    QVERIFY(profile.isValid());
    QFile setup(profile.filePath(QStringLiteral("setup.bin")));
    const QByteArray future("P64SET\x7f");
    QVERIFY(setup.open(QIODevice::WriteOnly | QIODevice::NewOnly));
    QCOMPARE(setup.write(future), future.size());
    setup.close();

    PlayerModel player(profile.path(), {});
    QVERIFY(player.ready() && !player.setupWarning().isEmpty());
    QCOMPARE(player.requestedPaks(), QList<int>(4, PlayerModel::NoPak));
    player.saveSetup();
    QVERIFY(setup.open(QIODevice::ReadOnly));
    QCOMPARE(setup.readAll(), future);
}

void Workflow::refuseUnmatchedSave_data()
{
    QTest::addColumn<bool>("cartridgeSave");
    QTest::addColumn<QString>("reason");
    QTest::newRow("no-save-board") << false << QStringLiteral("no cartridge save hardware");
    QTest::newRow("wrong-size") << true << QStringLiteral("wrong size");
}

void Workflow::refuseUnmatchedSave()
{
    QFETCH(bool, cartridgeSave);
    QFETCH(QString, reason);
    if (QQuickStyle::name() != QStringLiteral("Basic"))
        QQuickStyle::setStyle(QStringLiteral("Basic"));
    QTemporaryDir profile;
    QVERIFY(profile.isValid());
    qputenv("SDL_AUDIO_DRIVER", "disk");
    qputenv("SDL_AUDIO_DISK_OUTPUT_FILE", QFile::encodeName(profile.filePath(QStringLiteral("audio.raw"))));

    QFile fixture(QString::fromLocal8Bit(qgetenv("PINCH64_QT_FIXTURE")));
    QVERIFY(fixture.open(QIODevice::ReadOnly));
    auto rom = fixture.readAll();
    fixture.close();
    QCOMPARE(rom.mid(0x3c, 4), QByteArray("EDE\x30"));
    if (!cartridgeSave)
        rom[0x3f] = '\0'; // Declare no save board in the libdragon header.
    const auto digest = QCryptographicHash::hash(rom, QCryptographicHash::Sha256).toHex();
    const QDir saves(profile.filePath(QStringLiteral("saves")));
    QVERIFY(QDir().mkpath(saves.path()));
    const auto savePath = saves.filePath(QString::fromLatin1(digest) + QStringLiteral(".sav"));
    const auto keptPath = profile.filePath(QStringLiteral("original.sav"));
    const QByteArray original(cartridgeSave ? 32 * 1024 - 1 : 32 * 1024, char(0x5a));
    QFile save(savePath);
    QVERIFY(save.open(QIODevice::WriteOnly | QIODevice::NewOnly));
    QCOMPARE(save.write(original), original.size());
    save.close();

    const auto game = QUrl::fromLocalFile(cartridgeSave
        ? QString::fromLocal8Bit(qgetenv("PINCH64_QT_ZIP_FIXTURE"))
        : profile.filePath(QStringLiteral("no-save.v64")));
    if (!cartridgeSave) {
        // The swapped image must still find the save under its canonical hash.
        QCOMPARE(rom.size() % 2, 0);
        auto *bytes = rom.data();
        for (qsizetype i = 0; i < rom.size(); i += 2)
            std::swap(bytes[i], bytes[i + 1]);
        QFile swapped(game.toLocalFile());
        QVERIFY(swapped.open(QIODevice::WriteOnly | QIODevice::NewOnly));
        QCOMPARE(swapped.write(rom), rom.size());
    }

    PlayerModel player(profile.path(), {});
    QVERIFY(player.ready());
    QQmlApplicationEngine engine;
    engine.setInitialProperties({{QStringLiteral("player"), QVariant::fromValue(&player)}});
    engine.loadFromModule(QStringLiteral("Pinch64.Player"), QStringLiteral("Main"));
    QCOMPARE(engine.rootObjects().size(), 1);
    auto *window = qobject_cast<QQuickWindow *>(engine.rootObjects().constFirst());
    QVERIFY(window);
    QVERIFY(QTest::qWaitForWindowExposed(window));
    auto *openError = item(window, "openError");
    QVERIFY(openError);

    QSignalSpy phaseChanges(&player, &PlayerModel::phaseChanged);
    for (const bool reopening : {false, true}) {
        player.openGame(game);
        if (cartridgeSave) {
            QTRY_COMPARE(player.pending(), PlayerModel::Choosing);
            QCOMPARE(player.archiveGames().value(1), QStringLiteral("fill-input.z64"));
            player.selectGame(1);
        }
        if (reopening) {
            QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Playing, 15000);
            QCOMPARE(player.cartridgeSave(), cartridgeSave);
            QVERIFY(player.problem().isEmpty());
            player.endSession();
            QTRY_COMPARE(player.phase(), PlayerModel::Home);
            continue;
        }

        QTRY_VERIFY2(player.problem().contains(reason), qPrintable(player.problem()));
        QVERIFY(player.problem().split(QLatin1Char('\n')).contains(QDir::toNativeSeparators(savePath)));
        QCOMPARE(player.pending(), PlayerModel::None);
        QCOMPARE(player.phase(), PlayerModel::Home);
        QVERIFY(phaseChanges.isEmpty());
        QVERIFY(!player.cartridgeSave());
        const auto report = player.diagnosticReport(window);
        QVERIFY(!report.contains(profile.path()));
        QVERIFY(!report.contains(QString::fromLatin1(digest)));
        const auto session = QJsonDocument::fromJson(report.toUtf8()).object().value("session").toObject();
        QCOMPARE(session.contains("save_board"), cartridgeSave);
        if (cartridgeSave) {
            QVERIFY(player.problem().contains(QStringLiteral("32768 bytes for SRAM (32 KiB)")));
            QCOMPARE(session.value("save_board").toObject().value("bytes").toInt(), 32768);
        }
        QTRY_VERIFY(openError->isVisible());
        QCOMPARE(openError->property("text").toString(), player.problem());
        QVERIFY(save.open(QIODevice::ReadOnly));
        QCOMPARE(save.readAll(), original);
        save.close();
        QVERIFY(QFile::rename(savePath, keptPath));
    }
    QFile kept(keptPath);
    QVERIFY(kept.open(QIODevice::ReadOnly));
    QCOMPARE(kept.readAll(), original);
    if (!cartridgeSave)
        QVERIFY(!QFile::exists(savePath));
}

void Workflow::exercise(const QTemporaryDir &profile, const QString &pcm, const QUrl &fixture, const QUrl &archive)
{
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

    auto *open = item(window, "openGameButton");
    QVERIFY(open);
    QTRY_VERIFY(visibleFocus(open));
    const auto *label = qvariant_cast<QQuickItem *>(open->property("contentItem"));
    QVERIFY(label);
    const QColor initial = label->property("color").value<QColor>();
    const QColor lightText(QStringLiteral("#ffffff"));
    const QColor darkText(QStringLiteral("#24182d"));
    QVERIFY(initial == lightText || initial == darkText);
    press(item(window, "themeButton"));
    QTRY_COMPARE(label->property("color").value<QColor>(), initial == lightText ? darkText : lightText);
    open->forceActiveFocus(Qt::ShortcutFocusReason);
    QTest::keyClick(window, Qt::Key_Space);
    auto *picker = window->findChild<QObject *>(QStringLiteral("gamePicker"));
    QVERIFY(picker);
    QTRY_VERIFY(pickerReady(window, picker));
    if (QGuiApplication::platformName() == QStringLiteral("xcb")) {
        QTest::keyClick(QGuiApplication::focusWindow(), Qt::Key_Escape);
    } else {
        QVERIFY(QMetaObject::invokeMethod(picker, "reject"));
    }
    QTRY_VERIFY(!picker->property("visible").toBool());
    // The offscreen platform has no window manager to restore activation.
    if (QGuiApplication::platformName() == QStringLiteral("offscreen"))
        window->requestActivate();
    QTRY_COMPARE(QGuiApplication::focusWindow(), window);
    QTRY_VERIFY(visibleFocus(open));
    QCOMPARE(player.phase(), PlayerModel::Home);

    QFile zip(archive.toLocalFile());
    QVERIFY(zip.open(QIODevice::ReadOnly));
    const auto originalZip = zip.readAll();
    zip.close();
    QFile cartridge(fixture.toLocalFile());
    QVERIFY(cartridge.open(QIODevice::ReadOnly));
    const auto digest = QCryptographicHash::hash(cartridge.readAll(), QCryptographicHash::Sha256).toHex();
    cartridge.close();
    const QString saves = profile.filePath(QStringLiteral("saves"));
    const QString savePath = QDir(saves).filePath(QString::fromLatin1(digest) + QStringLiteral(".sav"));
    const QString blocked = savePath + QStringLiteral(".partial");
    const QByteArray original(32 * 1024, char(0xff));
    QVERIFY(QDir().mkpath(blocked));
    QFile save(savePath);
    QVERIFY(save.open(QIODevice::WriteOnly));
    QCOMPARE(save.write(original), original.size());
    save.close();
    QVERIFY(picker->setProperty("selectedFile", archive));
    press(open);
    QTRY_VERIFY(pickerReady(window, picker));
    QVERIFY(QMetaObject::invokeMethod(picker, "accept"));
    if (QGuiApplication::platformName() == QStringLiteral("offscreen"))
        window->requestActivate();
    QTRY_COMPARE(QGuiApplication::focusWindow(), window);
    QTRY_COMPARE(player.pending(), PlayerModel::Choosing);
    QCOMPARE(player.archiveGames(), (QStringList{QStringLiteral("alternate.z64"), QStringLiteral("fill-input.z64")}));
    auto *chooser = window->findChild<QObject *>(QStringLiteral("archiveDialog"));
    QVERIFY(chooser);
    QTRY_VERIFY(chooser->property("visible").toBool());
    QTest::keyClick(window, Qt::Key_Escape);
    QTRY_COMPARE(player.pending(), PlayerModel::None);
    QCOMPARE(player.phase(), PlayerModel::Home);
    QVERIFY(save.open(QIODevice::ReadOnly));
    QCOMPARE(save.readAll(), original);
    save.close();
    auto *dropArea = item(window, "cartridgeDrop");
    QVERIFY(dropArea && dropArea->isVisible());
    const QPointF dropPoint = dropArea->mapToScene(dropArea->boundingRect().center()).toPoint();
    QMimeData fileDrag;
    fileDrag.setUrls({fixture, fixture});
    QDragEnterEvent multiple(dropPoint, Qt::CopyAction, &fileDrag, Qt::LeftButton, Qt::NoModifier);
    QGuiApplication::sendEvent(window, &multiple);
    QVERIFY(!multiple.isAccepted());
    QDragLeaveEvent leaveMultiple;
    QGuiApplication::sendEvent(window, &leaveMultiple);
    QCOMPARE(player.phase(), PlayerModel::Home);

    fileDrag.setUrls({fixture});
    QDragEnterEvent moveOnly(dropPoint, Qt::MoveAction, &fileDrag, Qt::LeftButton, Qt::NoModifier);
    QGuiApplication::sendEvent(window, &moveOnly);
    QVERIFY(!moveOnly.isAccepted());
    QDragLeaveEvent leaveMove;
    QGuiApplication::sendEvent(window, &leaveMove);
    QCOMPARE(player.phase(), PlayerModel::Home);

    fileDrag.setUrls({archive});
    const auto actions = Qt::CopyAction | Qt::MoveAction;
    QDragEnterEvent enter(dropPoint, actions, &fileDrag, Qt::LeftButton, Qt::ShiftModifier);
    enter.setDropAction(Qt::MoveAction);
    QGuiApplication::sendEvent(window, &enter);
    QVERIFY(enter.isAccepted());
    QCOMPARE(enter.dropAction(), Qt::CopyAction);
    QDragMoveEvent move(dropPoint, actions, &fileDrag, Qt::LeftButton, Qt::ShiftModifier);
    move.setDropAction(Qt::MoveAction);
    QGuiApplication::sendEvent(window, &move);
    QVERIFY(move.isAccepted());
    QCOMPARE(move.dropAction(), Qt::CopyAction);
    QDropEvent drop(dropPoint, actions, &fileDrag, Qt::LeftButton, Qt::ShiftModifier);
    drop.setDropAction(Qt::MoveAction);
    QGuiApplication::sendEvent(window, &drop);
    QVERIFY(drop.isAccepted());
    QCOMPARE(drop.dropAction(), Qt::CopyAction);
    QTRY_COMPARE(player.pending(), PlayerModel::Choosing);
    QTRY_VERIFY(chooser->property("visible").toBool());
    auto *games = item(window, "archiveGames");
    QTRY_VERIFY(games && games->hasActiveFocus());
    QTest::keyClick(window, Qt::Key_Down);
    QTest::keyClick(window, Qt::Key_Down);
    QTRY_COMPARE(games->property("currentIndex").toInt(), 1);
    QTest::keyClick(window, Qt::Key_Return);
    QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Playing, 15000);
    QCOMPARE(player.gameName(), QStringLiteral("fill-input.z64"));
    // Open stays a Home action. A second source cannot interrupt live progress.
    player.openGame(archive);
    QCOMPARE(player.phase(), PlayerModel::Playing);
    QCOMPARE(player.pending(), PlayerModel::None);
    QVERIFY(zip.open(QIODevice::ReadOnly));
    QCOMPARE(zip.readAll(), originalZip);
    zip.close();
    // Auto installs the Expansion Pak for an unspecified ED declaration, so
    // the authored guest first draws blue from above 4 MiB.
    QVERIFY(player.expansionActive());
    QCOMPARE(player.requestedPaks(), QList<int>(4, PlayerModel::AutoPak));
    QCOMPARE(player.installedPaks(), QList<int>(4, PlayerModel::NoPak));
    QVERIFY(player.cartridgeSave());
    auto *view = item(window, "gameView");
    QVERIFY(view);
    QTRY_COMPARE(QGuiApplication::focusWindow(), window);
    QTRY_VERIFY(view->hasActiveFocus());
    QTRY_COMPARE_WITH_TIMEOUT(center(window, view), QStringLiteral("0,0,31"), 15000);
#ifndef Q_OS_WIN
    QTRY_VERIFY(nonzeroAudioBytes(pcm) > 0);
    // Deliberately block Qt beyond the host's maximum queued PCM, then check
    // that the actual SDL sink still receives non-silent guest audio.
    QThread::msleep(300);
    const auto queuedBefore = nonzeroAudioBytes(pcm);
    QThread::msleep(100);
    QVERIFY(nonzeroAudioBytes(pcm) > queuedBefore);
#else
    Q_UNUSED(pcm);
#endif
    {
        // grabWindow() can draw a stalled window. First require Qt to start
        // a scene update on its own with the guest's response to X.
        QString staged;
        QObject observer;
        connect(window, &QQuickWindow::afterAnimating, &observer, [&] {
            const auto &frame = player.frame();
            if (!frame.isNull())
                staged = rgb5(frame.pixelColor(frame.rect().center()));
        });
        QTest::keyPress(window, Qt::Key_X);
        QTRY_COMPARE_WITH_TIMEOUT(staged, QStringLiteral("0,31,0"), 15000);
    }
    QTRY_COMPARE_WITH_TIMEOUT(center(window, view), QStringLiteral("0,31,0"), 15000);
#ifdef Q_OS_LINUX
    // XCB can deliver FocusOut and FocusIn before Qt announces a change
    // of focus window. The release over another application never reaches us.
    auto nativeFocus = [](quint8 type, WId id, quint8 detail) {
        xcb_focus_out_event_t event{};
        event.response_type = type;
        event.event = id;
        event.detail = detail;
        qintptr result = 0;
        return QAbstractEventDispatcher::instance()->filterNativeEvent(
            QByteArrayLiteral("xcb_generic_event_t"), &event, &result);
    };
    const auto id = window->winId();
    QVERIFY(!nativeFocus(XCB_FOCUS_OUT, id + 1, XCB_NOTIFY_DETAIL_NONLINEAR));
    QVERIFY(!nativeFocus(XCB_FOCUS_OUT, id, XCB_NOTIFY_DETAIL_POINTER));
    const auto before = player.fields();
    QTRY_VERIFY(player.fields() > before + 4);
    QCOMPARE(center(window, view), QStringLiteral("0,31,0"));
    QVERIFY(!nativeFocus(XCB_FOCUS_OUT, id, XCB_NOTIFY_DETAIL_NONLINEAR));
    QVERIFY(!nativeFocus(XCB_FOCUS_IN, id, XCB_NOTIFY_DETAIL_NONLINEAR));
    QCOMPARE(QGuiApplication::focusWindow(), window);
    QTRY_COMPARE_WITH_TIMEOUT(center(window, view), QStringLiteral("31,0,0"), 15000);

    // The XCB plugin can drain all the native events before dispatching
    // the original Qt key press. A new, different key cannot revive it.
    auto nativePress = [id](quint8 code, quint16 state = 0, quint32 time = 0) {
        xcb_key_press_event_t event{};
        event.response_type = XCB_KEY_PRESS;
        event.event = id;
        event.detail = code;
        event.state = state;
        event.time = time;
        qintptr result = 0;
        return QAbstractEventDispatcher::instance()->filterNativeEvent(
            QByteArrayLiteral("xcb_generic_event_t"), &event, &result);
    };
    auto qtPress = [window](bool shift = false) {
        QKeyEvent press(QEvent::KeyPress, Qt::Key_X, shift ? Qt::ShiftModifier : Qt::NoModifier,
                        53, 0, shift ? XCB_MOD_MASK_SHIFT : 0);
        QGuiApplication::sendEvent(window, &press);
    };
    QVERIFY(!nativePress(53));
    QVERIFY(!nativeFocus(XCB_FOCUS_OUT, id, XCB_NOTIFY_DETAIL_NONLINEAR));
    QVERIFY(!nativeFocus(XCB_FOCUS_IN, id, XCB_NOTIFY_DETAIL_NONLINEAR));
    QVERIFY(!nativePress(54));
    qtPress();
    const auto after = player.fields();
    QTRY_VERIFY(player.fields() > after + 4);
    QCOMPARE(center(window, view), QStringLiteral("31,0,0"));
    // Even the same physical key can have a different meaning on return.
    // X timestamps can coincide when all events arrive in one millisecond.
    QVERIFY(!nativePress(53));
    QVERIFY(!nativeFocus(XCB_FOCUS_OUT, id, XCB_NOTIFY_DETAIL_NONLINEAR));
    QVERIFY(!nativeFocus(XCB_FOCUS_IN, id, XCB_NOTIFY_DETAIL_NONLINEAR));
    QVERIFY(!nativePress(53, XCB_MOD_MASK_SHIFT));
    qtPress();
    qtPress(true);
    const auto shifted = player.fields();
    QTRY_VERIFY(player.fields() > shifted + 4);
    QCOMPARE(center(window, view), QStringLiteral("31,0,0"));
    QKeyEvent release(QEvent::KeyRelease, Qt::Key_X, Qt::ShiftModifier, 53, 0, XCB_MOD_MASK_SHIFT);
    QGuiApplication::sendEvent(window, &release);
    QVERIFY(!nativePress(53));
    qtPress();
    QTRY_COMPARE_WITH_TIMEOUT(center(window, view), QStringLiteral("0,31,0"), 15000);
#endif
    // Leave the other window mapped after switching back. Closing it during
    // the focus test would also request activation changes from the WM.
    QWindow other;
    if (QGuiApplication::platformName() == QStringLiteral("xcb")) {
        other.resize(160, 90);
        other.show();
        QVERIFY(QTest::qWaitForWindowExposed(&other));
        other.requestActivate();
        QTRY_COMPARE(QGuiApplication::focusWindow(), &other);
        QTest::keyRelease(&other, Qt::Key_X);
        QTRY_COMPARE_WITH_TIMEOUT(center(window, view), QStringLiteral("31,0,0"), 15000);
        window->requestActivate();
        QTRY_COMPARE(QGuiApplication::focusWindow(), window);
        QTRY_VERIFY(view->hasActiveFocus());
        QCOMPARE(center(window, view), QStringLiteral("31,0,0"));
        QTest::keyPress(window, Qt::Key_X);
        QTRY_COMPARE_WITH_TIMEOUT(center(window, view), QStringLiteral("0,31,0"), 15000);
    }
    QTest::keyClick(window, Qt::Key_Escape);
    QTRY_COMPARE(player.phase(), PlayerModel::Paused);
    const auto pausedAt = player.guestTicks();
    auto *resume = item(window, "resumeButton");
    QTRY_VERIFY(resume && visibleFocus(resume));
    auto *accessibleResume = QAccessible::queryAccessibleInterface(resume);
    QVERIFY(accessibleResume);
    int pauseDialogs = 0;
    for (auto *ancestor = accessibleResume->parent(); ancestor; ancestor = ancestor->parent()) {
        if (ancestor->role() == QAccessible::Dialog) {
            if (QAccessible::isActive())
                QCOMPARE(ancestor->text(QAccessible::Name), QStringLiteral("Game paused"));
            ++pauseDialogs;
        }
    }
    QCOMPARE(pauseDialogs, 1);
    QTest::keyRelease(window, Qt::Key_X);
#ifdef Q_OS_LINUX
    // Even if Qt keeps Resume focused, a native switch cancels a held
    // Return and disqualifies a press still waiting in the Qt event queue.
    auto sendReturn = [window](QEvent::Type type, quint32 time) {
        QKeyEvent key(type, Qt::Key_Return, Qt::NoModifier, 36, 0, 0);
        key.setTimestamp(time);
        QGuiApplication::sendEvent(window, &key);
    };
    QSignalSpy resumeClicks(resume, SIGNAL(clicked()));
    QVERIFY(resumeClicks.isValid());
    QVERIFY(!nativePress(36, 0, 10));
    sendReturn(QEvent::KeyPress, 10);
    QVERIFY(resume->property("down").toBool());
    QVERIFY(!nativeFocus(XCB_FOCUS_OUT, id, XCB_NOTIFY_DETAIL_POINTER));
    QVERIFY(!nativeFocus(XCB_FOCUS_OUT, id + 1, XCB_NOTIFY_DETAIL_NONLINEAR));
    QVERIFY(resume->property("down").toBool());
    QVERIFY(!nativeFocus(XCB_FOCUS_OUT, id, XCB_NOTIFY_DETAIL_NONLINEAR));
    QVERIFY(!nativeFocus(XCB_FOCUS_IN, id, XCB_NOTIFY_DETAIL_NONLINEAR));
    QVERIFY(visibleFocus(resume) && !resume->property("down").toBool());
    sendReturn(QEvent::KeyRelease, 11);
    QCOMPARE(resumeClicks.count(), 0);

    QVERIFY(!nativePress(36, 0, 20));
    QVERIFY(!nativeFocus(XCB_FOCUS_OUT, id, XCB_NOTIFY_DETAIL_NONLINEAR));
    QVERIFY(!nativeFocus(XCB_FOCUS_IN, id, XCB_NOTIFY_DETAIL_NONLINEAR));
    QVERIFY(!nativePress(36, 0, 30));
    sendReturn(QEvent::KeyPress, 20);
    QVERIFY(!resume->property("down").toBool());
    sendReturn(QEvent::KeyRelease, 21);
    QCOMPARE(resumeClicks.count(), 0);
    sendReturn(QEvent::KeyPress, 30);
    QVERIFY(resume->property("down").toBool());
    QVERIFY(!nativeFocus(XCB_FOCUS_OUT, id, XCB_NOTIFY_DETAIL_NONLINEAR));
    sendReturn(QEvent::KeyRelease, 31);
    QCOMPARE(resumeClicks.count(), 0);

    // A held key can keep repeating into the menu after focus returns.
    // Qt may miss the repeat flag on both halves of the X11 pair.
    QVERIFY(!nativeFocus(XCB_FOCUS_IN, id, XCB_NOTIFY_DETAIL_NONLINEAR));
    sendReturn(QEvent::KeyRelease, 40);
    QVERIFY(!nativePress(36, 0, 40));
    sendReturn(QEvent::KeyPress, 40);
    QVERIFY(!resume->property("down").toBool());
    sendReturn(QEvent::KeyRelease, 41);
    QCOMPARE(resumeClicks.count(), 0);
#endif
    window->resize(640, 440);
    QTRY_COMPARE(view->width(), 640);
    QCOMPARE(player.guestTicks(), pausedAt);
    QTest::keyClick(window, Qt::Key_Escape, Qt::ShiftModifier);
    QCOMPARE(player.pending(), PlayerModel::None);
    QCOMPARE(player.phase(), PlayerModel::Paused);
    QTest::keyClick(window, Qt::Key_Escape);
    QTRY_COMPARE(player.phase(), PlayerModel::Playing);
    QTRY_VERIFY(view->hasActiveFocus());
    QTRY_VERIFY(player.guestTicks() > pausedAt);
    QTRY_COMPARE_WITH_TIMEOUT(center(window, view), QStringLiteral("31,0,0"), 15000);
#ifdef Q_OS_LINUX
    // While a screen reader listens, Qt's AT-SPI bridge delivers copies of
    // key events without the X timestamp. Each new Return tap must still
    // activate the focused action, not look like a repeat of the last one.
    auto nativeKey = [id](quint8 type, quint8 code, quint32 time) {
        xcb_key_press_event_t event{};
        event.response_type = type;
        event.event = id;
        event.detail = code;
        event.time = time;
        qintptr result = 0;
        return QAbstractEventDispatcher::instance()->filterNativeEvent(
            QByteArrayLiteral("xcb_generic_event_t"), &event, &result);
    };
    auto untimed = [window](QEvent::Type type, Qt::Key key, quint32 code, const QString &text = {}) {
        QKeyEvent event(type, key, Qt::NoModifier, code, 0, 0, text);
        QCOMPARE(event.timestamp(), 0);
        QGuiApplication::sendEvent(window, &event);
    };
    for (quint32 tap = 0; tap < 2; ++tap) {
        QTest::keyClick(window, Qt::Key_Escape);
        QTRY_COMPARE(player.phase(), PlayerModel::Paused);
        QTRY_VERIFY(visibleFocus(resume));
        QVERIFY(!nativeKey(XCB_KEY_PRESS, 36, 60 + 10 * tap));
        untimed(QEvent::KeyPress, Qt::Key_Return, 36);
        QVERIFY(resume->property("down").toBool());
        QVERIFY(!nativeKey(XCB_KEY_RELEASE, 36, 61 + 10 * tap));
        untimed(QEvent::KeyRelease, Qt::Key_Return, 36);
        QTRY_COMPARE(player.phase(), PlayerModel::Playing);
        QTRY_VERIFY(view->hasActiveFocus());
    }
    // Qt checks shortcuts before the AT-SPI listener can delay or
    // consume a key. A new tap on the same key after a focus switch
    // must not let a delayed copy of the cancelled press arm Resume.
    auto checkShortcut = [window](const QString &text, quint32 time) {
        QKeyEvent original(QEvent::ShortcutOverride, Qt::Key_Return, Qt::NoModifier, 36, 0, 0, text);
        original.setTimestamp(time);
        QGuiApplication::sendEvent(window, &original);
    };
    struct Taps {
        quint32 press, release, next, up;
        bool queued, consumed;
    };
    for (auto taps : {
             Taps{72, 73, 74, 75, false, false}, // first shortcut checked before focus loss
             Taps{76, 77, 78, 79, true, false},  // both shortcut checks queued
             Taps{80, 81, 82, 83, false, true},  // listener consumes the old tap
             Taps{84, 85, 86, 86, false, false}, // fresh press and its release in the same ms
             Taps{87, 87, 87, 87, true, false},  // both taps in the same ms
             Taps{88, 89, 89, 89, true, false},  // focus change separates release from press
         }) {
        QTest::keyClick(window, Qt::Key_Escape);
        QTRY_COMPARE(player.phase(), PlayerModel::Paused);
        QTRY_VERIFY(visibleFocus(resume));
        const auto clicks = resumeClicks.count();
        const QString oldTap(1, u'\r');
        const QString newTap(1, u'\r');
        QVERIFY(!nativeKey(XCB_KEY_PRESS, 36, taps.press));
        if (!taps.queued)
            checkShortcut(oldTap, taps.press);
        QVERIFY(!nativeKey(XCB_KEY_RELEASE, 36, taps.release));
        QVERIFY(!nativeFocus(XCB_FOCUS_OUT, id, XCB_NOTIFY_DETAIL_NONLINEAR));
        QVERIFY(!nativeFocus(XCB_FOCUS_IN, id, XCB_NOTIFY_DETAIL_NONLINEAR));
        QVERIFY(!nativeKey(XCB_KEY_PRESS, 36, taps.next));
        QVERIFY(!nativeKey(XCB_KEY_RELEASE, 36, taps.up));
        // XCB can drain the entire batch before Qt checks any shortcut.
        if (taps.queued)
            checkShortcut(oldTap, taps.press);
        checkShortcut(newTap, taps.next);
        if (!taps.consumed) {
            untimed(QEvent::KeyPress, Qt::Key_Return, 36, oldTap);
            QVERIFY(!resume->property("down").toBool());
            untimed(QEvent::KeyRelease, Qt::Key_Return, 36);
            QCOMPARE(resumeClicks.count(), clicks);
        }
        untimed(QEvent::KeyPress, Qt::Key_Return, 36, newTap);
        QVERIFY(resume->property("down").toBool());
        untimed(QEvent::KeyRelease, Qt::Key_Return, 36);
        QTRY_COMPARE(player.phase(), PlayerModel::Playing);
        QCOMPARE(resumeClicks.count(), clicks + 1);
        QTRY_VERIFY(view->hasActiveFocus());
    }
    // An untimed X11 repeat pair that Qt didn't flag still can't arm Resume.
    QTest::keyClick(window, Qt::Key_Escape);
    QTRY_COMPARE(player.phase(), PlayerModel::Paused);
    QTRY_VERIFY(visibleFocus(resume));
    QVERIFY(!nativeKey(XCB_KEY_RELEASE, 36, 90));
    QVERIFY(!nativeKey(XCB_KEY_PRESS, 36, 90));
    untimed(QEvent::KeyRelease, Qt::Key_Return, 36);
    untimed(QEvent::KeyPress, Qt::Key_Return, 36);
    QVERIFY(!resume->property("down").toBool());
    QVERIFY(!nativeKey(XCB_KEY_RELEASE, 36, 91));
    untimed(QEvent::KeyRelease, Qt::Key_Return, 36);
    QCOMPARE(player.pending(), PlayerModel::None);
    QCOMPARE(player.phase(), PlayerModel::Paused);
    // Even the first linked press after a switch can be a repeat.
    QVERIFY(!nativeFocus(XCB_FOCUS_OUT, id, XCB_NOTIFY_DETAIL_NONLINEAR));
    QVERIFY(!nativeFocus(XCB_FOCUS_IN, id, XCB_NOTIFY_DETAIL_NONLINEAR));
    const QString held(1, u'\r');
    QVERIFY(!nativeKey(XCB_KEY_RELEASE, 36, 92));
    QVERIFY(!nativeKey(XCB_KEY_PRESS, 36, 92));
    checkShortcut(held, 92);
    untimed(QEvent::KeyRelease, Qt::Key_Return, 36);
    untimed(QEvent::KeyPress, Qt::Key_Return, 36, held);
    QVERIFY(!resume->property("down").toBool());
    QVERIFY(!nativeKey(XCB_KEY_RELEASE, 36, 93));
    untimed(QEvent::KeyRelease, Qt::Key_Return, 36);
    QCOMPARE(player.phase(), PlayerModel::Paused);
    QTest::keyClick(window, Qt::Key_Escape);
    QTRY_COMPARE(player.phase(), PlayerModel::Playing);
    QTRY_VERIFY(view->hasActiveFocus());
    // A fresh game key after a native focus switch still reaches the game.
    QVERIFY(!nativeFocus(XCB_FOCUS_OUT, id, XCB_NOTIFY_DETAIL_NONLINEAR));
    QVERIFY(!nativeFocus(XCB_FOCUS_IN, id, XCB_NOTIFY_DETAIL_NONLINEAR));
    QVERIFY(!nativeKey(XCB_KEY_PRESS, 53, 100));
    untimed(QEvent::KeyPress, Qt::Key_X, 53);
    QTRY_COMPARE_WITH_TIMEOUT(center(window, view), QStringLiteral("0,31,0"), 15000);
    QVERIFY(!nativeKey(XCB_KEY_RELEASE, 53, 101));
    untimed(QEvent::KeyRelease, Qt::Key_X, 53);
    QTRY_COMPARE_WITH_TIMEOUT(center(window, view), QStringLiteral("31,0,0"), 15000);
#endif

    QTest::keyClick(window, Qt::Key_F11);
    QTRY_COMPARE(window->visibility(), QWindow::FullScreen);
    // This profile blocks replacement of the cartridge save. The player
    // needs the recovery prompt even when normal fullscreen hints are hidden.
    QTRY_VERIFY(player.saveBlocked());
    auto *playStatus = item(window, "playStatus");
    QVERIFY(playStatus);
    QTRY_VERIFY(playStatus->isVisible());
    QVERIFY(playStatus->property("text").toString().contains(QStringLiteral("Pause for recovery")));
    QTRY_COMPARE_WITH_TIMEOUT(center(window, view), QStringLiteral("31,0,0"), 15000);
    QTRY_COMPARE(QGuiApplication::focusWindow(), window);
    QTRY_VERIFY(view->hasActiveFocus());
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
    QTRY_VERIFY(visibleFocus(resume));
    window->resize(420, 400);
    auto *controllers = item(window, "controllersButton");
    press(controllers);
    auto *closeControllers = item(window, "closeControllerDialog");
    QTRY_VERIFY(closeControllers && visibleFocus(closeControllers));
    // Skip any physical assignment controls before the next-launch choices.
    for (int i = 0; i < 8; ++i)
        player.controllerCommand(PlayerModel::PreviousControl);
    QTRY_COMPARE(window->activeFocusItem()->objectName(), QStringLiteral("gamePort1"));
    QTRY_VERIFY(visibleFocus(window->activeFocusItem()));
    player.controllerCommand(PlayerModel::ActivateControl);
    QCOMPARE(player.gamePorts().first(), PlayerModel::Auto);
    auto *controllerFeedback = item(window, "controllerFeedback");
    QTRY_VERIFY(controllerFeedback && controllerFeedback->isVisible());
    const auto feedbackInView = [&] {
        const auto bounds = controllerFeedback->mapRectToScene(controllerFeedback->boundingRect());
        const auto close = closeControllers->mapRectToScene(closeControllers->boundingRect());
        return bounds.top() >= 0 && bounds.bottom() <= close.top() && close.bottom() <= window->height();
    };
    QTRY_VERIFY(feedbackInView());
    QTRY_VERIFY(window->activeFocusItem()->mapRectToScene(window->activeFocusItem()->boundingRect()).bottom()
                <= controllerFeedback->mapRectToScene(controllerFeedback->boundingRect()).top());
    player.controllerCommand(PlayerModel::ActivateControl);
    QCOMPARE(player.gamePorts().first(), PlayerModel::Connected);
    QCOMPARE(player.presence().first(), PlayerModel::Auto);
    QVERIFY(player.saveGamePort(0, 3).isEmpty());
    QTest::keyClick(window, Qt::Key_Tab);
    QTRY_COMPARE(window->activeFocusItem()->objectName(), QStringLiteral("gamePak1"));
    auto *gamePak = window->activeFocusItem();
    QTRY_VERIFY(visibleFocus(gamePak));
    QCOMPARE(player.gamePaks().first(), UseProfile);
    QTest::keyClick(window, Qt::Key_Space);
    QTRY_COMPARE(player.gamePaks().first(), PlayerModel::NoPak);
    player.controllerCommand(PlayerModel::ActivateControl);
    QCOMPARE(player.gamePaks().first(), PlayerModel::ControllerPak);
    player.controllerCommand(PlayerModel::ActivateControl);
    QCOMPARE(player.gamePaks().first(), PlayerModel::RumblePak);
    player.controllerCommand(PlayerModel::ActivateControl);
    QCOMPARE(player.gamePaks().first(), PlayerModel::AutoPak);
    QTRY_VERIFY(gamePak->property("text").toString().endsWith(QStringLiteral("Auto (No Pak)")));
    QCOMPARE(player.installedPaks().first(), PlayerModel::NoPak);
    player.controllerCommand(PlayerModel::ActivateControl);
    QCOMPARE(player.gamePaks().first(), UseProfile);
    const auto assignments = player.gamepadRevision();
    QVERIFY(!player.swapGamepads(0, 0, assignments));
    QCOMPARE(player.gamepadRevision(), assignments);
    player.controllerCommand(PlayerModel::TogglePause);
    QTRY_VERIFY(visibleFocus(controllers));
    QCOMPARE(player.phase(), PlayerModel::Paused);
    press(controllers);
    QTRY_VERIFY(visibleFocus(closeControllers));
    player.controllerCommand(PlayerModel::ActivateControl);
    QTRY_VERIFY(visibleFocus(controllers));
    window->resize(640, 440);
    auto *padButton = item(window, "gamepadButtonsButton");
    press(padButton);
    QTRY_VERIFY(!resume->isEnabled());
    auto *covered = QAccessible::queryAccessibleInterface(resume);
    QVERIFY(covered && covered->state().disabled);
    if (auto *action = covered->actionInterface())
        action->doAction(QAccessibleActionInterface::pressAction());
    QCOMPARE(player.pending(), PlayerModel::None);
    QCOMPARE(player.phase(), PlayerModel::Paused);
    const auto padFocus = [&](QString name) {
        QTRY_COMPARE(window->activeFocusItem()->objectName(), name);
        QTRY_VERIFY(visibleFocus(window->activeFocusItem()));
    };
    padFocus(QStringLiteral("closeGamepadDialog"));
    player.controllerCommand(PlayerModel::NextControl);
    player.controllerCommand(PlayerModel::NextControl);
    padFocus(QStringLiteral("gamepadPort2"));
    player.controllerCommand(PlayerModel::ActivateControl);
    const bool hasStick = player.hasLeftStick(1);
    if (hasStick) {
        padFocus(QStringLiteral("captureStickCenter"));
        QVERIFY(!player.hasStickCenter(1));
        player.controllerCommand(PlayerModel::NextControl);
        padFocus(QStringLiteral("measureStickTravel"));
        QVERIFY(!player.hasStickTravel(1));
        player.controllerCommand(PlayerModel::ActivateControl);
        padFocus(QStringLiteral("applyStickTravel"));
        player.controllerCommand(PlayerModel::NextControl);
        padFocus(QStringLiteral("cancelStickTravel"));
        player.controllerCommand(PlayerModel::ActivateControl);
        padFocus(QStringLiteral("measureStickTravel"));
        player.controllerCommand(PlayerModel::NextControl);
    }
    padFocus(QStringLiteral("stickDeadZone"));
    player.controllerCommand(PlayerModel::ActivateControl);
    player.controllerCommand(PlayerModel::NextControl);
    padFocus(QStringLiteral("stickFullTravel"));
    player.controllerCommand(PlayerModel::ActivateControl);
    player.controllerCommand(PlayerModel::NextControl);
    padFocus(QStringLiteral("resetStick"));
    player.controllerCommand(PlayerModel::NextControl);
    padFocus(QStringLiteral("gamepadBinding0"));
    player.controllerCommand(PlayerModel::ActivateControl);
    padFocus(QStringLiteral("gamepadSource0"));
    player.controllerCommand(PlayerModel::NextControl);
    padFocus(QStringLiteral("gamepadSource1"));
    player.controllerCommand(PlayerModel::ActivateControl);
    padFocus(QStringLiteral("gamepadBinding0"));
    QCOMPARE(player.padSource(1, 0), 1);
    QCOMPARE(player.padSource(1, 1), 0);
    QCOMPARE(player.padSource(0, 0), 0);
    QCOMPARE(player.stickValue(0, false), 12);
    QCOMPARE(player.stickValue(0, true), 127);
    QCOMPARE(player.stickValue(1, false), 24);
    QCOMPARE(player.stickValue(1, true), 111);
    QVERIFY(!player.changeStick(1, 256, 127).isEmpty());
    {
        PlayerModel reopened(profile.path(), {});
        QCOMPARE(reopened.stickValue(1, false), 24);
        QCOMPARE(reopened.stickValue(1, true), 111);
        QVERIFY(!reopened.changeStick(1, 12, 127).isEmpty());
        QCOMPARE(reopened.padSource(1, 0), 1);
        QCOMPARE(reopened.padSource(1, 1), 0);
        QVERIFY(!reopened.resetPad(1).isEmpty()); // Home cannot edit a playing profile.
    }
    player.controllerCommand(PlayerModel::PreviousControl);
    player.controllerCommand(PlayerModel::PreviousControl);
    player.controllerCommand(PlayerModel::PreviousControl);
    player.controllerCommand(PlayerModel::PreviousControl);
    player.controllerCommand(PlayerModel::PreviousControl);
    if (hasStick) {
        player.controllerCommand(PlayerModel::PreviousControl);
        player.controllerCommand(PlayerModel::PreviousControl);
    }
    padFocus(QStringLiteral("resetGamepadButtons"));
    player.controllerCommand(PlayerModel::ActivateControl);
    padFocus(QStringLiteral("gamepadBackButton"));
    player.controllerCommand(PlayerModel::PreviousControl);
    padFocus(QStringLiteral("confirmResetGamepadButtons"));
    player.controllerCommand(PlayerModel::ActivateControl);
    padFocus(QStringLiteral("resetGamepadButtons"));
    QCOMPARE(player.padSource(1, 0), 0);
    QCOMPARE(player.stickValue(1, false), 24);
    player.controllerCommand(PlayerModel::NextControl);
    player.controllerCommand(PlayerModel::NextControl);
    player.controllerCommand(PlayerModel::NextControl);
    player.controllerCommand(PlayerModel::NextControl);
    if (hasStick) {
        player.controllerCommand(PlayerModel::NextControl);
        player.controllerCommand(PlayerModel::NextControl);
    }
    padFocus(QStringLiteral("resetStick"));
    player.controllerCommand(PlayerModel::ActivateControl);
    QCOMPARE(player.stickValue(1, false), 12);
    QCOMPARE(player.stickValue(1, true), 127);
    QTest::keyClick(window, Qt::Key_Escape);
    padFocus(QStringLiteral("gamepadPort2"));
    player.controllerCommand(PlayerModel::TogglePause);
    QTRY_VERIFY(visibleFocus(padButton));
    auto *keyboard = item(window, "keyboardButton");
    press(keyboard);
    auto *done = item(window, "closeKeyboard");
    QTRY_VERIFY(done && visibleFocus(done));
    // Repeater delegates are visual children. Navigate through the menu.
    QSet<QQuickItem *> visited;
    do {
        visited.insert(window->activeFocusItem());
        player.controllerCommand(PlayerModel::NextControl);
        QVERIFY(window->activeFocusItem() && !visited.contains(window->activeFocusItem()));
    } while (window->activeFocusItem()->objectName() != QStringLiteral("keyboardBinding8"));
    auto *binding = window->activeFocusItem();
    press(binding);
    QTRY_VERIFY(binding->property("primary").toBool());
    QTest::keyClick(window, Qt::Key_Escape);
    // With AT-SPI the key may still be in flight when keyClick returns.
    // Focus stays on the binding even while capture is active.
    QTRY_VERIFY(!binding->property("primary").toBool());
    QVERIFY(visibleFocus(binding));
    press(binding);
    QTRY_VERIFY(binding->property("primary").toBool());
    QTest::keyClick(window, Qt::Key_C);
    QTRY_COMPARE(player.keyBit(Qt::Key_C), 8);
    QCOMPARE(player.keyBit(Qt::Key_X), 9);
    QCOMPARE(Keyboard(profile.path()).bit(Qt::Key_C), 8);
    press(done);
    QTRY_VERIFY(visibleFocus(keyboard));
    press(resume);
    QTRY_COMPARE(player.phase(), PlayerModel::Playing);
    QTRY_VERIFY(view->hasActiveFocus());
    QTest::keyPress(window, Qt::Key_C);
    QTRY_COMPARE_WITH_TIMEOUT(center(window, view), QStringLiteral("0,31,0"), 15000);
    QTest::keyRelease(window, Qt::Key_C);
    QTRY_COMPARE_WITH_TIMEOUT(center(window, view), QStringLiteral("31,0,0"), 15000);
    QTest::keyClick(window, Qt::Key_Escape);
    QTRY_VERIFY(visibleFocus(resume));
    press(keyboard);
    QTRY_VERIFY(visibleFocus(done));
    press(item(window, "resetKeys"));
    QTRY_COMPARE(player.keyBit(Qt::Key_X), 8);
    // One-handed layouts replace every key, persist and stay editable.
    press(item(window, "leftHandKeys"));
    QTRY_COMPARE(player.keyBit(Qt::Key_Space), 8);
    QCOMPARE(player.keyBit(Qt::Key_W), 3);
    QCOMPARE(player.keyBit(Qt::Key_R), 17);
    QCOMPARE(player.keyBit(Qt::Key_Left), -1);
    press(item(window, "rightHandKeys"));
    QTRY_COMPARE(player.keyBit(Qt::Key_I), 3);
    QCOMPARE(player.keyBit(Qt::Key_Return), 17);
    QCOMPARE(Keyboard(profile.path()).bit(Qt::Key_I), 3);
    press(item(window, "resetKeys"));
    QTRY_COMPARE(player.keyBit(Qt::Key_X), 8);
    press(done);
    QTRY_VERIFY(visibleFocus(keyboard));

    // A toggle button latches on a short press and releases on the next.
    auto *toggleButtons = item(window, "toggleButtonsButton");
    press(toggleButtons);
    auto *closeToggles = item(window, "closeToggles");
    QTRY_VERIFY(closeToggles && visibleFocus(closeToggles));
    QVERIFY(!item(window, "clearToggles")->isEnabled());
    for (int i = 0; i < 5; ++i)
        player.controllerCommand(PlayerModel::NextControl);
    // Repeater delegates are visual children. Take the one with focus.
    QTRY_COMPARE(window->activeFocusItem()->objectName(), QStringLiteral("toggleButton0"));
    auto *toggleA = window->activeFocusItem();
    QVERIFY(visibleFocus(toggleA));
    player.controllerCommand(PlayerModel::ActivateControl);
    QTRY_COMPARE(player.toggleMask(0), 0x8000);
    QCOMPARE(player.toggleMask(1), 0);
    QVERIFY(toggleA->property("text").toString().contains(QStringLiteral("Toggle")));
    const auto *toggleState = QAccessible::queryAccessibleInterface(toggleA);
    QVERIFY(toggleState && toggleState->state().checkable && toggleState->state().checked);
    {
        PlayerModel reopened(profile.path(), {});
        QCOMPARE(reopened.toggleMask(0), 0x8000);
        QVERIFY(!reopened.setToggleMask(0, 0).isEmpty()); // Home cannot edit a playing profile.
    }
    player.controllerCommand(PlayerModel::TogglePause);
    QTRY_VERIFY(visibleFocus(toggleButtons));
    press(resume);
    QTRY_COMPARE(player.phase(), PlayerModel::Playing);
    QTRY_VERIFY(view->hasActiveFocus());
    QTest::keyClick(window, Qt::Key_X);
    QTRY_COMPARE_WITH_TIMEOUT(center(window, view), QStringLiteral("0,31,0"), 15000);
    QTest::qWait(300);
    QCOMPARE(center(window, view), QStringLiteral("0,31,0"));
    QTest::keyClick(window, Qt::Key_X);
    QTRY_COMPARE_WITH_TIMEOUT(center(window, view), QStringLiteral("31,0,0"), 15000);
    QTest::keyClick(window, Qt::Key_X);
    QTRY_COMPARE_WITH_TIMEOUT(center(window, view), QStringLiteral("0,31,0"), 15000);
    // Pausing releases the latch.
    QTest::keyClick(window, Qt::Key_Escape);
    QTRY_VERIFY(visibleFocus(resume));
    press(toggleButtons);
    QTRY_VERIFY(visibleFocus(closeToggles));
    press(item(window, "clearToggles"));
    QTRY_COMPARE(player.toggleMask(0), 0);
    QTRY_VERIFY(visibleFocus(closeToggles));
    press(closeToggles);
    QTRY_VERIFY(visibleFocus(toggleButtons));
    press(resume);
    QTRY_COMPARE(player.phase(), PlayerModel::Playing);
    QTRY_VERIFY(view->hasActiveFocus());
    QTRY_COMPARE_WITH_TIMEOUT(center(window, view), QStringLiteral("31,0,0"), 15000);
    QTest::keyClick(window, Qt::Key_Escape);
    QTRY_VERIFY(visibleFocus(resume));
    auto *pauseScroll = item(window, "pauseScroll");
    QVERIFY(pauseScroll);
    {
        // Busy actions are disabled while resuming and pausing. Focus waits
        // in an unannounced scope rather than the scroll view.
        FocusTrail trail(window);
        press(resume);
        QTRY_VERIFY(view->hasActiveFocus());
        QTest::keyClick(window, Qt::Key_Escape);
        QTRY_COMPARE(player.phase(), PlayerModel::Paused);
        QTRY_VERIFY2(visibleFocus(resume), qPrintable(trail.describe()));
        QVERIFY2(!trail.visited(pauseScroll), qPrintable(trail.describe()));
    }
    auto *returnButton = item(window, "returnButton");
    QVERIFY(player.saveBlocked());
    auto *pauseProblem = visualItem(window->contentItem(), QStringLiteral("pauseProblem"));
    QVERIFY(pauseProblem && pauseProblem->isVisible());
    QVERIFY(player.problem().contains(QStringLiteral("Cartridge save")));
    QVERIFY(player.problem().contains(QStringLiteral("Check the profile folder")));
    QVERIFY(player.problem().contains(QStringLiteral("Copy saves")));
    QCOMPARE(pauseProblem->property("text").toString(), player.problem());
    press(returnButton);
    QTRY_VERIFY(player.returnFailed());
    QTRY_VERIFY(player.problem().contains(QStringLiteral("Copy saves and end")));
    QCOMPARE(player.phase(), PlayerModel::Paused);

    auto *progressButton = item(window, "progressButton");
    press(progressButton);
    auto *captureState = item(window, "captureStateButton");
    auto *loadState = item(window, "loadStateButton");
    auto *closeProgress = item(window, "closeProgressButton");
    auto *restart = item(window, "restartGameButton");
    auto *cancelProgress = item(window, "cancelProgressButton");
    auto *confirmProgress = item(window, "confirmProgressButton");
    QTRY_VERIFY(visibleFocus(closeProgress));
    QVERIFY(captureState && restart && !restart->isEnabled());
    QVERIFY(cancelProgress && confirmProgress);
    player.controllerCommand(PlayerModel::NextControl);
    QTRY_VERIFY(visibleFocus(captureState));
    player.controllerCommand(PlayerModel::ActivateControl);
    QTRY_COMPARE(player.stateResult(), PlayerModel::Captured);
    const auto blockedTicks = player.guestTicks();
    press(loadState);
    QTRY_COMPARE(player.stateResult(), PlayerModel::SavePending);
    QCOMPARE(player.guestTicks(), blockedTicks);
    // A blocked game save still permits replacing the temporary state.
    press(captureState);
    QTRY_VERIFY(visibleFocus(cancelProgress));
    QCOMPARE(player.stateResult(), PlayerModel::SavePending);
    QTRY_VERIFY(confirmProgress->isEnabled());
    press(confirmProgress);
    QTRY_COMPARE(player.stateResult(), PlayerModel::Captured);
    QTRY_VERIFY(visibleFocus(captureState));
    QVERIFY(player.saveBlocked());
    QCOMPARE(player.guestTicks(), blockedTicks);
    press(closeProgress);
    QTRY_VERIFY(visibleFocus(progressButton));

    auto *diagnostics = item(window, "pauseDiagnosticButton");
    press(diagnostics);
    auto *preview = item(window, "reportPreview");
    QTRY_VERIFY(preview && preview->isVisible());
    const auto report = preview->property("text").toString();
    const auto object = QJsonDocument::fromJson(report.toUtf8()).object();
    QCOMPARE(object.value("schema").toInt(), 1);
    QCOMPARE(object.value("scope").toString(), QStringLiteral("pinch64-qt-player"));
    QCOMPARE(object.value("outcome").toString(), QStringLiteral("error"));
    QCOMPARE(object.value("failure_category").toString(), QStringLiteral("write_save"));
    verifyGuestVulkan(object);
    const auto session = object.value("session").toObject();
    QVERIFY(session.value("requested_memory_mib").isNull());
    QCOMPARE(session.value("active_memory_mib").toInt(), 8);
    QVERIFY(session.value("save_blocked").toBool());
    const auto audio = session.value("audio_producer").toObject();
    QVERIFY(audio.value("batches").toInteger() > 0);
    const auto peakQueued = audio.value("peak_queued_frames").toInteger();
    QVERIFY(peakQueued > 0);
    QVERIFY(peakQueued <= 12000);
    QVERIFY(audio.value("unavailable_batches").toInteger(-1) >= 0);
    QVERIFY(audio.value("dry_restarts").toInteger(-1) >= 0);
    QVERIFY(audio.value("startup_silence_frames").toInteger() > 0);
    const auto recovery = audio.value("recovery_silence_frames").toInteger(-1);
    QVERIFY(recovery >= 0);
    QVERIFY(audio.value("dropped_frames").toInteger(-1) >= 0);
    const auto pulls = session.value("audio_callback").toObject();
    QCOMPARE(pulls.size(), 9);
    QCOMPARE(pulls.value("queued_frames").toInteger(-1), 0);
    QCOMPARE(pulls.value("failed_writes").toInteger(-1), 0);
    QCOMPARE(pulls.value("failed_write_frames").toInteger(-1), 0);
    QVERIFY(pulls.value("trimmed_frames").toInteger(-1) >= 0);
    const auto shortPulls = pulls.value("short_pulls").toInteger(-1);
    QVERIFY(shortPulls >= 0);
    QVERIFY(recovery <= shortPulls * peakQueued);
    QVERIFY(pulls.value("missing_frames").toInteger(-1) >= shortPulls);
    QVERIFY(pulls.value("low_after_pull").toInteger(-1) >= shortPulls);
    QVERIFY(pulls.value("requests").toInteger(-1) >= pulls.value("low_after_pull").toInteger());
#ifndef Q_OS_WIN
    QVERIFY(pulls.value("requests").toInteger() > 0);
#endif
    QVERIFY(pulls.value("low_at_step_start").toInteger(-1) >= 0);
    const auto pacing = session.value("worker_pacing").toObject();
    QCOMPARE(pacing.size(), 8);
    for (const auto *key : {"requests", "guest_ticks", "late_requests", "rebases", "max_late_ns",
                           "work_ns",
                           "requested_wait_ns", "elapsed_wait_ns"}) {
        QVERIFY2(pacing.value(QLatin1StringView(key)).toInteger(-1) >= 0, key);
    }
    const auto requests = pacing.value("requests").toInteger();
    const auto lateRequests = pacing.value("late_requests").toInteger();
    QVERIFY(player.fields() > 0);
    QCOMPARE(pacing.value("guest_ticks").toInteger(-1), qint64(player.guestTicks()));
    QVERIFY(qulonglong(requests) >= player.fields());
    QVERIFY(requests >= lateRequests);
    QVERIFY(lateRequests >= pacing.value("rebases").toInteger());
    QVERIFY(pacing.value("work_ns").toInteger() > 0);
    const auto sampling = session.value("input_sampling").toObject();
    QCOMPARE(sampling.size(), 2);
    for (const auto *source : {"keyboard", "gamepads"}) {
        const auto stats = sampling.value(QLatin1StringView(source)).toObject();
        QCOMPARE(stats.size(), 6);
        for (const auto *key : {"samples", "superseded", "last_request", "last_wait_ns",
                               "max_wait_ns", "total_wait_ns"}) {
            QVERIFY2(stats.value(QLatin1StringView(key)).toInteger(-1) >= 0, key);
        }
        const auto last = stats.value("last_request").toInteger();
        QVERIFY(last <= requests);
        QVERIFY(stats.value("samples").toInteger() <= last);
        QVERIFY(stats.value("last_wait_ns").toInteger() <= stats.value("max_wait_ns").toInteger());
        QVERIFY(stats.value("max_wait_ns").toInteger() <= stats.value("total_wait_ns").toInteger());
    }
    // The remapped key press and release above produced distinct guest images.
    QVERIFY(sampling.value("keyboard").toObject().value("samples").toInteger() >= 2);
    QFile executable(QCoreApplication::applicationFilePath());
    QVERIFY(executable.open(QIODevice::ReadOnly));
    const auto buildHash = QCryptographicHash::hash(executable.readAll(), QCryptographicHash::Sha256).toHex();
    QCOMPARE(object.value("build").toObject().value("executable_sha256").toString(), QString::fromLatin1(buildHash));
    QVERIFY(!report.contains(profile.path()));
    QVERIFY(!report.contains(fixture.fileName()));
    QVERIFY(!report.contains(QString::fromLatin1(digest)));

    QFile exportFile(profile.filePath(QStringLiteral("diagnostics.json")));
    QCOMPARE(player.saveDiagnostic(QUrl::fromLocalFile(exportFile.fileName()), report), PlayerModel::ReportSaved);
    QVERIFY(exportFile.open(QIODevice::ReadOnly));
    QCOMPARE(exportFile.readAll(), report.toUtf8());
    exportFile.close();
    QCOMPARE(player.saveDiagnostic(QUrl::fromLocalFile(exportFile.fileName()), QStringLiteral("{}")),
        PlayerModel::ReportAlreadyExists);
    QVERIFY(exportFile.open(QIODevice::ReadOnly));
    QCOMPARE(exportFile.readAll(), report.toUtf8());
    exportFile.close();
    QCOMPARE(player.saveDiagnostic(QUrl::fromLocalFile(save.fileName()), report), PlayerModel::ReportNeedsJson);
    QCOMPARE(player.saveDiagnostic(QUrl::fromLocalFile(profile.filePath(QStringLiteral("missing/report.json"))), report),
        PlayerModel::ReportWriteError);
    player.controllerCommand(PlayerModel::TogglePause);
    QTRY_VERIFY(visibleFocus(diagnostics));
    QCOMPARE(player.phase(), PlayerModel::Paused);
    player.controllerCommand(PlayerModel::ActivateControl);
    QTRY_VERIFY(visibleFocus(item(window, "reportCloseButton")));
    const auto reopenedReport = QJsonDocument::fromJson(preview->property("text").toString().toUtf8()).object();
    QCOMPARE(reopenedReport.value("session").toObject().value("worker_pacing").toObject(), pacing);
    QCOMPARE(reopenedReport.value("session").toObject().value("worker_run"), session.value("worker_run"));
    QCOMPARE(reopenedReport.value("session").toObject().value("input_sampling").toObject(), sampling);
    auto *reportSave = item(window, "reportSaveButton");
    auto *reportPicker = window->findChild<QObject *>(QStringLiteral("reportPicker"));
    QVERIFY(reportSave && reportPicker);
    player.controllerCommand(PlayerModel::NextControl);
    QTRY_VERIFY(visibleFocus(reportSave));
    player.controllerCommand(PlayerModel::ActivateControl);
    QTRY_VERIFY(pickerReady(window, reportPicker));
    if (QGuiApplication::platformName() == QStringLiteral("xcb")) {
        QTest::keyClick(QGuiApplication::focusWindow(), Qt::Key_Escape);
    } else {
        QVERIFY(QMetaObject::invokeMethod(reportPicker, "reject"));
    }
    QTRY_VERIFY(!reportPicker->property("visible").toBool());
    if (QGuiApplication::platformName() == QStringLiteral("offscreen"))
        window->requestActivate();
    QTRY_COMPARE(QGuiApplication::focusWindow(), window);
    QTRY_VERIFY(visibleFocus(reportSave));
    QCOMPARE(QJsonDocument::fromJson(preview->property("text").toString().toUtf8()).object(), reopenedReport);
    player.controllerCommand(PlayerModel::PreviousControl);
    QTRY_VERIFY(visibleFocus(item(window, "reportCloseButton")));
    player.controllerCommand(PlayerModel::ActivateControl);
    QTRY_VERIFY(visibleFocus(diagnostics));
    QCOMPARE(player.phase(), PlayerModel::Paused);
    QVERIFY(save.open(QIODevice::ReadOnly));
    QCOMPARE(save.readAll(), original);
    save.close();
    QVERIFY(QDir().rmdir(blocked));
    // A different writer changed a previously valid SRAM image while paused.
    auto external = original;
    external[128] = 42;
    QVERIFY(save.open(QIODevice::WriteOnly));
    QCOMPARE(save.write(external), external.size());
    save.close();
    press(returnButton);
    QTRY_VERIFY(player.saveConflict());
    QCOMPARE(player.phase(), PlayerModel::Paused);
    QVERIFY(player.problem().contains(QDir::toNativeSeparators(savePath)));
    const QString conflictReport = player.diagnosticReport(window);
    QVERIFY(conflictReport.contains(QStringLiteral("save_conflict")));
    QVERIFY(!conflictReport.contains(QString::fromLatin1(digest)));
    QVERIFY(!conflictReport.contains(profile.path()));
    const QString preserved = profile.filePath(QStringLiteral("external.sav"));
    QVERIFY(QFile::rename(savePath, preserved));
    {
        // Closing the pause dialog goes straight to Open game, not Gameplay.
        FocusTrail trail(window);
        press(returnButton);
        QTRY_COMPARE(player.phase(), PlayerModel::Home);
        QTRY_VERIFY2(visibleFocus(open), qPrintable(trail.describe()));
        QVERIFY2(!trail.visited(pauseScroll) && !trail.visited(view), qPrintable(trail.describe()));
    }
    QVERIFY(!player.saveConflict());
    const auto homeReport = QJsonDocument::fromJson(player.diagnosticReport(window).toUtf8()).object();
    QVERIFY(!homeReport.value("session").toObject().contains("save_failures"));
    QVERIFY(!homeReport.value("session").toObject().contains("worker_pacing"));
    QVERIFY(!homeReport.value("session").toObject().contains("worker_run"));
    QVERIFY(!homeReport.value("session").toObject().contains("input_sampling"));
    const auto homeBackend = homeReport.value("backend");
    QVERIFY(homeBackend.isObject());
    QVERIFY(!homeBackend.toObject().contains("guest_vulkan"));
    QFile externalFile(preserved);
    QVERIFY(externalFile.open(QIODevice::ReadOnly));
    QCOMPARE(externalFile.readAll(), external);
    // On Windows SDL opens the disk sink exclusively. Returning Home must
    // release it while the player remains available for another game.
    QVERIFY(nonzeroAudioBytes(pcm) > 0);
    QVERIFY(save.open(QIODevice::ReadOnly));
    auto committed = original;
    committed.replace(0, 4, QByteArray(4, '\0')); // erased 0xffffffff + 1 on boot
    QCOMPARE(save.readAll(), committed);
    save.close();
    QTRY_VERIFY(visibleFocus(open));
    QCOMPARE(player.pending(), PlayerModel::None);

    // Compact, enlarged text can leave a focused launch option below the
    // viewport. Follow the same keyboard route a player uses from Home.
    const auto originalFont = window->property("font");
    auto enlargedFont = originalFont.value<QFont>();
    enlargedFont.setPointSize(20);
    QVERIFY(window->setProperty("font", enlargedFont));
    window->resize(420, 400);
    QTRY_COMPARE(window->size(), QSize(420, 400));
    QTest::keyClick(window, Qt::Key_Tab);
    QTRY_VERIFY(visibleFocus(item(window, "gameSetupButton")));
    QTest::keyClick(window, Qt::Key_Space);
    auto *expansion = item(window, "expansionPak");
    QTRY_VERIFY(expansion && expansion->isVisible() && expansion->isEnabled());
    QTest::keyClick(window, Qt::Key_Tab);
    QTRY_VERIFY(expansion->hasActiveFocus());
    QTest::keyClick(window, Qt::Key_Down);
    QTest::keyClick(window, Qt::Key_Down);
    QTRY_COMPARE(player.requestedMemoryMiB(), 8);
    QVERIFY(!player.pauseOnDisconnect());
    QTest::keyClick(window, Qt::Key_Tab);
    auto *disconnectPause = item(window, "disconnectPause");
    QTRY_VERIFY(disconnectPause && disconnectPause->hasActiveFocus());
    QTRY_VERIFY(disconnectPause->property("visualFocus").toBool());
    QTRY_VERIFY(window->contentItem()->boundingRect().contains(
        disconnectPause->mapRectToScene(disconnectPause->boundingRect())));
    QTest::keyClick(window, Qt::Key_Space);
    QTRY_VERIFY(player.pauseOnDisconnect());
    auto *pakChoice = item(window, "controllerPakChoice1");
    QVERIFY(pakChoice && pakChoice->isVisible() && pakChoice->isEnabled());
    QTest::keyClick(window, Qt::Key_Tab);
    QTRY_COMPARE(window->activeFocusItem()->objectName(), QStringLiteral("controllerPresence1"));
    QTest::keyClick(window, Qt::Key_Tab);
    QTRY_VERIFY(pakChoice->hasActiveFocus());
    QTRY_VERIFY(pakChoice->mapRectToScene(pakChoice->boundingRect()).right() <= window->width());
    QTRY_VERIFY(pakChoice->mapRectToScene(pakChoice->boundingRect()).bottom() <= window->height());
    QCOMPARE(pakChoice->property("currentText").toString(), QStringLiteral("Auto"));
    QTest::keyClick(window, Qt::Key_Down);
    QTRY_COMPARE(player.requestedPaks().first(), PlayerModel::NoPak);
    QCOMPARE(pakChoice->property("currentText").toString(), QStringLiteral("No accessory"));
    QTest::keyClick(window, Qt::Key_Down);
    QTRY_COMPARE(player.requestedPaks().first(), PlayerModel::ControllerPak);
    // Follow the actual setup controls across the compact scroll area.
    for (int port = 1; port < 4; ++port) {
        QTest::keyClick(window, Qt::Key_Tab);
        QTRY_COMPARE(window->activeFocusItem()->objectName(),
                     QStringLiteral("controllerPresence%1").arg(port + 1));
        QTest::keyClick(window, Qt::Key_Down);
        QTest::keyClick(window, Qt::Key_Tab);
        QTRY_COMPARE(window->activeFocusItem()->objectName(),
                     QStringLiteral("controllerPakChoice%1").arg(port + 1));
        QTest::keyClick(window, Qt::Key_Down);
        QTest::keyClick(window, Qt::Key_Down);
        if (port == 2)
            QTest::keyClick(window, Qt::Key_Down);
    }
    const QList<int> modes{0, 1, 1, 1};
    QTRY_COMPARE(player.presence(), modes);
    const QList<int> configured{1, 1, 2, 1};
    QTRY_COMPARE(player.requestedPaks(), configured);
    QVERIFY(!QFile::exists(profile.filePath(QStringLiteral("setup.bin"))));
    QTest::keyClick(window, Qt::Key_Tab);
    auto *saveSetup = item(window, "saveSetupButton");
    QTRY_VERIFY(saveSetup && visibleFocus(saveSetup));
    QTest::keyClick(window, Qt::Key_Space);
    QFile setup(profile.filePath(QStringLiteral("setup.bin")));
    QTRY_VERIFY(setup.exists());
    QVERIFY(setup.open(QIODevice::ReadOnly));
    QCOMPARE(setup.readAll(),
        QByteArrayLiteral("P64SET\x02\x01" "\x00\x01\x01\x01" "\x01\x01\x02\x01" "\x01"));
    setup.close();
    {
        PlayerModel reopened(profile.path(), {});
        QVERIFY(reopened.ready() && reopened.setupWarning().isEmpty());
        QCOMPARE(reopened.requestedMemoryMiB(), 8);
        QVERIFY(reopened.pauseOnDisconnect());
        QCOMPARE(reopened.presence(), modes);
        QCOMPARE(reopened.requestedPaks(), configured);
        reopened.resetSetup();
        QCOMPARE(reopened.requestedMemoryMiB(), 0);
        QVERIFY(!reopened.pauseOnDisconnect());
        QCOMPARE(reopened.presence(), QList<int>({0, 0, 0, 0}));
        QCOMPARE(reopened.requestedPaks(), QList<int>(4, PlayerModel::AutoPak));
    }
    QByteArray importedBytes(32 * 1024, char(0));
    importedBytes[0x500] = 0x35;
    QFile importSource(profile.filePath(QStringLiteral("backup.mpk")));
    QVERIFY(importSource.open(QIODevice::WriteOnly | QIODevice::NewOnly));
    QCOMPARE(importSource.write(importedBytes), importedBytes.size());
    importSource.close();
    const auto importUrl = QUrl::fromLocalFile(importSource.fileName());
    auto *importPicker = window->findChild<QObject *>(QStringLiteral("cardPicker"));
    auto *importButton = item(window, "importCardButton");
    QVERIFY(importButton && importPicker);
    QTest::keyClick(window, Qt::Key_Tab);
    QTRY_VERIFY(visibleFocus(item(window, "resetSetupButton")));
    QTest::keyClick(window, Qt::Key_Tab);
    auto *clearOverrides = item(window, "clearControllerOverridesButton");
    QTRY_VERIFY(clearOverrides && visibleFocus(clearOverrides));
    const auto fitsSetup = [&] {
        const auto rect = clearOverrides->boundingRect();
        return clearOverrides->parentItem()->boundingRect().contains(clearOverrides->mapRectToItem(clearOverrides->parentItem(), rect))
            && window->contentItem()->boundingRect().contains(clearOverrides->mapRectToScene(rect));
    };
    QTRY_VERIFY(fitsSetup());
    QVERIFY(player.sessionPorts() && player.sessionPaks());
    QTest::keyClick(window, Qt::Key_Space);
    QTRY_COMPARE(player.sessionPorts(), 0u);
    QTRY_COMPARE(player.sessionPaks(), 0u);
    QCOMPARE(player.presence(), modes);
    QCOMPARE(player.requestedPaks(), configured);
    QCOMPARE(player.requestedMemoryMiB(), 8);
    QVERIFY(player.pauseOnDisconnect());
    QTRY_VERIFY(visibleFocus(clearOverrides) && fitsSetup());
    QTest::keyClick(window, Qt::Key_Tab);
    QTRY_VERIFY(visibleFocus(item(window, "restoreCardButton")));
    QTest::keyClick(window, Qt::Key_Tab);
    QTRY_VERIFY(visibleFocus(importButton));
    for (bool accept : {false, true}) {
        QVERIFY(importPicker->setProperty("selectedFile", importUrl));
        QTest::keyClick(window, Qt::Key_Space);
        QTRY_VERIFY(pickerReady(window, importPicker));
        QVERIFY(!open->isEnabled());
        QVERIFY(QMetaObject::invokeMethod(importPicker, accept ? "accept" : "reject"));
        if (QGuiApplication::platformName() == QStringLiteral("offscreen"))
            window->requestActivate();
        QTRY_VERIFY(visibleFocus(importButton));
        QCOMPARE(QFile::exists(profile.filePath(QStringLiteral("paks/controller-1.mpk"))), accept);
    }
    QTRY_VERIFY(window->property("setupFeedback").toString().contains(QStringLiteral("card 1")));
    QCOMPARE(player.requestedPaks(), configured);
    PlayerModel retained(profile.path(), {});
    QCOMPARE(retained.requestedMemoryMiB(), 8);
    QCOMPARE(retained.requestedPaks(), configured);
    // Two one-block notes in slots 1 and 16, plus 121 free blocks.
    QByteArray shared(32 * 1024, '\0');
    for (int offset : {0x20, 0x60, 0x80, 0xc0})
        shared.replace(offset + 24, 8, QByteArray::fromHex("000101000101fef1"));
    for (int table : {0x100, 0x200}) {
        shared[table + 1] = 109; // (121 * 3 + 2) mod 256
        for (int page = 5; page < 128; ++page)
            shared[table + 2 * page + 1] = page < 7 ? 1 : 3;
    }
    shared.replace(0x300, 19, QByteArray::fromHex("4e50514550360005020300001a000000291a24"));
    shared.replace(0x4e0, 17, QByteArray::fromHex("0000004545350006020300000000000019"));
    QFile sharedFile(profile.filePath(QStringLiteral("paks/controller-4.mpk")));
    QVERIFY(sharedFile.open(QIODevice::WriteOnly | QIODevice::NewOnly));
    QCOMPARE(sharedFile.write(shared), shared.size());
    sharedFile.close();
    QVERIFY(window->setProperty("font", originalFont));
    window->resize(640, 440);
    player.openGame(fixture);
    QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Playing, 15000);
    QCOMPARE(player.gameName(), fixture.fileName());
    QVERIFY(window->title().startsWith(fixture.fileName()));
    QVERIFY(player.expansionActive());
    QVERIFY(player.cartridgeSave());
    QCOMPARE(player.installedPaks(), configured);
    player.setPresence(1, PlayerModel::Empty);
    QCOMPARE(player.presence(), modes);
    player.setRequestedPak(1, PlayerModel::NoPak);
    QCOMPARE(player.requestedPaks(), configured);
    const auto readPak = [&] {
        QFile pak(profile.filePath(QStringLiteral("paks/controller-1.mpk")));
        return pak.open(QIODevice::ReadOnly) ? pak.readAll() : QByteArray{};
    };
    QByteArray expectedPak = importedBytes;
    QVERIFY(importSource.open(QIODevice::ReadOnly));
    QCOMPARE(importSource.readAll(), importedBytes);
    importSource.close();
    expectedPak[0x7fe0] = 1;
    QTRY_COMPARE(readPak(), expectedPak);
    // A blue frame requires the guest to observe expanded memory and the
    // renderer to scan out the guest's framebuffer above 4 MiB.
    QTRY_COMPARE_WITH_TIMEOUT(center(window, view), QStringLiteral("0,0,31"), 15000);
    QTest::keyClick(window, Qt::Key_Escape);
    QTRY_COMPARE(player.phase(), PlayerModel::Paused);
    QVERIFY(!player.hasState());
    QVERIFY(!player.saveBlocked());
    QVERIFY(player.problem().isEmpty());
    QTRY_VERIFY(diagnostics->isVisible());
    press(diagnostics);
    QTRY_VERIFY(preview->hasActiveFocus());
    const auto observed = QJsonDocument::fromJson(preview->property("text").toString().toUtf8()).object();
    QCOMPARE(observed.value("outcome").toString(), QStringLiteral("observed"));
    verifyGuestVulkan(observed);
    const auto expandedSession = observed.value("session").toObject();
    QCOMPARE(expandedSession.value("requested_memory_mib").toInt(), 8);
    QCOMPARE(expandedSession.value("active_memory_mib").toInt(), 8);
    verifyNativeCpu(expandedSession.value("native_cpu"), true);
    const auto producer = expandedSession.value("audio_producer").toObject();
    QVERIFY(producer.value("batches").toInteger() > 0);
    press(item(window, "reportCloseButton"));
    QTRY_VERIFY(visibleFocus(diagnostics));
    press(progressButton);
    QTRY_VERIFY(visibleFocus(closeProgress));
    press(captureState);
    QTRY_COMPARE(player.stateResult(), PlayerModel::Captured);
    const auto capturedTicks = player.guestTicks();
    const auto beforeResume = expandedSession.value("worker_pacing").toObject().value("requests").toInteger();
    press(closeProgress);
    press(resume);
    QTRY_COMPARE(player.phase(), PlayerModel::Playing);
    QTRY_VERIFY(view->hasActiveFocus());
    QTest::keyPress(window, Qt::Key_X);
    QTRY_COMPARE_WITH_TIMEOUT(center(window, view), QStringLiteral("0,31,0"), 15000);
    QTest::keyRelease(window, Qt::Key_X);
    QTRY_COMPARE_WITH_TIMEOUT(center(window, view), QStringLiteral("31,0,0"), 15000);
    QTest::keyClick(window, Qt::Key_Escape);
    QTRY_COMPARE(player.phase(), PlayerModel::Paused);
    QVERIFY(player.guestTicks() > capturedTicks);
    const auto afterResume = QJsonDocument::fromJson(player.diagnosticReport(window).toUtf8())
                                 .object().value("session").toObject();
    const auto resumedRequests = afterResume.value("worker_pacing").toObject().value("requests").toInteger();
    QVERIFY(resumedRequests > beforeResume);
    const auto run = afterResume.value("worker_run").toObject();
    QCOMPARE(run.value("requests").toInteger(), resumedRequests - beforeResume);
    QVERIFY(run.value("max_work_request").toInteger() > beforeResume);
    QVERIFY(run.value("max_work_request").toInteger() <= resumedRequests);
    press(progressButton);
    QTRY_VERIFY(visibleFocus(closeProgress));
    press(loadState);
    QTRY_COMPARE_WITH_TIMEOUT(player.stateResult(), PlayerModel::Loaded, 15000);
    QCOMPARE(player.phase(), PlayerModel::Paused);
    QCOMPARE(player.guestTicks(), capturedTicks);
    const auto restoredReport = QJsonDocument::fromJson(player.diagnosticReport(window).toUtf8()).object();
    verifyGuestVulkan(restoredReport);
    QVERIFY(!restoredReport.value("session").toObject().contains("worker_run"));
    verifyNativeCpu(restoredReport.value("session").toObject().value("native_cpu"), false);
    press(closeProgress);
    press(resume);
    QTRY_COMPARE(player.phase(), PlayerModel::Playing);
    QTRY_COMPARE_WITH_TIMEOUT(center(window, view), QStringLiteral("0,0,31"), 15000);
    QTRY_VERIFY(view->hasActiveFocus());
    QTest::keyPress(window, Qt::Key_Z);
    expectedPak[0x7fe0] = 2;
    QTRY_COMPARE(readPak(), expectedPak);
    QTest::keyRelease(window, Qt::Key_Z);
    QTest::keyClick(window, Qt::Key_Escape);
    QTRY_COMPARE(player.phase(), PlayerModel::Paused);
    const auto pakProtectedTicks = player.guestTicks();
    const auto currentCpu = [&] {
        const auto report = QJsonDocument::fromJson(player.diagnosticReport(window).toUtf8()).object();
        return report.value("session").toObject().value("native_cpu");
    };
    const auto resumedCpu = currentCpu();
#ifdef PINCH64_QT_NATIVE_CPU
    // An immediate replay can reuse the loop without compiling anything new.
    const auto resumed = resumedCpu.toObject();
    const auto blocks = resumed.value("reused_blocks").toInteger();
    const auto retired = resumed.value("reused_retired").toInteger();
    QVERIFY(blocks > 0);
    QVERIFY(retired >= blocks && retired <= resumed.value("native_retired").toInteger());
#else
    QVERIFY(resumedCpu.isUndefined());
#endif
    press(progressButton);
    QTRY_VERIFY(visibleFocus(closeProgress));
    // A new action can arrive in the same poll as the failed load, before
    // the event loop runs its deferred focus restoration.
    const auto afterLoad = connect(&player, &PlayerModel::statusChanged, window, [&] {
        if (player.stateResult() == PlayerModel::ProtectControllerPak && player.pending() == PlayerModel::None) {
            press(captureState);
            QVERIFY(visibleFocus(cancelProgress));
            // Deliver Escape in this poll even when the platform input
            // filter would defer a synthetic key until the next event loop.
            QKeyEvent down(QEvent::KeyPress, Qt::Key_Escape, Qt::NoModifier);
            QKeyEvent up(QEvent::KeyRelease, Qt::Key_Escape, Qt::NoModifier);
            QCoreApplication::sendEvent(window, &down);
            QCoreApplication::sendEvent(window, &up);
            QVERIFY(visibleFocus(captureState));
        }
    });
    press(loadState);
    QTRY_COMPARE(player.stateResult(), PlayerModel::ProtectControllerPak);
    disconnect(afterLoad);
    QCoreApplication::sendPostedEvents(nullptr, QEvent::MetaCall);
    QCOMPARE(window->activeFocusItem(), captureState);
    QVERIFY(visibleFocus(captureState));
    QCOMPARE(player.guestTicks(), pakProtectedTicks);
    QCOMPARE(currentCpu(), resumedCpu);
    QCOMPARE(readPak(), expectedPak);
    QCOMPARE(player.pending(), PlayerModel::None);

    // One poll can queue both activations and the move toward Confirm.
    player.controllerCommand(PlayerModel::ActivateControl);
    player.controllerCommand(PlayerModel::NextControl);
    player.controllerCommand(PlayerModel::ActivateControl);
    QTRY_VERIFY(visibleFocus(captureState));
    QCOMPARE(player.stateResult(), PlayerModel::ProtectControllerPak);
    QCOMPARE(player.pending(), PlayerModel::None);
    QCOMPARE(player.guestTicks(), pakProtectedTicks);

    press(captureState);
    QTRY_VERIFY(visibleFocus(cancelProgress));
    QVERIFY(!confirmProgress->isEnabled());
    const auto replacePoint = confirmProgress->mapToScene(confirmProgress->boundingRect().center()).toPoint();
    QTest::mouseClick(window, Qt::LeftButton, Qt::NoModifier, replacePoint);
    QTRY_VERIFY(confirmProgress->isEnabled());
    QCOMPARE(player.stateResult(), PlayerModel::ProtectControllerPak);
    QCOMPARE(player.pending(), PlayerModel::None);
    press(confirmProgress);
    QTRY_COMPARE(player.stateResult(), PlayerModel::Captured);
    QTRY_VERIFY(visibleFocus(captureState));
    press(loadState);
    QTRY_COMPARE(player.stateResult(), PlayerModel::Loaded);
    QCOMPARE(player.guestTicks(), pakProtectedTicks);
    QCOMPARE(readPak(), expectedPak);
    press(closeProgress);
    press(resume);
    QTRY_COMPARE(player.phase(), PlayerModel::Playing);
    QTRY_VERIFY(view->hasActiveFocus());
    QTest::keyPress(window, Qt::Key_C);
    const auto durablePrefix = [&] {
        QFile progress(save.fileName());
        return progress.open(QIODevice::ReadOnly) ? progress.read(4) : QByteArray{};
    };
    QTRY_COMPARE(durablePrefix(), QByteArray::fromHex("00000002"));
    QTest::keyRelease(window, Qt::Key_C);
    QTest::keyPress(window, Qt::Key_X);
    QTRY_COMPARE_WITH_TIMEOUT(center(window, view), QStringLiteral("0,31,0"), 15000);
    QTest::keyRelease(window, Qt::Key_X);
    QTRY_COMPARE_WITH_TIMEOUT(center(window, view), QStringLiteral("31,0,0"), 15000);
    QTest::keyClick(window, Qt::Key_Escape);
    QTRY_COMPARE(player.phase(), PlayerModel::Paused);
    const auto protectedTicks = player.guestTicks();
#ifdef PINCH64_QT_NATIVE_CPU
    // No guest instruction ran between the refused Pak load and loading
    // the replacement state. A reset on refusal would lose the live block.
    const auto beforeRefusal = currentCpu().toObject().value("reused_retired").toInteger();
    QVERIFY(beforeRefusal > 0);
#endif
    press(progressButton);
    QTRY_VERIFY(visibleFocus(closeProgress));
    press(loadState);
    QTRY_COMPARE(player.stateResult(), PlayerModel::ProtectProgress);
    QCOMPARE(player.guestTicks(), protectedTicks);
    QCOMPARE(durablePrefix(), QByteArray::fromHex("00000002"));
    press(closeProgress);
#ifdef PINCH64_QT_NATIVE_CPU
    // A paused report alone would still show the previous step's counters.
    press(resume);
    QTRY_COMPARE(player.phase(), PlayerModel::Playing);
    QTRY_VERIFY(view->hasActiveFocus());
    QTRY_VERIFY(player.guestTicks() > protectedTicks);
    QTest::keyClick(window, Qt::Key_Escape);
    QTRY_COMPARE(player.phase(), PlayerModel::Paused);
    QVERIFY(currentCpu().toObject().value("reused_retired").toInteger() > beforeRefusal);
    QCOMPARE(durablePrefix(), QByteArray::fromHex("00000002"));
#endif
    press(returnButton);
    QTRY_COMPARE(player.phase(), PlayerModel::Home);
    QVERIFY(save.open(QIODevice::ReadOnly));
    committed[3] = 2; // expansion boot and the B press advanced the same cartridge save
    QCOMPARE(save.readAll(), committed);
    save.close();
    QCOMPARE(readPak(), expectedPak);

    player.openGame(fixture);
    QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Playing, 15000);
    expectedPak[0x7fe0] = 3;
    QTRY_COMPARE(readPak(), expectedPak);
    QTest::keyClick(window, Qt::Key_Escape);
    QTRY_COMPARE(player.phase(), PlayerModel::Paused);
    player.changePak(0, PlayerModel::AutoPak, 0);
    QCOMPARE(player.pending(), PlayerModel::None);
    QCOMPARE(player.installedPaks(), configured);
    const auto beforeConflict = player.guestTicks();
    press(progressButton);
    QTRY_VERIFY(visibleFocus(closeProgress));
    press(captureState);
    QTRY_COMPARE(player.stateResult(), PlayerModel::Captured);
    press(closeProgress);

    auto *paks = item(window, "paksButton");
    press(paks);
    auto *closePaks = item(window, "closePakDialog");
    QTRY_VERIFY(closePaks && visibleFocus(closePaks));
    // The fixture writes only to card 1. Card 2 remains blank, and port 3 uses Rumble Pak.
    auto *unknownSpace = visualItem(window->contentItem(), QStringLiteral("cardSpace1"));
    auto *blankSpace = visualItem(window->contentItem(), QStringLiteral("cardSpace2"));
    auto *rumbleSpace = visualItem(window->contentItem(), QStringLiteral("cardSpace3"));
    QVERIFY(unknownSpace && unknownSpace->isVisible());
    QVERIFY(blankSpace && blankSpace->isVisible());
    QVERIFY(rumbleSpace && !rumbleSpace->isVisible());
    const auto unknownText = unknownSpace->property("text").toString();
    QVERIFY(unknownText.startsWith(QStringLiteral("Card space unknown.")));
    QVERIFY(unknownText.contains(QStringLiteral("Copy saves")));
    QVERIFY(blankSpace->property("text").toString().startsWith(QStringLiteral("Blank card.")));
    for (auto *label : {unknownSpace, blankSpace}) {
        const auto *accessible = QAccessible::queryAccessibleInterface(label);
        QVERIFY(accessible);
        QCOMPARE(accessible->role(), QAccessible::Paragraph);
        QCOMPARE(accessible->text(QAccessible::Name), label->property("text").toString());
    }
    auto *note = visualItem(window->contentItem(), QStringLiteral("cardNote4"));
    auto *nextNote = visualItem(window->contentItem(), QStringLiteral("nextNote4"));
    QVERIFY(note && note->isVisible() && nextNote && nextNote->isVisible());
    const auto first = QStringLiteral("Note 1 of 2 · PAK.A · Game NPQE · Blocks: 1");
    QCOMPARE(note->property("text").toString(), first);
    player.controllerCommand(PlayerModel::PreviousControl);
    QTRY_COMPARE(window->activeFocusItem()->objectName(), QStringLiteral("createPausedCard"));
    QVERIFY(visibleFocus(window->activeFocusItem()));
    player.controllerCommand(PlayerModel::PreviousControl);
    QTRY_COMPARE(window->activeFocusItem()->objectName(), QStringLiteral("removePak4"));
    player.controllerCommand(PlayerModel::PreviousControl);
    QTRY_VERIFY(visibleFocus(nextNote));
    player.controllerCommand(PlayerModel::ActivateControl);
    QTRY_COMPARE(note->property("text").toString(), QStringLiteral("Note 2 of 2 · 9 · Game 00000045 · Blocks: 1"));
    QTest::keyClick(window, Qt::Key_Space);
    QTRY_COMPARE(note->property("text").toString(), first);
    QCOMPARE(player.guestTicks(), beforeConflict);
    QVERIFY(sharedFile.open(QIODevice::ReadOnly));
    QCOMPARE(sharedFile.readAll(), shared);
    sharedFile.close();
    closePaks->forceActiveFocus();
    const auto choosePak = [&](int steps, QString name, int expected) {
        for (int i = 0; i < steps; ++i)
            player.controllerCommand(PlayerModel::NextControl);
        QTRY_COMPARE(window->activeFocusItem()->objectName(), name);
        QTRY_VERIFY(visibleFocus(window->activeFocusItem()));
        player.controllerCommand(PlayerModel::ActivateControl);
        QTRY_COMPARE(player.pending(), PlayerModel::None);
        QTRY_COMPARE(player.installedPaks().first(), expected);
        QTRY_VERIFY(visibleFocus(closePaks));
    };
    // The card was clean when paused, but a different writer has replaced it.
    QFile card(profile.filePath(QStringLiteral("paks/controller-1.mpk")));
    const QByteArray foreignCard(32 * 1024, char(0x54));
    QVERIFY(card.open(QIODevice::WriteOnly));
    QCOMPARE(card.write(foreignCard), foreignCard.size());
    card.close();
    choosePak(1, QStringLiteral("removePak1"), PlayerModel::ControllerPak);
    QTRY_VERIFY(player.saveConflict());
    QCOMPARE(player.guestTicks(), beforeConflict);
    QCOMPARE(readPak(), foreignCard);
    press(closePaks);
    QTRY_VERIFY(visibleFocus(paks));
    // Recover the live version while the profile still holds the foreign one.
    auto *copyButton = item(window, "copySavesButton");
    auto *copyPicker = window->findChild<QObject *>(QStringLiteral("saveCopyPicker"));
    QVERIFY(copyPicker);
    const QString destination = profile.filePath(QStringLiteral("recovery"));
    QVERIFY(QDir().mkpath(destination));
    QVERIFY(copyPicker->setProperty("currentFolder", QUrl::fromLocalFile(profile.path())));
    // As with the game picker, let XCB activate the separate picker
    // window before closing it or its late activation can steal focus.
    press(copyButton);
    QTRY_VERIFY(pickerReady(window, copyPicker));
    QVERIFY(QMetaObject::invokeMethod(copyPicker, "reject"));
    QTRY_VERIFY(!copyPicker->property("visible").toBool());
    if (QGuiApplication::platformName() == QStringLiteral("offscreen"))
        window->requestActivate();
    QTRY_VERIFY(visibleFocus(copyButton));
    QVERIFY(QDir(destination).isEmpty());
    press(copyButton);
    QTRY_VERIFY(pickerReady(window, copyPicker));
    QVERIFY(copyPicker->setProperty("selectedFolder", QUrl::fromLocalFile(destination)));
    QVERIFY(QMetaObject::invokeMethod(copyPicker, "accept"));
    if (QGuiApplication::platformName() == QStringLiteral("offscreen"))
        window->requestActivate();
    QTRY_VERIFY(visibleFocus(copyButton));
    QTRY_VERIFY(player.copyFeedback().contains(QStringLiteral("Pinch64-copy-1")));
    const QDir copyDir(QDir(destination).filePath(QStringLiteral("Pinch64-copy-1")));
    const auto saveName = QString::fromLatin1(digest) + QStringLiteral(".sav");
    committed[3] = 3; // This boot advanced the cartridge save once more.
    const auto verifyCopy = [&](const QString &name, const QByteArray &bytes) {
        QFile recovered(copyDir.filePath(name));
        QVERIFY(recovered.open(QIODevice::ReadOnly));
        QCOMPARE(recovered.readAll(), bytes);
    };
    const auto card1 = QStringLiteral("controller-1.mpk");
    const auto card2 = QStringLiteral("controller-2.mpk");
    const auto card4 = QStringLiteral("controller-4.mpk");
    const QByteArray blank(32 * 1024, '\0');
    verifyCopy(saveName, committed);
    verifyCopy(card1, expectedPak);
    verifyCopy(card2, blank);
    verifyCopy(card4, shared);
    QFile receipt(copyDir.filePath(QStringLiteral("complete.sha256")));
    QVERIFY(receipt.open(QIODevice::ReadOnly));
    QCOMPARE(receipt.readAll(), QByteArray("Pinch64 copy 2\n") + receiptEntry(committed, saveName)
        + receiptEntry(expectedPak, card1) + receiptEntry(blank, card2) + receiptEntry(shared, card4) + "end\n");
    QVERIFY(!copyDir.exists(QStringLiteral("complete")));
    QVERIFY(player.saveConflict());
    QCOMPARE(readPak(), foreignCard);
    QCOMPARE(player.guestTicks(), beforeConflict);
    QVERIFY(QFile::rename(card.fileName(), profile.filePath(QStringLiteral("external.mpk"))));
    press(resume);
    QTRY_VERIFY(view->hasActiveFocus());
    QTRY_VERIFY(!player.saveBlocked());
    QVERIFY(player.copyFeedback().isEmpty());
    QTRY_COMPARE(readPak(), expectedPak);
    QTest::keyClick(window, Qt::Key_Escape);
    QTRY_COMPARE(player.phase(), PlayerModel::Paused);
    const auto beforeRemoval = player.guestTicks();
    press(paks);
    QTRY_VERIFY(visibleFocus(closePaks));
    choosePak(1, QStringLiteral("removePak1"), PlayerModel::NoPak);
    QTRY_VERIFY(!unknownSpace->isVisible());
    QCOMPARE(player.guestTicks(), beforeRemoval);
    QCOMPARE(readPak(), expectedPak);
    press(closePaks);
    QTRY_VERIFY(visibleFocus(paks));
    press(progressButton);
    QTRY_VERIFY(visibleFocus(closeProgress));
    press(loadState);
    QTRY_COMPARE(player.stateResult(), PlayerModel::DifferentPaks);
    QCOMPARE(player.guestTicks(), beforeRemoval);
    press(closeProgress);
    press(resume);
    QTRY_VERIFY(view->hasActiveFocus());
    QTRY_VERIFY(player.guestTicks() > beforeRemoval);
    QTest::keyClick(window, Qt::Key_Escape);
    QTRY_COMPARE(player.phase(), PlayerModel::Paused);
    press(paks);
    QTRY_VERIFY(visibleFocus(closePaks));
    choosePak(3, QStringLiteral("insertRumblePak1"), PlayerModel::RumblePak);
    QCOMPARE(player.requestedPaks(), configured);
    choosePak(1, QStringLiteral("removePak1"), PlayerModel::NoPak);
    // Same bytes, different profile card identity. Refuse loading onto it.
    QFile thirdCard(profile.filePath(QStringLiteral("paks/controller-3.mpk")));
    QVERIFY(thirdCard.open(QIODevice::WriteOnly | QIODevice::NewOnly));
    QCOMPARE(thirdCard.write(expectedPak), expectedPak.size());
    thirdCard.close();
    choosePak(2, QStringLiteral("insertCard3Port1"), PlayerModel::ControllerPak);
    QCOMPARE(player.cards(), QList<int>({3, 2, 0, 4}));
    QTRY_VERIFY(unknownSpace->isVisible());
    QCOMPARE(unknownSpace->property("text").toString(), unknownText);
    const auto beforeWrongCard = player.guestTicks();
    QVERIFY(player.stateResult() != PlayerModel::DifferentPaks);
    press(closePaks);
    press(progressButton);
    QTRY_VERIFY(visibleFocus(closeProgress));
    press(loadState);
    QTRY_COMPARE(player.stateResult(), PlayerModel::DifferentPaks);
    QCOMPARE(player.guestTicks(), beforeWrongCard);
    press(closeProgress);
    press(paks);
    QTRY_VERIFY(visibleFocus(closePaks));
    choosePak(1, QStringLiteral("removePak1"), PlayerModel::NoPak);
    choosePak(1, QStringLiteral("insertCard1Port1"), PlayerModel::ControllerPak);
    QCOMPARE(player.cards(), QList<int>({1, 2, 0, 4}));
    QCOMPARE(readPak(), expectedPak);
    press(closePaks);
    QTRY_VERIFY(visibleFocus(paks));
    press(progressButton);
    QTRY_VERIFY(visibleFocus(closeProgress));
    press(loadState);
    QTRY_COMPARE(player.stateResult(), PlayerModel::Loaded);
    QCOMPARE(player.guestTicks(), beforeConflict);
    press(closeProgress);
    press(returnButton);
    QTRY_COMPARE(player.phase(), PlayerModel::Home);
    QTRY_VERIFY(visibleFocus(open));

    QVERIFY(pakChoice->isVisible() && pakChoice->isEnabled());
    pakChoice->forceActiveFocus(Qt::TabFocusReason);
    QTest::keyClick(window, Qt::Key_Down);
    QTRY_COMPARE(player.requestedPaks().first(), PlayerModel::RumblePak);
    player.openGame(fixture);
    QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Playing, 15000);
    QCOMPARE(player.installedPaks().first(), PlayerModel::RumblePak);
    QTRY_VERIFY(view->hasActiveFocus());
    QTest::keyClick(window, Qt::Key_Escape);
    QTRY_COMPARE(player.phase(), PlayerModel::Paused);
    press(returnButton);
    QTRY_COMPARE(player.phase(), PlayerModel::Home);
    QTRY_VERIFY(visibleFocus(open));
    QCOMPARE(readPak(), expectedPak);

    auto *fourth = item(window, "controllerPresence4");
    QVERIFY(fourth && fourth->isEnabled());
    fourth->forceActiveFocus(Qt::TabFocusReason);
    QTest::keyClick(window, Qt::Key_Down);
    QTRY_COMPARE(player.presence().last(), PlayerModel::Empty);
    auto *accessory = item(window, "controllerPakChoice4");
    QVERIFY(accessory && !accessory->isEnabled());
    QCOMPARE(player.requestedPaks().last(), PlayerModel::ControllerPak);
    QFile damaged(profile.filePath(QStringLiteral("ports-%1.bin").arg(QString::fromLatin1(digest))));
    QVERIFY(damaged.open(QIODevice::WriteOnly | QIODevice::Truncate));
    QCOMPARE(damaged.write("future"), 6);
    damaged.close();
    // Port 2 would inherit a writable card, while port 4 is disabled.
    player.openGame(fixture);
    QTRY_COMPARE(player.pending(), PlayerModel::None);
    QCOMPARE(player.phase(), PlayerModel::Home);
    QVERIFY(!player.problem().isEmpty());
    auto *secondPak = item(window, "controllerPakChoice2");
    QVERIFY(secondPak && secondPak->isEnabled());
    secondPak->forceActiveFocus(Qt::TabFocusReason);
    QTest::keyClick(window, Qt::Key_Up);
    QTRY_COMPARE(player.requestedPaks().at(1), PlayerModel::NoPak);
    player.openGame(fixture);
    QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Playing, 15000);
    QCOMPARE(player.installedPaks().at(1), PlayerModel::NoPak);
    QCOMPARE(player.installedPaks().last(), PlayerModel::NoPak);
    QTest::keyClick(window, Qt::Key_Escape);
    QTRY_COMPARE(player.phase(), PlayerModel::Paused);
    window->resize(420, 400);
    press(controllers);
    QTRY_VERIFY(visibleFocus(closeControllers));
    QCOMPARE(player.gamePorts().first(), 4);
    QCOMPARE(player.gamePaks().first(), 5);
    QVERIFY(!player.saveGamePort(0, PlayerModel::ControllerPak, true).isEmpty());
    QTRY_VERIFY(controllerFeedback->isVisible() && feedbackInView());
    QVERIFY(!player.saveGamePort(0, PlayerModel::Empty).isEmpty());
    QVERIFY(damaged.open(QIODevice::ReadOnly));
    QCOMPARE(damaged.readAll(), QByteArray("future"));
    damaged.close();
    player.controllerCommand(PlayerModel::ActivateControl);
    QTRY_VERIFY(visibleFocus(controllers));
    window->resize(640, 440);
    press(returnButton);
    QTRY_COMPARE(player.phase(), PlayerModel::Home);
    QTRY_VERIFY(visibleFocus(open));
    fourth->forceActiveFocus(Qt::TabFocusReason);
    QTest::keyClick(window, Qt::Key_Up);
    QTRY_VERIFY(accessory->isEnabled());
    QTRY_COMPARE(accessory->property("currentValue").toInt(), int(PlayerModel::ControllerPak));

    // Port 4 can inherit its profile card again for the close-during-open case.
    QVERIFY(damaged.remove());
    player.openGame(fixture);
    // Close immediately after requesting a real open. The normal close
    // handler must wait for open and any necessary save-aware return.
    window->close();
    QTRY_VERIFY_WITH_TIMEOUT(!window->isVisible(), 15000);
    QCOMPARE(player.phase(), PlayerModel::Home);
    QCOMPARE(player.pending(), PlayerModel::None);
}

void Workflow::openPausedAndCopySaves()
{
    if (QQuickStyle::name() != QStringLiteral("Basic"))
        QQuickStyle::setStyle(QStringLiteral("Basic"));
    QTemporaryDir profile;
    QTemporaryDir recovery;
    QVERIFY(profile.isValid() && recovery.isValid());
    qputenv("SDL_AUDIO_DRIVER", "disk");
    qputenv("SDL_AUDIO_DISK_OUTPUT_FILE", QFile::encodeName(profile.filePath(QStringLiteral("playback.raw"))));

    const auto fixture = QUrl::fromLocalFile(QString::fromLocal8Bit(qgetenv("PINCH64_QT_FIXTURE")));
    const auto archive = QUrl::fromLocalFile(QString::fromLocal8Bit(qgetenv("PINCH64_QT_ZIP_FIXTURE")));
    const auto readBytes = [](const QString &path) {
        QFile file(path);
        return file.open(QIODevice::ReadOnly) ? file.readAll() : QByteArray{};
    };
    const auto rom = readBytes(fixture.toLocalFile());
    QVERIFY(!rom.isEmpty());
    const auto digest = QCryptographicHash::hash(rom, QCryptographicHash::Sha256).toHex();
    const auto saveName = QString::fromLatin1(digest) + QStringLiteral(".sav");
    const QDir saves(profile.filePath(QStringLiteral("saves")));
    QVERIFY(QDir().mkpath(saves.path()));
    const auto savePath = saves.filePath(saveName);
    QByteArray original(32 * 1024, char(0x5a));
    original.replace(0, 4, QByteArray::fromHex("0000002a"));
    QFile save(savePath);
    QVERIFY(save.open(QIODevice::WriteOnly | QIODevice::NewOnly));
    QCOMPARE(save.write(original), original.size());
    save.close();

    const auto card1Name = QStringLiteral("controller-1.mpk");
    const auto card2Name = QStringLiteral("controller-2.mpk");
    const QDir paks(profile.filePath(QStringLiteral("paks")));
    QVERIFY(QDir().mkpath(paks.path()));
    const auto card1Path = paks.filePath(card1Name);
    const auto card2Path = paks.filePath(card2Name);
    QByteArray card1(32 * 1024, '\0');
    card1[0x7fe0] = 0x15;
    QFile firstCard(card1Path);
    QVERIFY(firstCard.open(QIODevice::WriteOnly | QIODevice::NewOnly));
    QCOMPARE(firstCard.write(card1), card1.size());
    firstCard.close();

    QByteArray card2(32 * 1024, '\0');
    card2[0x500] = 0x35;
    card2[0x7fe0] = 0x2a;
    QFile source(recovery.filePath(QStringLiteral("backup.mpk")));
    QVERIFY(source.open(QIODevice::WriteOnly | QIODevice::NewOnly));
    QCOMPARE(source.write(card2), card2.size());
    source.close();

    PlayerModel player(profile.path(), {});
    QVERIFY(player.ready());
    const auto imported = player.importCard(QUrl::fromLocalFile(source.fileName()));
    QVERIFY2(imported.startsWith(QStringLiteral("Copied to card 2.")), qPrintable(imported));
    QCOMPARE(readBytes(card2Path), card2);
    player.setRequestedPak(0, PlayerModel::ControllerPak);
    player.saveSetup();
    QVERIFY(player.clearControllerOverrides());
    QQmlApplicationEngine engine;
    engine.setInitialProperties({{QStringLiteral("player"), QVariant::fromValue(&player)}});
    engine.loadFromModule(QStringLiteral("Pinch64.Player"), QStringLiteral("Main"));
    QCOMPARE(engine.rootObjects().size(), 1);
    auto *window = qobject_cast<QQuickWindow *>(engine.rootObjects().constFirst());
    QVERIFY(window);
    QVERIFY(QTest::qWaitForWindowExposed(window));
    window->requestActivate();
    QVERIFY(QTest::qWaitForWindowActive(window));

    auto *openPaused = item(window, "openPausedButton");
    auto *picker = window->findChild<QObject *>(QStringLiteral("gamePicker"));
    auto *games = item(window, "archiveGames");
    auto *copyButton = item(window, "copySavesButton");
    auto *copyPicker = window->findChild<QObject *>(QStringLiteral("saveCopyPicker"));
    auto *resume = item(window, "resumeButton");
    auto *view = item(window, "gameView");
    auto *paksButton = item(window, "paksButton");
    auto *closePaks = item(window, "closePakDialog");
    auto *pakFeedback = item(window, "pakFeedback");
    QVERIFY(openPaused && picker && games && copyButton && copyPicker && resume && view
        && paksButton && closePaks && pakFeedback);

    QSignalSpy phaseChanges(&player, &PlayerModel::phaseChanged);
    press(item(window, "gameSetupButton"));
    QTRY_VERIFY(openPaused->isVisible());
    retrySetupOpen(window, openPaused, archive);
    QTRY_COMPARE(player.pending(), PlayerModel::Choosing);
    QTRY_VERIFY(games->hasActiveFocus());
    QCOMPARE(player.archiveGames(), (QStringList{QStringLiteral("alternate.z64"), QStringLiteral("fill-input.z64")}));
    QTest::keyClick(window, Qt::Key_Down);
    QTest::keyClick(window, Qt::Key_Down);
    QTRY_COMPARE(games->property("currentIndex").toInt(), 1);
    press(item(window, "openArchiveGame"));
    QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Paused, 15000);
    QTRY_COMPARE(player.pending(), PlayerModel::None);
    QCOMPARE(player.gameName(), QStringLiteral("fill-input.z64"));
    QTRY_VERIFY(visibleFocus(resume));
    QCOMPARE(player.guestTicks(), qulonglong(0));
    QCOMPARE(player.fields(), qulonglong(0));
    QCOMPARE(readBytes(savePath), original);
    QCOMPARE(player.cards(), (QList<int>{1, 0, 0, 0}));

    press(paksButton);
    QTRY_VERIFY(visibleFocus(closePaks));
    auto *create = item(window, "createPausedCard");
    QVERIFY(create && create->isVisible() && create->isEnabled());
    QTest::keyClick(window, Qt::Key_Backtab);
    QTRY_VERIFY(visibleFocus(create));
    QTest::keyClick(window, Qt::Key_Space);
    QTRY_VERIFY(visibleFocus(closePaks));
    QTRY_VERIFY(pakFeedback->property("text").toString().startsWith(QStringLiteral("Created card 3.")));
    const auto thirdPath = paks.filePath(QStringLiteral("controller-3.mpk"));
    const auto third = readBytes(thirdPath);
    QCOMPARE(third.size(), 32 * 1024);
    QCOMPARE(third.mid(0x20, 32), third.mid(0xc0, 32));
    QVERIFY(third.at(0x39) & 1);
    QCOMPARE(player.guestTicks(), qulonglong(0));
    QCOMPARE(player.cards(), (QList<int>{1, 0, 0, 0}));
    QCOMPARE(readBytes(card1Path), card1);
    QCOMPARE(readBytes(card2Path), card2);
    press(visualItem(window->contentItem(), QStringLiteral("removePak1")));
    QTRY_COMPARE(player.installedPaks().first(), PlayerModel::NoPak);
    QTRY_VERIFY(pakFeedback->isVisible()
        && pakFeedback->property("text").toString().contains(QStringLiteral("before starting")));
    QCOMPARE(player.guestTicks(), qulonglong(0));
    press(visualItem(window->contentItem(), QStringLiteral("insertCard2Port1")));
    QTRY_COMPARE(player.cards(), (QList<int>{2, 0, 0, 0}));
    QCOMPARE(player.installedPaks().first(), PlayerModel::ControllerPak);
    QCOMPARE(player.guestTicks(), qulonglong(0));
    auto *remember = visualItem(window->contentItem(), QStringLiteral("rememberCardPort1"));
    QVERIFY(remember && remember->isVisible() && remember->isEnabled());
    QVERIFY(player.saveGamePort(1, PlayerModel::Connected).isEmpty());
    QVERIFY(player.saveGamePort(1, PlayerModel::ControllerPak, true).isEmpty());
    press(remember);
    QTRY_COMPARE(player.gamePaks().first(), 7);
    QTRY_VERIFY(!remember->isEnabled());
    QTRY_VERIFY(pakFeedback->isVisible()
        && pakFeedback->property("text").toString().contains(QStringLiteral("controllers 1 and 2")));
    press(closePaks);
    QTRY_VERIFY(visibleFocus(paksButton));
    press(paksButton);
    QTRY_VERIFY(visibleFocus(closePaks));
    QTRY_VERIFY(pakFeedback->isVisible()
        && pakFeedback->property("text").toString().contains(QStringLiteral("controllers 1 and 2")));
    QVERIFY(player.saveGamePort(1, UseProfile, true).isEmpty());
    QVERIFY(player.saveGamePort(1, UseProfile).isEmpty());
    QCOMPARE(player.guestTicks(), qulonglong(0));
    press(closePaks);
    QTRY_VERIFY(visibleFocus(paksButton));

    press(copyButton);
    QTRY_VERIFY(pickerReady(window, copyPicker));
    QVERIFY(copyPicker->setProperty("selectedFolder", QUrl::fromLocalFile(recovery.path())));
    QVERIFY(QMetaObject::invokeMethod(copyPicker, "accept"));
    pickerClosed(window, copyPicker);
    QTRY_VERIFY(player.copyFeedback().contains(QStringLiteral("Pinch64-copy-1")));
    QTRY_VERIFY(visibleFocus(copyButton));
    QCOMPARE(player.pending(), PlayerModel::None);
    QCOMPARE(player.phase(), PlayerModel::Paused);
    QCOMPARE(phaseChanges.count(), 1);
    QCOMPARE(player.guestTicks(), qulonglong(0));
    QCOMPARE(player.fields(), qulonglong(0));
    QCOMPARE(readBytes(savePath), original);
    const QDir copy(recovery.filePath(QStringLiteral("Pinch64-copy-1")));
    QCOMPARE(readBytes(copy.filePath(saveName)), original);
    QCOMPARE(readBytes(copy.filePath(card2Name)), card2);
    QCOMPARE(readBytes(copy.filePath(QStringLiteral("complete.sha256"))),
        QByteArray("Pinch64 copy 2\n") + receiptEntry(original, saveName) + receiptEntry(card2, card2Name) + "end\n");

    // Export for other emulators writes their layouts in a new folder. SRAM
    // words are byte-reversed there; Project64 keeps a card per controller.
    QByteArray reversed = original;
    for (qsizetype i = 0; i + 4 <= reversed.size(); i += 4)
        std::reverse(reversed.begin() + i, reversed.begin() + i + 4);
    for (const auto &[name, folder] : {std::pair{"exportProject64Button", "Pinch64-for-Project64-1"},
                                        std::pair{"exportRetroArchButton", "Pinch64-for-RetroArch-1"}}) {
        auto *exportButton = item(window, name);
        QVERIFY(exportButton && exportButton->isVisible());
        press(exportButton);
        QTRY_VERIFY(pickerReady(window, copyPicker));
        QVERIFY(copyPicker->setProperty("selectedFolder", QUrl::fromLocalFile(recovery.path())));
        QVERIFY(QMetaObject::invokeMethod(copyPicker, "accept"));
        pickerClosed(window, copyPicker);
        QTRY_VERIFY2(player.copyFeedback().contains(QLatin1String(folder)), qPrintable(player.copyFeedback()));
        QTRY_VERIFY(visibleFocus(exportButton));
    }
    const QDir pj64(recovery.filePath(QStringLiteral("Pinch64-for-Project64-1")));
    const auto pj64Files = pj64.entryList(QDir::Files, QDir::Name);
    QCOMPARE(pj64Files.size(), 2);
    for (const auto &file : pj64Files) {
        if (file.endsWith(QStringLiteral("_Cont_1.mpk")))
            QCOMPARE(readBytes(pj64.filePath(file)), card2);
        else
            QVERIFY2(file.endsWith(QStringLiteral(".sra")) && readBytes(pj64.filePath(file)) == reversed, qPrintable(file));
    }
    const QDir retroArch(recovery.filePath(QStringLiteral("Pinch64-for-RetroArch-1")));
    const auto srm = retroArch.entryList(QDir::Files);
    QCOMPARE(srm.size(), 1);
    const auto srmBytes = readBytes(retroArch.filePath(srm.first()));
    QCOMPARE(srmBytes.size(), 0x48800);
    QCOMPARE(srmBytes.mid(0x800, 32 * 1024), card2);
    QCOMPARE(srmBytes.mid(0x20800, 32 * 1024), reversed);
    QCOMPARE(readBytes(savePath), original);
    QCOMPARE(player.guestTicks(), qulonglong(0));

    press(resume);
    QTRY_COMPARE(player.phase(), PlayerModel::Playing);
    QTRY_VERIFY(view->hasActiveFocus());
    QTRY_VERIFY_WITH_TIMEOUT(player.fields() > 0, 15000);
    QVERIFY(player.guestTicks() > 0);
    auto advanced = original;
    advanced[3] = 0x2b; // The authored guest increments the first SRAM word at boot.
    QTRY_COMPARE_WITH_TIMEOUT(readBytes(savePath), advanced, 15000);
    auto advancedCard = card2;
    advancedCard[0x7fe0] = 0x2b; // The guest increments the installed card's startup counter.
    QTRY_COMPARE_WITH_TIMEOUT(readBytes(card2Path), advancedCard, 15000);
    QCOMPARE(readBytes(card1Path), card1);
    QCOMPARE(readBytes(source.fileName()), card2);
    QTest::keyClick(window, Qt::Key_Escape);
    QTRY_COMPARE(player.phase(), PlayerModel::Paused);
    press(item(window, "returnButton"));
    QTRY_COMPARE(player.phase(), PlayerModel::Home);

    QVERIFY(player.clearControllerOverrides());

    // Dismissing a paused picker must allow the next ordinary open to play.
    cancelSetupPicker(window, picker, openPaused);
    QCOMPARE(player.phase(), PlayerModel::Home);
    QCOMPARE(player.pending(), PlayerModel::None);

    // A new request from outside the picker has no setup button to return to.
    auto *open = item(window, "openGameButton");
    QVERIFY(open);
    player.openGame(archive);
    QTRY_VERIFY(games->hasActiveFocus());
    QTest::keyClick(window, Qt::Key_Escape);
    QTRY_VERIFY(visibleFocus(open));

    QVERIFY(picker->setProperty("selectedFile", fixture));
    press(open);
    QTRY_VERIFY(pickerReady(window, picker));
    QVERIFY(QMetaObject::invokeMethod(picker, "accept"));
    pickerClosed(window, picker);
    QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Playing, 15000);
    QTRY_VERIFY_WITH_TIMEOUT(player.fields() > 0, 15000);
    // The raw image shares the ZIP member's choice from the first guest write.
    QCOMPARE(player.cards(), (QList<int>{2, 0, 0, 0}));
    advancedCard[0x7fe0] = 0x2c;
    QTRY_COMPARE_WITH_TIMEOUT(readBytes(card2Path), advancedCard, 15000);
    QCOMPARE(readBytes(card1Path), card1);
    QCOMPARE(readBytes(source.fileName()), card2);
}

void Workflow::restartGame()
{
    if (QQuickStyle::name() != QStringLiteral("Basic"))
        QQuickStyle::setStyle(QStringLiteral("Basic"));
    QTemporaryDir profile;
    QVERIFY(profile.isValid());
    qputenv("SDL_AUDIO_DRIVER", "disk");
    qputenv("SDL_AUDIO_DISK_OUTPUT_FILE", QFile::encodeName(profile.filePath(QStringLiteral("playback.raw"))));

    const auto fixture = QString::fromLocal8Bit(qgetenv("PINCH64_QT_FIXTURE"));
    const auto source = profile.filePath(QStringLiteral("fill-input.z64"));
    QVERIFY(QFile::copy(fixture, source));
    QFile cartridge(source);
    QVERIFY(cartridge.open(QIODevice::ReadOnly));
    const auto digest = QCryptographicHash::hash(cartridge.readAll(), QCryptographicHash::Sha256).toHex();
    cartridge.close();

    const QDir saves(profile.filePath(QStringLiteral("saves")));
    QVERIFY(QDir().mkpath(saves.path()));
    const auto savePath = saves.filePath(QString::fromLatin1(digest) + QStringLiteral(".sav"));
    const auto readSave = [&] {
        QFile save(savePath);
        return save.open(QIODevice::ReadOnly) ? save.readAll() : QByteArray{};
    };
    QByteArray expectedSave(32 * 1024, char(0x5a));
    expectedSave.replace(0, 4, QByteArray::fromHex("00000029"));
    QFile save(savePath);
    QVERIFY(save.open(QIODevice::WriteOnly));
    QCOMPARE(save.write(expectedSave), expectedSave.size());
    save.close();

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

    auto *picker = window->findChild<QObject *>(QStringLiteral("gamePicker"));
    QVERIFY(picker && picker->setProperty("selectedFile", QUrl::fromLocalFile(source)));
    press(item(window, "openGameButton"));
    QTRY_VERIFY(pickerReady(window, picker));
    QVERIFY(QMetaObject::invokeMethod(picker, "accept"));
    if (QGuiApplication::platformName() == QStringLiteral("offscreen"))
        window->requestActivate();
    QTRY_COMPARE(QGuiApplication::focusWindow(), window);
    QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Playing, 15000);
    auto *view = item(window, "gameView");
    QTRY_VERIFY(view && view->hasActiveFocus());
    expectedSave[3] = 0x2a; // The authored guest increments the first SRAM word at boot.
    QTRY_COMPARE_WITH_TIMEOUT(readSave(), expectedSave, 15000);
    // Allow a complete worker window (one guest second at 93.75 MHz).
    QTRY_VERIFY_WITH_TIMEOUT(player.guestTicks() >= 100000000, 30000);
    QTest::keyClick(window, Qt::Key_Escape);
    QTRY_COMPARE(player.phase(), PlayerModel::Paused);
    const auto sessionDiagnostic = [&] {
        const auto report = QJsonDocument::fromJson(player.diagnosticReport(window).toUtf8()).object();
        return report.value("session").toObject();
    };
    const auto guestTicks = [](const QJsonObject &session) {
        return session.value("worker_pacing").toObject().value("guest_ticks");
    };
    const auto pausedSession = sessionDiagnostic();
    const auto pausedCpu = pausedSession.value("native_cpu");
    verifyNativeCpu(pausedCpu, true);
    const auto measured = pausedSession.value("worker_window").toObject();
    const auto firstRun = pausedSession.value("worker_run").toObject();
    const auto totals = pausedSession.value("worker_pacing").toObject();
    QCOMPARE(firstRun.value("requests"), totals.value("requests"));
    QCOMPARE(firstRun.value("late_requests"), totals.value("late_requests"));
    QCOMPARE(firstRun.value("max_late_ns"), totals.value("max_late_ns"));
    QVERIFY(firstRun.value("max_work_ns").toInteger() > 0);
    QVERIFY(firstRun.value("max_work_ns").toInteger() <= totals.value("work_ns").toInteger());
    const auto late = firstRun.value("late_requests").toInteger();
    const auto peak = firstRun.value("max_late_request").toInteger(-1);
    QVERIFY(peak >= 0 && peak <= totals.value("requests").toInteger());
    QCOMPARE(peak > 0, late > 0);
    const auto consecutive = firstRun.value("consecutive_late").toInteger(-1);
    QVERIFY(consecutive >= 0 && consecutive <= firstRun.value("longest_late_burst").toInteger());
    for (const auto *key : {"late_bursts", "longest_late_burst"}) {
        const auto count = firstRun.value(QLatin1StringView(key)).toInteger(-1);
        QVERIFY(count >= 0 && count <= late);
        QCOMPARE(count > 0, late > 0);
    }
    auto bound = firstRun.value("requests").toInteger();
    for (const auto *key : {"work_over_period", "work_over_two_periods", "work_over_four_periods"}) {
        const auto count = firstRun.value(QLatin1StringView(key)).toInteger(-1);
        QVERIFY(count >= 0 && count <= bound);
        bound = count;
    }
    QVERIFY(measured.value("guest_ns").toInteger() >= 1000000000);
    QVERIFY(measured.value("work_ns").toInteger() > 0);
    QVERIFY(measured.value("sustained_over_budget").isBool());
    // Native rendering is fixed. The limit follows the pressure signal.
    const auto quality = pausedSession.value("picture_quality").toObject();
    QCOMPARE(quality.value("mode").toString(), QStringLiteral("fixed"));
    QCOMPARE(quality.value("scale").toInteger(), 1);
    QCOMPARE(quality.value("reason").toString(), QStringLiteral("only_qualified_setting"));
    if (measured.value("sustained_over_budget").toBool())
        QCOMPARE(quality.value("limit").toString(), QStringLiteral("no_picture_setting_helps"));
    else
        QVERIFY(quality.value("limit").isNull());
    QCOMPARE(player.speedLimited(), measured.value("sustained_over_budget").toBool());
    QVERIFY(item(window, "pictureQuality")->property("text").toString().startsWith(QStringLiteral("Picture: native")));
    const auto pausedTicks = player.guestTicks();
    QVERIFY(pausedTicks > 0);
    QCOMPARE(guestTicks(pausedSession).toInteger(-1), qint64(pausedTicks));

    auto *progress = item(window, "progressButton");
    auto *close = item(window, "closeProgressButton");
    auto *restart = item(window, "restartGameButton");
    auto *cancel = item(window, "cancelProgressButton");
    auto *confirm = item(window, "confirmProgressButton");
    QVERIFY(progress && close && restart && cancel && confirm);
    press(progress);
    QTRY_VERIFY(visibleFocus(close));
    press(item(window, "captureStateButton"));
    QTRY_COMPARE(player.stateResult(), PlayerModel::Captured);

    press(restart);
    QTRY_VERIFY(visibleFocus(cancel));
    QTest::keyClick(window, Qt::Key_Space);
    QTRY_VERIFY(visibleFocus(restart));
    QCOMPARE(player.phase(), PlayerModel::Paused);
    QCOMPARE(player.pending(), PlayerModel::None);
    QCOMPARE(player.guestTicks(), pausedTicks);
    QCOMPARE(readSave(), expectedSave);
    QCOMPARE(sessionDiagnostic().value("worker_run").toObject(), firstRun);
    QVERIFY(player.hasState());
    QCOMPARE(sessionDiagnostic().value("native_cpu"), pausedCpu);

    // A single poll can deliver all three commands before the warning renders.
    player.controllerCommand(PlayerModel::ActivateControl);
    player.controllerCommand(PlayerModel::NextControl);
    player.controllerCommand(PlayerModel::ActivateControl);
    QTRY_VERIFY(visibleFocus(restart));
    QCOMPARE(player.guestTicks(), pausedTicks);
    QCOMPARE(player.stateResult(), PlayerModel::Captured);

    QVERIFY(QFile::remove(source));
    press(restart);
    QTRY_VERIFY(visibleFocus(cancel));
    // A second click can land directly on the newly displayed confirmation.
    QVERIFY(!confirm->isEnabled());
    const auto point = confirm->mapToScene(confirm->boundingRect().center()).toPoint();
    QTest::mouseClick(window, Qt::LeftButton, Qt::NoModifier, point);
    QTRY_VERIFY(confirm->isEnabled());
    QCOMPARE(player.stateResult(), PlayerModel::Captured);
    QCOMPARE(player.guestTicks(), pausedTicks);
    press(confirm);
    QTRY_COMPARE_WITH_TIMEOUT(player.stateResult(), PlayerModel::Restarted, 15000);
    QTRY_VERIFY(visibleFocus(close));
    QCOMPARE(player.phase(), PlayerModel::Paused);
    QCOMPARE(player.pending(), PlayerModel::None);
    const auto restartedSession = sessionDiagnostic();
    QVERIFY(restartedSession.value("worker_window").isUndefined());
    QVERIFY(!restartedSession.contains("worker_run"));
    QCOMPARE(guestTicks(restartedSession).toInteger(-1), qint64(0));
    verifyNativeCpu(restartedSession.value("native_cpu"), false);
    QCOMPARE(player.guestTicks(), qulonglong(0));
    QCOMPARE(readSave(), expectedSave);
    QVERIFY(player.hasState());
    press(close);
    QTRY_VERIFY(visibleFocus(progress));
    QCOMPARE(player.guestTicks(), qulonglong(0));

    press(item(window, "resumeButton"));
    QTRY_COMPARE(player.phase(), PlayerModel::Playing);
    QTRY_VERIFY(view->hasActiveFocus());
    expectedSave[3] = 0x2b;
    QTRY_COMPARE_WITH_TIMEOUT(readSave(), expectedSave, 15000);
    QTest::keyClick(window, Qt::Key_Escape);
    QTRY_COMPARE(player.phase(), PlayerModel::Paused);
    const auto restartedTicks = player.guestTicks();
    QVERIFY(restartedTicks > 0);
    const auto continuedSession = sessionDiagnostic();
    QCOMPARE(guestTicks(continuedSession).toInteger(-1), qint64(restartedTicks));
    const auto continuedRequests = continuedSession.value("worker_pacing").toObject().value("requests").toInteger();
    QCOMPARE(continuedSession.value("worker_run").toObject().value("requests").toInteger(),
             continuedRequests - totals.value("requests").toInteger());
    const auto restartedCpu = continuedSession.value("native_cpu");
    verifyNativeCpu(restartedCpu, true, true);
    press(progress);
    QTRY_VERIFY(visibleFocus(close));
    press(item(window, "loadStateButton"));
    QTRY_COMPARE(player.stateResult(), PlayerModel::ProtectProgress);
    QCOMPARE(player.guestTicks(), restartedTicks);
    QCOMPARE(readSave(), expectedSave);
    QCOMPARE(sessionDiagnostic().value("native_cpu"), restartedCpu);
}

void Workflow::endDuringCartridgeSave()
{
    if (QQuickStyle::name() != QStringLiteral("Basic"))
        QQuickStyle::setStyle(QStringLiteral("Basic"));
    QTemporaryDir profile;
    QVERIFY(profile.isValid());
    qputenv("SDL_AUDIO_DRIVER", "disk");
    qputenv("SDL_AUDIO_DISK_OUTPUT_FILE", QFile::encodeName(profile.filePath(QStringLiteral("playback.raw"))));

    // Reuse the libdragon compatibility IPL3 and replace its payload. An
    // unmapped RCP load stops this guest before the accepted erase can finish.
    constexpr quint32 program[] = {
        0x3c08a801, // lui t0, FlashRAM command register
        0x3c094b00, // lui t1, 0x4b00 (select sector 0)
        0xad090000, // sw t1, 0(t0)
        0x3c097800, // lui t1, 0x7800 (start erase)
        0xad090000, // sw t1, 0(t0)
        0x3c08a490, // lui t0, unmapped RCP address
        0x8d0a0000, // lw t2, 0(t0)
    };
    constexpr qsizetype headerBytes = 0x1000;
    QFile fixture(QString::fromLocal8Bit(qgetenv("PINCH64_QT_FIXTURE")));
    QVERIFY(fixture.open(QIODevice::ReadOnly));
    QByteArray rom = fixture.read(headerBytes);
    QCOMPARE(rom.size(), headerBytes);
    QCOMPARE(rom.mid(0x3c, 4), QByteArray("EDE\x30"));
    rom[0x3f] = '\x50'; // libdragon's header for Matsushita FlashRAM
    rom.resize(headerBytes + sizeof(program));
    qToBigEndian<quint32>(sizeof(program), rom.data() + 0x10);
    qToBigEndian<quint32>(program, sizeof(program) / sizeof(program[0]), rom.data() + headerBytes);
    QFile cartridge(profile.filePath(QStringLiteral("interrupted-erase.z64")));
    QVERIFY(cartridge.open(QIODevice::WriteOnly | QIODevice::NewOnly));
    QCOMPARE(cartridge.write(rom), rom.size());
    cartridge.close();

    const auto digest = QCryptographicHash::hash(rom, QCryptographicHash::Sha256).toHex();
    const QDir saves(profile.filePath(QStringLiteral("saves")));
    QVERIFY(QDir().mkpath(saves.path()));
    const auto savePath = saves.filePath(QString::fromLatin1(digest) + QStringLiteral(".sav"));
    const QByteArray committed(128 * 1024, char(0x31));
    QFile save(savePath);
    QVERIFY(save.open(QIODevice::WriteOnly | QIODevice::NewOnly));
    QCOMPARE(save.write(committed), committed.size());
    save.close();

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

    player.openGame(QUrl::fromLocalFile(cartridge.fileName()));
    QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Interrupted, 15000);
    QVERIFY(player.saveProgramming());
    auto *warning = item(window, "saveProgrammingWarning");
    auto *end = item(window, "returnButton");
    auto *cancel = item(window, "cancelProgressButton");
    auto *confirm = item(window, "confirmProgressButton");
    auto *open = item(window, "openGameButton");
    QVERIFY(warning && end && cancel && confirm && open);
    QTRY_VERIFY(warning->isVisible());
    QVERIFY(warning->property("text").toString().contains(QStringLiteral("lose the unfinished write")));

    player.endSession();
    QTRY_COMPARE(player.pending(), PlayerModel::None);
    QCOMPARE(player.phase(), PlayerModel::Interrupted);
    QVERIFY(player.saveProgramming() && !player.returnFailed());
    QVERIFY(!window->close());
    QTRY_COMPARE(player.pending(), PlayerModel::None);
    QCOMPARE(player.phase(), PlayerModel::Interrupted);
    QVERIFY(window->isVisible() && warning->isVisible() && !cancel->isVisible());

    auto *progress = item(window, "progressButton");
    auto *closeProgress = item(window, "closeProgressButton");
    QVERIFY(progress && closeProgress);
    press(progress);
    QTRY_VERIFY(visibleFocus(closeProgress));
    press(closeProgress);
    QTRY_VERIFY(visibleFocus(progress));

    press(end);
    QTRY_VERIFY(visibleFocus(cancel));
    QCOMPARE(cancel->property("text").toString(), QStringLiteral("Cancel"));
    QCOMPARE(confirm->property("text").toString(), QStringLiteral("End session"));
    const auto *accessible = QAccessible::queryAccessibleInterface(cancel);
    QVERIFY(accessible);
    QVERIFY(accessible->text(QAccessible::Description).contains(QStringLiteral("lose the unfinished write")));
    press(cancel);
    QTRY_VERIFY(!cancel->isVisible() && visibleFocus(end));
    QCOMPARE(player.phase(), PlayerModel::Interrupted);
    QCOMPARE(player.pending(), PlayerModel::None);
    QVERIFY(player.saveProgramming());

    press(end);
    QTRY_VERIFY(visibleFocus(cancel));
    // The opening click must not also accept the destructive action.
    QVERIFY(!confirm->isEnabled());
    const auto point = confirm->mapToScene(confirm->boundingRect().center()).toPoint();
    QTest::mouseClick(window, Qt::LeftButton, Qt::NoModifier, point);
    QTRY_VERIFY(confirm->isEnabled());
    QCOMPARE(player.phase(), PlayerModel::Interrupted);
    QCOMPARE(player.pending(), PlayerModel::None);
    QVERIFY(player.saveProgramming());
    press(confirm);
    QTRY_COMPARE(player.phase(), PlayerModel::Home);
    QCOMPARE(player.pending(), PlayerModel::None);
    QVERIFY(!player.saveProgramming());
    QTRY_VERIFY(window->isVisible() && visibleFocus(open));
    QVERIFY(save.open(QIODevice::ReadOnly));
    QCOMPARE(save.readAll(), committed);
}

void Workflow::rejectedEepromWrite()
{
    if (QQuickStyle::name() != QStringLiteral("Basic"))
        QQuickStyle::setStyle(QStringLiteral("Basic"));
    QTemporaryDir profile;
    QVERIFY(profile.isValid());
    qputenv("SDL_AUDIO_DRIVER", "disk");
    qputenv("SDL_AUDIO_DISK_OUTPUT_FILE", QFile::encodeName(profile.filePath(QStringLiteral("playback.raw"))));

    // The compatibility IPL3 loads the payload at RDRAM 0x400. As in the
    // headless contention test, exchange two writes and a read before the
    // first write finishes programming, then idle while it commits.
    constexpr qsizetype headerBytes = 0x1000;
    constexpr quint32 segment = 0x400;
    constexpr quint32 firstWrite = 0xb00;
    constexpr quint32 secondWrite = firstWrite + 64;
    constexpr quint32 read = secondWrite + 64;
    constexpr quint32 reply = read + 64;
    constexpr quint32 payloadBytes = reply + 64 - segment;
    QList<quint32> program{
        0x3c08a480, // t0 = SI registers
        0x3c0a1fc0,
        0x354a07c0, // t2 = PIF RAM
    };
    const QList<quint32> waitForSi{
        0x8d090018, // poll SI busy bits
        0x31290003,
        0x1520fffd,
        0,
        0xad000018, // acknowledge SI
    };
    for (const auto frame : {firstWrite, secondWrite, read}) {
        program.append({0x34090000 | frame, 0xad090000, 0xad0a0010}); // WR64B
        program.append(waitForSi);
        program.append({0x34090000 | reply, 0xad090000, 0xad0a0004}); // RD64B
        program.append(waitForSi);
    }
    program.append({0x1000ffff, 0}); // beq zero, zero, self

    QFile fixture(QString::fromLocal8Bit(qgetenv("PINCH64_QT_FIXTURE")));
    QVERIFY(fixture.open(QIODevice::ReadOnly));
    QByteArray rom = fixture.read(headerBytes);
    QCOMPARE(rom.size(), headerBytes);
    QCOMPARE(rom.mid(0x3c, 4), QByteArray("EDE\x30"));
    rom[0x3f] = '\x10'; // libdragon's header for 4 Kbit EEPROM
    rom.append(QByteArray(payloadBytes, '\0'));
    qToBigEndian<quint32>(payloadBytes, rom.data() + 0x10);
    qToBigEndian<quint32>(program.constData(), program.size(), rom.data() + headerBytes);

    // Each frame skips the four controller channels before the EEPROM.
    const auto data = QByteArray::fromHex("8129a346ace07b12");
    QByteArray writeFrame(64, '\0');
    writeFrame.replace(4, 3, "\x0a\x01\x05"); // ten transmit bytes, one receive byte, write
    writeFrame.replace(8, data.size(), data);
    writeFrame[17] = '\xfe';
    writeFrame[63] = 1;
    rom.replace(headerBytes + firstWrite - segment, 64, writeFrame);
    writeFrame[7] = 1; // The second write targets a different block.
    rom.replace(headerBytes + secondWrite - segment, 64, writeFrame);
    QByteArray readFrame(64, '\0');
    readFrame.replace(4, 3, "\x02\x08\x04"); // two transmit bytes, eight receive bytes, read
    readFrame[16] = '\xfe';
    readFrame[63] = 1;
    rom.replace(headerBytes + read - segment, 64, readFrame);

    QFile cartridge(profile.filePath(QStringLiteral("eeprom-contention.z64")));
    QVERIFY(cartridge.open(QIODevice::WriteOnly | QIODevice::NewOnly));
    QCOMPARE(cartridge.write(rom), rom.size());
    cartridge.close();

    PlayerModel player(profile.path(), {});
    QVERIFY(player.ready());
    QQmlApplicationEngine engine;
    engine.setInitialProperties({{QStringLiteral("player"), QVariant::fromValue(&player)}});
    engine.loadFromModule(QStringLiteral("Pinch64.Player"), QStringLiteral("Main"));
    QCOMPARE(engine.rootObjects().size(), 1);
    auto *window = qobject_cast<QQuickWindow *>(engine.rootObjects().constFirst());
    QVERIFY(window);
    QVERIFY(QTest::qWaitForWindowExposed(window));
    auto *warning = item(window, "eepromWriteWarning");
    QVERIFY(warning);

    const auto diagnostic = [&] {
        return QJsonDocument::fromJson(player.diagnosticReport(window).toUtf8()).object();
    };
    const auto activity = [](const QJsonObject &report) {
        return report.value("session").toObject().value("eeprom_activity").toObject();
    };
    const auto game = QUrl::fromLocalFile(cartridge.fileName());
    player.openPaused(game);
    QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Paused, 15000);
    QVERIFY(!player.eepromWriteRejected() && !warning->isVisible());
    QVERIFY(!player.bufferedEeprom());
    const auto initial = activity(diagnostic());
    QVERIFY(!initial.contains("buffered"));
    QCOMPARE(initial.value("writes_accepted").toInteger(-1), 0);
    QCOMPARE(initial.value("writes_busy").toInteger(-1), 0);
    QCOMPARE(initial.value("reads_busy").toInteger(-1), 0);

    player.resume();
    QTRY_VERIFY_WITH_TIMEOUT(player.eepromWriteRejected(), 15000);
    // A blank VI can complete requests without delivering a video field.
    // Allow over 6 ms of guest time for the accepted block to commit.
    const auto rejectedAt = player.guestTicks();
    QTRY_VERIFY_WITH_TIMEOUT(player.guestTicks() >= rejectedAt + 1000000, 15000);
    QVERIFY(!warning->isVisible());
    player.pause();
    QTRY_COMPARE(player.phase(), PlayerModel::Paused);
    QTRY_VERIFY(warning->isVisible());
    QVERIFY(player.eepromWriteRejected());
    QVERIFY(!player.saveProgramming() && !player.saveBlocked() && !player.saveConflict());
    QVERIFY(!player.returnFailed() && player.problem().isEmpty());
    const auto report = diagnostic();
    QCOMPARE(report.value("outcome").toString(), QStringLiteral("observed"));
    QVERIFY(!report.value("session").toObject().contains("save_failures"));
    const auto counts = activity(report);
    QCOMPARE(counts.value("writes_accepted").toInteger(-1), 1);
    QCOMPARE(counts.value("writes_busy").toInteger(-1), 1);
    QCOMPARE(counts.value("reads_busy").toInteger(-1), 1);

    press(item(window, "returnButton"));
    QTRY_COMPARE(player.phase(), PlayerModel::Home);
    QVERIFY(!player.eepromWriteRejected() && !warning->isVisible());
    QVERIFY(!diagnostic().value("session").toObject().contains("eeprom_activity"));
    const auto digest = QCryptographicHash::hash(rom, QCryptographicHash::Sha256).toHex();
    QFile save(profile.filePath(QStringLiteral("saves/%1.sav").arg(QString::fromLatin1(digest))));
    QVERIFY(save.open(QIODevice::ReadOnly));
    QCOMPARE(save.readAll(), data + QByteArray(512 - data.size(), '\xff'));
    save.close();

    window->requestActivate();
    QVERIFY(QTest::qWaitForWindowActive(window));
    auto *picker = window->findChild<QObject *>(QStringLiteral("gamePicker"));
    auto *resume = item(window, "resumeButton");
    QVERIFY(picker && resume);
    const auto pickGame = [&](QQuickItem *button, const QUrl &file) {
        QVERIFY(picker->setProperty("selectedFile", file));
        press(button);
        QTRY_VERIFY(pickerReady(window, picker));
        QVERIFY(QMetaObject::invokeMethod(picker, "accept"));
        pickerClosed(window, picker);
    };

    press(item(window, "gameSetupButton"));
    auto *openBuffered = item(window, "openBufferedButton");
    QTRY_VERIFY(openBuffered && openBuffered->isVisible());
    retrySetupOpen(window, openBuffered, game);
    QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Paused, 15000);
    QTRY_VERIFY(visibleFocus(resume));
    QCOMPARE(player.guestTicks(), qulonglong(0));
    QVERIFY(player.bufferedEeprom());
    auto *notice = item(window, "bufferedEepromNotice");
    QVERIFY(notice && notice->isVisible());
    const auto *action = QAccessible::queryAccessibleInterface(resume);
    QVERIFY(action);
    const auto advice = notice->property("text").toString();
    QVERIFY(advice.contains(QStringLiteral("same save file")));
    QCOMPARE(action->text(QAccessible::Description), advice);
    QVERIFY(activity(diagnostic()).value("buffered").toBool());
    press(resume);
    QTRY_VERIFY_WITH_TIMEOUT(player.guestTicks() >= 1000000, 15000);
    player.pause();
    QTRY_COMPARE(player.phase(), PlayerModel::Paused);
    QVERIFY(!player.eepromWriteRejected() && !warning->isVisible());
    const auto buffered = activity(diagnostic());
    QCOMPARE(buffered.value("writes_accepted").toInteger(-1), 2);
    QCOMPARE(buffered.value("writes_busy").toInteger(-1), 0);
    QCOMPARE(buffered.value("reads_busy").toInteger(-1), 0);
    press(item(window, "returnButton"));
    QTRY_COMPARE(player.phase(), PlayerModel::Home);
    QVERIFY(!player.bufferedEeprom());
    QVERIFY(save.open(QIODevice::ReadOnly));
    QCOMPARE(save.readAll(), data + data + QByteArray(512 - 2 * data.size(), '\xff'));
    save.close();

    pickGame(item(window, "openGameButton"), game);
    QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Playing, 15000);
    QTRY_VERIFY_WITH_TIMEOUT(player.eepromWriteRejected() && player.guestTicks() >= 1000000, 15000);
    QVERIFY(!player.bufferedEeprom());
    QVERIFY(!activity(diagnostic()).contains("buffered"));
    player.pause();
    QTRY_COMPARE(player.phase(), PlayerModel::Paused);
    QVERIFY(!notice->isVisible());
    QVERIFY(!action->text(QAccessible::Description).contains(advice));
    press(item(window, "returnButton"));
    QTRY_COMPARE(player.phase(), PlayerModel::Home);

    player.openPaused(QUrl::fromLocalFile(fixture.fileName()));
    QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Paused, 15000);
    QVERIFY(!player.eepromWriteRejected() && !warning->isVisible());
    QVERIFY(!diagnostic().value("session").toObject().contains("eeprom_activity"));
    player.endSession();
    QTRY_COMPARE(player.phase(), PlayerModel::Home);

    QSignalSpy refusedPhases(&player, &PlayerModel::phaseChanged);
    window->resize(420, 400);
    QTRY_COMPARE(window->size(), QSize(420, 400));
    openBuffered->forceActiveFocus(Qt::TabFocusReason);
    QTRY_VERIFY(visibleFocus(openBuffered));
    pickGame(openBuffered, QUrl::fromLocalFile(fixture.fileName()));
    QTRY_VERIFY_WITH_TIMEOUT(player.problem().contains(QStringLiteral("EEPROM")), 15000);
    QCOMPARE(player.phase(), PlayerModel::Home);
    QCOMPARE(player.pending(), PlayerModel::None);
    QVERIFY(refusedPhases.isEmpty() && !player.bufferedEeprom());
    const auto refused = diagnostic();
    QCOMPARE(refused.value("outcome").toString(), QStringLiteral("error"));
    QCOMPARE(refused.value("failure_category").toString(), QStringLiteral("buffered_eeprom_unavailable"));
    auto *open = item(window, "openGameButton");
    auto *error = item(window, "openError");
    auto *view = item(window, "homeView");
    QVERIFY(open && error && view);
    QTRY_VERIFY(visibleFocus(open) && error->isVisible() && error->height() > 0);
    QTRY_VERIFY(view->boundingRect().contains(open->mapRectToItem(view, open->boundingRect())));
    QTRY_VERIFY(view->boundingRect().contains(error->mapRectToItem(view, error->boundingRect())));

    // The old error must not redirect a cancelled retry to ordinary Open.
    cancelSetupPicker(window, picker, openBuffered);
    QCOMPARE(player.pending(), PlayerModel::None);
    QVERIFY(refusedPhases.isEmpty() && player.problem().contains(QStringLiteral("EEPROM")));
}

void Workflow::closeWithExternallyEditedProgress_data()
{
    QTest::addColumn<bool>("editCard");
    QTest::addColumn<bool>("sdlQuit");
    QTest::newRow("cartridge-save") << false << false;
    QTest::newRow("mounted-card") << true << false;
    QTest::newRow("quit-with-external-save") << false << true;
}

void Workflow::closeWithExternallyEditedProgress()
{
    QFETCH(bool, editCard);
    QFETCH(bool, sdlQuit);
    if (QQuickStyle::name() != QStringLiteral("Basic"))
        QQuickStyle::setStyle(QStringLiteral("Basic"));
    QTemporaryDir profile;
    QVERIFY(profile.isValid());
    qputenv("SDL_AUDIO_DRIVER", "disk");
    qputenv("SDL_AUDIO_DISK_OUTPUT_FILE", QFile::encodeName(profile.filePath(QStringLiteral("playback.raw"))));

    const auto readBytes = [](const QString &path) {
        QFile file(path);
        return file.open(QIODevice::ReadOnly) ? file.readAll() : QByteArray{};
    };
    const auto writeBytes = [](const QString &path, const QByteArray &bytes) {
        QFile file(path);
        return file.open(QIODevice::WriteOnly) && file.write(bytes) == bytes.size() && file.flush();
    };
    const auto fixture = QString::fromLocal8Bit(qgetenv("PINCH64_QT_FIXTURE"));
    const auto rom = readBytes(fixture);
    QVERIFY(!rom.isEmpty());
    const auto digest = QCryptographicHash::hash(rom, QCryptographicHash::Sha256).toHex();
    const auto savePath = profile.filePath(QStringLiteral("saves/%1.sav").arg(QString::fromLatin1(digest)));
    const auto cardPath = profile.filePath(QStringLiteral("paks/controller-1.mpk"));
    QVERIFY(QDir().mkpath(profile.filePath(QStringLiteral("saves"))));
    QVERIFY(QDir().mkpath(profile.filePath(QStringLiteral("paks"))));
    QByteArray expectedSave(32 * 1024, char(0xff));
    QByteArray expectedCard(32 * 1024, '\0');
    QVERIFY(writeBytes(savePath, expectedSave));
    QVERIFY(writeBytes(cardPath, expectedCard));

    PlayerModel player(profile.path(), {});
    QVERIFY(player.ready());
    player.setRequestedPak(0, PlayerModel::ControllerPak);
    QQmlApplicationEngine engine;
    engine.setInitialProperties({{QStringLiteral("player"), QVariant::fromValue(&player)}});
    engine.loadFromModule(QStringLiteral("Pinch64.Player"), QStringLiteral("Main"));
    QCOMPARE(engine.rootObjects().size(), 1);
    auto *window = qobject_cast<QQuickWindow *>(engine.rootObjects().constFirst());
    QVERIFY(window);
    QVERIFY(QTest::qWaitForWindowExposed(window));
    window->requestActivate();
    QVERIFY(QTest::qWaitForWindowActive(window));

    player.openGame(QUrl::fromLocalFile(fixture));
    QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Playing, 15000);
    QCOMPARE(player.installedPaks().first(), PlayerModel::ControllerPak);
    auto *view = item(window, "gameView");
    QVERIFY(view);
    QTRY_VERIFY(view->hasActiveFocus());
    // The fixture increments the SRAM word and the Pak byte once at boot.
    expectedSave.replace(0, 4, QByteArray(4, '\0'));
    expectedCard[0x7fe0] = 1;
    QTRY_COMPARE(readBytes(savePath), expectedSave);
    QTRY_COMPARE(readBytes(cardPath), expectedCard);
    QTest::keyClick(window, Qt::Key_Escape);
    QTRY_COMPARE(player.phase(), PlayerModel::Paused);
    QCOMPARE(player.pending(), PlayerModel::None);
    const auto pausedTicks = player.guestTicks();
    QVERIFY(!player.saveBlocked() && !player.returnFailed());

    // Edit an already published file in place while the guest stays paused.
    const auto &editedPath = editCard ? cardPath : savePath;
    auto external = editCard ? expectedCard : expectedSave;
    external[0x1000] = 0x61;
    QVERIFY(writeBytes(editedPath, external));
    if (sdlQuit)
        player.quitRequested();
    else
        QVERIFY(!window->close());
    QTRY_VERIFY(player.returnFailed() || player.phase() == PlayerModel::Home);
    QCOMPARE(player.phase(), PlayerModel::Paused);
    QCOMPARE(player.pending(), PlayerModel::None);
    QVERIFY(window->isVisible() && player.saveBlocked() && player.saveConflict());
    QCOMPARE(player.guestTicks(), pausedTicks);
    const auto problem = player.problem();
    QVERIFY(problem.contains(QStringLiteral("Progress changed outside Pinch64.")));
    QCOMPARE(problem.split(QLatin1Char('\n')).mid(1), QStringList{QDir::toNativeSeparators(editedPath)});
    auto *pauseProblem = visualItem(window->contentItem(), QStringLiteral("pauseProblem"));
    QVERIFY(pauseProblem && pauseProblem->isVisible());
    QCOMPARE(pauseProblem->property("text").toString(), problem);
    QCOMPARE(readBytes(savePath), editCard ? expectedSave : external);
    QCOMPARE(readBytes(cardPath), editCard ? external : expectedCard);

    auto *retry = item(window, "returnButton");
    QVERIFY(retry);
    QCOMPARE(retry->property("text").toString(), QStringLiteral("Retry save and end session"));
    // Retrying while the conflict remains must not move focus to Resume.
    auto *resume = item(window, "resumeButton");
    QVERIFY(resume);
    QTRY_VERIFY(!window->property("focusRestorePending").toBool() && visibleFocus(resume));
    QTest::keyClick(window, Qt::Key_Tab);
    QTest::keyClick(window, Qt::Key_Tab);
    QTRY_VERIFY(visibleFocus(retry));
    QSignalSpy clicks(retry, SIGNAL(clicked()));
    QVERIFY(clicks.isValid());
    // Moving away and back cancels the held Return, even on the same button.
    QTest::keyPress(window, Qt::Key_Return);
    QTest::keyClick(window, Qt::Key_Backtab);
    QTRY_VERIFY(!retry->hasActiveFocus());
    QTest::keyClick(window, Qt::Key_Tab);
    QTRY_VERIFY(visibleFocus(retry));
    QTest::keyRelease(window, Qt::Key_Return);
    QCOMPARE(clicks.count(), 0);
    // Repeat without navigating back. Each tap must still reach Retry.
    for (int attempt = 1; attempt <= 3; ++attempt) {
        QTest::keyClick(window, attempt <= 2 ? Qt::Key_Space : Qt::Key_Return);
        QTRY_COMPARE(clicks.count(), attempt);
        QTRY_COMPARE(player.pending(), PlayerModel::None);
        QTRY_VERIFY(!window->property("focusRestorePending").toBool() && visibleFocus(retry));
        QCOMPARE(player.phase(), PlayerModel::Paused);
        QVERIFY(player.saveBlocked() && player.saveConflict() && player.returnFailed());
        QCOMPARE(player.guestTicks(), pausedTicks);
        QCOMPARE(player.problem(), problem);
        QCOMPARE(readBytes(savePath), editCard ? expectedSave : external);
        QCOMPARE(readBytes(cardPath), editCard ? external : expectedCard);
    }

    const auto kept = editedPath + QStringLiteral(".external");
    QVERIFY(QFile::rename(editedPath, kept));
    press(retry);
    QTRY_COMPARE(player.phase(), PlayerModel::Home);
    QCOMPARE(player.pending(), PlayerModel::None);
    auto *open = item(window, "openGameButton");
    QVERIFY(open);
    verifySetupFocus(window, open);
    QVERIFY(!player.saveBlocked() && !player.saveConflict() && !player.returnFailed());
    QCOMPARE(readBytes(savePath), expectedSave);
    QCOMPARE(readBytes(cardPath), expectedCard);
    QCOMPARE(readBytes(kept), external);
    QVERIFY(window->isVisible());
    QVERIFY(window->close());
    QTRY_VERIFY(!window->isVisible());
}

void Workflow::copyAndEndAfterFailedReturn()
{
    if (QQuickStyle::name() != QStringLiteral("Basic"))
        QQuickStyle::setStyle(QStringLiteral("Basic"));
    QTemporaryDir profile;
    QTemporaryDir recovery;
    QVERIFY(profile.isValid() && recovery.isValid());
    qputenv("SDL_AUDIO_DRIVER", "disk");
    qputenv("SDL_AUDIO_DISK_OUTPUT_FILE", QFile::encodeName(profile.filePath(QStringLiteral("playback.raw"))));

    const auto fixture = QUrl::fromLocalFile(QString::fromLocal8Bit(qgetenv("PINCH64_QT_FIXTURE")));
    QFile cartridge(fixture.toLocalFile());
    QVERIFY(cartridge.open(QIODevice::ReadOnly));
    const auto rom = cartridge.readAll();
    cartridge.close();
    const auto digest = QCryptographicHash::hash(rom, QCryptographicHash::Sha256).toHex();
    const auto saveName = QString::fromLatin1(digest) + QStringLiteral(".sav");
    const auto cardName = QStringLiteral("controller-1.mpk");
    QVERIFY(QDir().mkpath(profile.filePath(QStringLiteral("saves"))));
    QVERIFY(QDir().mkpath(profile.filePath(QStringLiteral("paks"))));
    const auto savePath = profile.filePath(QStringLiteral("saves/") + saveName);
    const auto cardPath = profile.filePath(QStringLiteral("paks/") + cardName);
    const auto writeBytes = [](const QString &path, const QByteArray &bytes) {
        QFile file(path);
        return file.open(QIODevice::WriteOnly) && file.write(bytes) == bytes.size() && file.flush();
    };
    const auto readBytes = [](const QString &path) {
        QFile file(path);
        return file.open(QIODevice::ReadOnly) ? file.readAll() : QByteArray{};
    };
    QByteArray expectedSave(32 * 1024, char(0xff));
    QByteArray expectedCard(32 * 1024, '\0');
    expectedCard[0x500] = 0x35;
    QVERIFY(writeBytes(savePath, expectedSave));
    QVERIFY(writeBytes(cardPath, expectedCard));

    PlayerModel player(profile.path(), {});
    QVERIFY(player.ready());
    player.setRequestedPak(0, PlayerModel::ControllerPak);
    QQmlApplicationEngine engine;
    engine.setInitialProperties({{QStringLiteral("player"), QVariant::fromValue(&player)}});
    engine.loadFromModule(QStringLiteral("Pinch64.Player"), QStringLiteral("Main"));
    QCOMPARE(engine.rootObjects().size(), 1);
    auto *window = qobject_cast<QQuickWindow *>(engine.rootObjects().constFirst());
    QVERIFY(window);
    QVERIFY(QTest::qWaitForWindowExposed(window));
    window->requestActivate();
    QVERIFY(QTest::qWaitForWindowActive(window));
    auto *open = item(window, "openGameButton");
    auto *picker = window->findChild<QObject *>(QStringLiteral("gamePicker"));
    auto *copyPicker = window->findChild<QObject *>(QStringLiteral("saveCopyPicker"));
    auto *copyAndEnd = item(window, "copyAndEndButton");
    auto *notice = item(window, "recoveryNotice");
    auto *view = item(window, "gameView");
    QVERIFY(open && picker && copyPicker && copyAndEnd && notice && view);
    QVERIFY(!notice->isVisible());
    const auto reactivateOffscreen = [&] {
        if (QGuiApplication::platformName() == QStringLiteral("offscreen"))
            window->requestActivate();
    };

    QVERIFY(picker->setProperty("selectedFile", fixture));
    press(open);
    QTRY_VERIFY(pickerReady(window, picker));
    QVERIFY(QMetaObject::invokeMethod(picker, "accept"));
    reactivateOffscreen();
    QTRY_COMPARE(QGuiApplication::focusWindow(), window);
    QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Playing, 15000);
    QTRY_VERIFY(view->hasActiveFocus());
    QCOMPARE(player.installedPaks().first(), PlayerModel::ControllerPak);
    // The authored fixture increments the big-endian SRAM word and Pak byte at boot.
    expectedSave.replace(0, 4, QByteArray(4, '\0'));
    expectedCard[0x7fe0] = 1;
    QTRY_COMPARE(readBytes(savePath), expectedSave);
    QTRY_COMPARE(readBytes(cardPath), expectedCard);
    QTest::keyClick(window, Qt::Key_Escape);
    QTRY_COMPARE(player.phase(), PlayerModel::Paused);

    // Replace both profile files while the guest is stopped. The new guest
    // writes must conflict with disk and remain available in the live session.
    const QByteArray foreignSave(32 * 1024, char(0x61));
    const QByteArray foreignCard(32 * 1024, char(0x54));
    QVERIFY(writeBytes(savePath, foreignSave));
    QVERIFY(writeBytes(cardPath, foreignCard));
    press(item(window, "resumeButton"));
    QTRY_COMPARE(player.phase(), PlayerModel::Playing);
    QTRY_VERIFY(view->hasActiveFocus());
    QTest::keyPress(window, Qt::Key_C);
    QTRY_VERIFY(player.problem().contains(QDir::toNativeSeparators(savePath)));
    QTest::keyRelease(window, Qt::Key_C);
    QTest::keyPress(window, Qt::Key_Z);
    QTRY_VERIFY(player.problem().contains(QDir::toNativeSeparators(cardPath)));
    QTest::keyRelease(window, Qt::Key_Z);
    expectedSave[3] = 1;
    expectedCard[0x7fe0] = 2;
    QTest::keyClick(window, Qt::Key_Escape);
    QTRY_COMPARE(player.phase(), PlayerModel::Paused);
    QVERIFY(player.saveBlocked() && player.saveConflict());
    QVERIFY(!player.returnFailed());
    QVERIFY(!copyAndEnd->isVisible());
    const auto destination = QUrl::fromLocalFile(recovery.path());
    const QDir recoveryDir(recovery.path());
    QVERIFY(!player.copySaves(destination, true));
    QCOMPARE(player.pending(), PlayerModel::None);
    QVERIFY(recoveryDir.isEmpty());

    press(item(window, "returnButton"));
    QTRY_VERIFY(player.returnFailed());
    QCOMPARE(player.phase(), PlayerModel::Paused);
    const auto pausedTicks = player.guestTicks();

    // Move one external file aside but block its replacement. A single
    // conflict category cannot describe both recovery decisions.
    const QString moved = profile.filePath(QStringLiteral("external.mpk"));
    const QString blocked = cardPath + QStringLiteral(".partial");
    QVERIFY(QFile::rename(cardPath, moved));
    QVERIFY(QDir().mkpath(blocked));
    press(item(window, "returnButton"));
    QTRY_VERIFY(player.problem().contains(QStringLiteral("Card 1 — Save failed")));
    QVERIFY(player.saveConflict());
    const auto mixed = QJsonDocument::fromJson(player.diagnosticReport(window).toUtf8()).object();
    QCOMPARE(mixed.value("failure_category").toString(), QStringLiteral("save_conflict"));
    const QJsonObject failures{{QStringLiteral("cartridge"), QStringLiteral("conflict")},
                               {QStringLiteral("card_1"), QStringLiteral("write_failed")}};
    QCOMPARE(mixed.value("session").toObject().value("save_failures").toObject(), failures);
    QVERIFY(QDir().rmdir(blocked));
    QVERIFY(QFile::rename(moved, cardPath));
    press(item(window, "returnButton"));
    QTRY_VERIFY(player.problem().contains(QDir::toNativeSeparators(cardPath)));
    QCOMPARE(player.guestTicks(), pausedTicks);

    QVERIFY(copyPicker->setProperty("currentFolder", destination));
    press(copyAndEnd);
    QTRY_VERIFY(pickerReady(window, copyPicker));
    QVERIFY(QMetaObject::invokeMethod(copyPicker, "reject"));
    reactivateOffscreen();
    QTRY_COMPARE(QGuiApplication::focusWindow(), window);
    QTRY_VERIFY(!copyPicker->property("visible").toBool());
    QTRY_VERIFY(visibleFocus(copyAndEnd));
    QVERIFY(player.copyFeedback().isEmpty());
    QCOMPARE(player.pending(), PlayerModel::None);
    QCOMPARE(player.phase(), PlayerModel::Paused);
    QCOMPARE(player.guestTicks(), pausedTicks);
    QCOMPARE(readBytes(savePath), foreignSave);
    QCOMPARE(readBytes(cardPath), foreignCard);
    QVERIFY(recoveryDir.isEmpty());

    // A selected local directory can disappear before the worker uses it.
    const auto unavailable = QUrl::fromLocalFile(recovery.filePath(QStringLiteral("unavailable")));
    QVERIFY(recoveryDir.mkdir(QStringLiteral("unavailable")));
    press(copyAndEnd);
    QTRY_VERIFY(pickerReady(window, copyPicker));
    QVERIFY(copyPicker->setProperty("selectedFolder", unavailable));
    QVERIFY(recoveryDir.rmdir(QStringLiteral("unavailable")));
    QVERIFY(QMetaObject::invokeMethod(copyPicker, "accept"));
    reactivateOffscreen();
    QTRY_COMPARE(QGuiApplication::focusWindow(), window);
    QTRY_VERIFY(!copyPicker->property("visible").toBool());
    QTRY_VERIFY(!player.copyFeedback().isEmpty());
    QVERIFY(!player.copyFeedback().contains(QStringLiteral("Pinch64-copy-")));
    QTRY_VERIFY(visibleFocus(copyAndEnd));
    QCOMPARE(player.pending(), PlayerModel::None);
    QCOMPARE(player.phase(), PlayerModel::Paused);
    QVERIFY(player.returnFailed() && player.saveConflict());
    QCOMPARE(player.guestTicks(), pausedTicks);
    QCOMPARE(readBytes(savePath), foreignSave);
    QCOMPARE(readBytes(cardPath), foreignCard);
    QVERIFY(recoveryDir.isEmpty());

    press(copyAndEnd);
    QTRY_VERIFY(pickerReady(window, copyPicker));
    QVERIFY(copyPicker->setProperty("selectedFolder", destination));
    QVERIFY(QMetaObject::invokeMethod(copyPicker, "accept"));
    reactivateOffscreen();
    QTRY_COMPARE(QGuiApplication::focusWindow(), window);
    QTRY_COMPARE(player.phase(), PlayerModel::Home);
    QCOMPARE(player.pending(), PlayerModel::None);
    QVERIFY(!player.returnFailed() && !player.saveBlocked());
    QTRY_VERIFY(visibleFocus(open));
    QTRY_VERIFY(notice->isVisible());
    QVERIFY(player.copyFeedback().contains(QStringLiteral("Pinch64-copy-1")));
    QCOMPARE(notice->property("text").toString(), player.copyFeedback());
    const QDir copy(recovery.filePath(QStringLiteral("Pinch64-copy-1")));
    QCOMPARE(readBytes(copy.filePath(saveName)), expectedSave);
    QCOMPARE(readBytes(copy.filePath(cardName)), expectedCard);
    QCOMPARE(readBytes(copy.filePath(QStringLiteral("complete.sha256"))), QByteArray("Pinch64 copy 2\n")
        + receiptEntry(expectedSave, saveName) + receiptEntry(expectedCard, cardName) + "end\n");
    QVERIFY(!copy.exists(QStringLiteral("complete")));
    QCOMPARE(readBytes(savePath), foreignSave);
    QCOMPARE(readBytes(cardPath), foreignCard);
    QCOMPARE(readBytes(fixture.toLocalFile()), rom);

    // Bring the exported card back to its occupied slot without moving
    // either file. The conflicting cartridge is a separate decision.
    press(item(window, "gameSetupButton"));
    auto *restore = item(window, "restoreCardButton");
    auto *cardPicker = window->findChild<QObject *>(QStringLiteral("restoreCardPicker"));
    auto *cancel = item(window, "cancelRecoveryButton");
    auto *replace = item(window, "replaceRecoveryButton");
    QVERIFY(restore && cardPicker && cancel && replace);
    const auto exported = copy.filePath(cardName);
    QTRY_VERIFY(restore->isVisible());
    for (int tabs = 0; tabs < 50 && !restore->hasActiveFocus(); ++tabs)
        QTest::keyClick(window, Qt::Key_Tab);
    QTRY_VERIFY(visibleFocus(restore));
    QVERIFY(cardPicker->setProperty("selectedFile", QUrl::fromLocalFile(exported)));
    QTest::keyClick(window, Qt::Key_Space);
    QTRY_VERIFY(pickerReady(window, cardPicker));
    QVERIFY(QMetaObject::invokeMethod(cardPicker, "accept"));
    reactivateOffscreen();
    QTRY_COMPARE(player.pending(), PlayerModel::ConfirmingRecovery);
    QTRY_VERIFY(visibleFocus(cancel));
    QCOMPARE(player.recoveryCardName(), QStringLiteral("Card 1"));
    QCOMPARE(player.recoverySourcePath(), QDir::toNativeSeparators(exported));
    QCOMPARE(player.recoveryDestinationPath(), QDir::toNativeSeparators(cardPath));
    QTRY_VERIFY(replace->isEnabled());
    verifyRecoveryDescriptions(window, cancel, replace, QStringLiteral("Card 1"),
                               QStringLiteral("This restores the entire Controller Pak"));
    press(replace);
    QTRY_COMPARE(player.pending(), PlayerModel::None);
    QCOMPARE(readBytes(cardPath), expectedCard);
    QCOMPARE(readBytes(exported), expectedCard);
    QCOMPARE(readBytes(savePath), foreignSave);
    const auto hash = QCryptographicHash::hash(foreignCard, QCryptographicHash::Sha256).toHex();
    const auto prior = cardPath + QStringLiteral(".previous/pinch64-%1.raw").arg(QString::fromLatin1(hash));
    QCOMPARE(readBytes(prior), foreignCard);

    // A new boot must increment the recovered guest byte from 2 to 3.
    QTRY_VERIFY(visibleFocus(open));
    auto *area = item(window, "cartridgeDrop");
    QVERIFY(area && area->isVisible());
    const QPointF point = area->mapToScene(area->boundingRect().center()).toPoint();
    QMimeData game;
    game.setUrls({fixture});
    QDragEnterEvent enter(point, Qt::CopyAction, &game, Qt::LeftButton, Qt::NoModifier);
    QGuiApplication::sendEvent(window, &enter);
    QVERIFY(enter.isAccepted());
    QDropEvent drop(point, Qt::CopyAction, &game, Qt::LeftButton, Qt::NoModifier);
    QGuiApplication::sendEvent(window, &drop);
    QVERIFY(drop.isAccepted());
    QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Playing, 15000);
    QCOMPARE(player.installedPaks().first(), PlayerModel::ControllerPak);
    expectedCard[0x7fe0] = 3;
    QTRY_COMPARE(readBytes(cardPath), expectedCard);
    QTest::keyClick(window, Qt::Key_Escape);
    QTRY_COMPARE(player.phase(), PlayerModel::Paused);
    press(item(window, "returnButton"));
    QTRY_COMPARE(player.phase(), PlayerModel::Home);
    // The boot write can rotate the history checked above. The exported
    // generation must remain unchanged independently of history ordering.
    expectedCard[0x7fe0] = 2;
    QCOMPARE(readBytes(exported), expectedCard);

    // A cartridge save cannot be restored as a Pak. Check the actual
    // exported file, including the absence of profile and save names.
    QVERIFY(player.recoverCard(QUrl::fromLocalFile(savePath)));
    QTRY_VERIFY(player.recoveryFailed());
    const auto reportPath = profile.filePath(QStringLiteral("recovery.json"));
    auto *diagnostics = item(window, "homeDiagnosticButton");
    auto *reportPicker = window->findChild<QObject *>(QStringLiteral("reportPicker"));
    QVERIFY(diagnostics && reportPicker);
    QTRY_VERIFY(diagnostics->isVisible() && diagnostics->isEnabled());
    press(diagnostics);
    auto *preview = item(window, "reportPreview");
    QTRY_VERIFY(preview && preview->hasActiveFocus());
    const auto previewBytes = preview->property("text").toString().toUtf8();
    QVERIFY(reportPicker->setProperty("selectedFile", QUrl::fromLocalFile(reportPath)));
    press(item(window, "reportSaveButton"));
    QTRY_VERIFY(pickerReady(window, reportPicker));
    QVERIFY(QMetaObject::invokeMethod(reportPicker, "accept"));
    reactivateOffscreen();
    QTRY_VERIFY(QFile::exists(reportPath));
    const auto reportBytes = readBytes(reportPath);
    QCOMPARE(reportBytes, previewBytes);
    press(item(window, "reportCloseButton"));
    QTRY_VERIFY(visibleFocus(diagnostics));
    const auto reportObject = QJsonDocument::fromJson(reportBytes).object();
    QCOMPARE(reportObject.value("outcome").toString(), QStringLiteral("error"));
    QCOMPARE(reportObject.value("failure_category").toString(), QStringLiteral("recovery_invalid_copy"));
    QCOMPARE(reportObject.value("session").toObject().value("recovery_target").toString(), QStringLiteral("controller_pak"));
    QVERIFY(!reportBytes.contains(QFileInfo(savePath).fileName().toUtf8()));
    QVERIFY(!reportBytes.contains(QFileInfo(profile.path()).fileName().toUtf8()));

    // Simulate loss of the active card with its history still present.
    // Reuse the exact export selected above, including after cancellation.
    QVERIFY(QFile::remove(cardPath));
    for (bool restoreMissing : {false, true}) {
        QVERIFY(player.recoverCard(QUrl::fromLocalFile(exported)));
        QTRY_COMPARE(player.pending(), PlayerModel::ConfirmingRecovery);
        QTRY_VERIFY(visibleFocus(cancel));
        QVERIFY(player.restoringMissingCard());
        QVERIFY(!diagnostics->isVisible());
        QCOMPARE(player.recoveryCardName(), QStringLiteral("Card 1"));
        const auto *destination = item(window, "recoveryConfirmationDestination");
        QVERIFY(destination);
        QTRY_COMPARE(destination->property("text").toString(),
                     QStringLiteral("Missing Controller Pak\n") + QDir::toNativeSeparators(cardPath));
        verifyRecoveryDescriptions(window, cancel, replace, QStringLiteral("Card 1"),
                                   QStringLiteral("This card is missing."));
        QVERIFY(!QFile::exists(cardPath));
        if (restoreMissing)
            QTRY_VERIFY(replace->isEnabled());
        press(restoreMissing ? replace : cancel);
        QTRY_COMPARE(player.pending(), PlayerModel::None);
        if (!restoreMissing)
            QVERIFY(!QFile::exists(cardPath));
    }
    QCOMPARE(readBytes(cardPath), expectedCard);
    QCOMPARE(readBytes(exported), expectedCard);
    QVERIFY(!diagnostics->isVisible());
    const auto restored = QJsonDocument::fromJson(player.diagnosticReport(window).toUtf8()).object();
    QCOMPARE(restored.value("outcome").toString(), QStringLiteral("observed"));
    QCOMPARE(restored.value("failure_category").toString(), QStringLiteral("none"));
    QVERIFY(!restored.value("session").toObject().contains("recovery_target"));
    auto rebootedSave = foreignSave;
    rebootedSave[3] = 0x62; // The intervening boot incremented the first SRAM word.
    QCOMPARE(readBytes(savePath), rebootedSave);

    // A partial numbered file is evidence to retain, never a card to mount.
    const auto partial = expectedCard.left(123);
    const auto partialDigest = QCryptographicHash::hash(partial, QCryptographicHash::Sha256).toHex();
    const auto backup = cardPath + QStringLiteral(".previous/pinch64-%1.raw").arg(QString::fromLatin1(partialDigest));
    QVERIFY(writeBytes(cardPath, partial));
    for (bool confirm : {false, true}) {
        QVERIFY(player.recoverCard(QUrl::fromLocalFile(exported)));
        QTRY_COMPARE(player.pending(), PlayerModel::ConfirmingRecovery);
        QTRY_VERIFY(visibleFocus(cancel));
        QVERIFY(player.restoringIncomplete());
        QVERIFY(!player.recoveryFailed());
        verifyRecoveryDescriptions(window, cancel, replace, QStringLiteral("Card 1"),
                                   QStringLiteral("The stored card is incomplete."));
        QCOMPARE(readBytes(cardPath), partial);
        QVERIFY(!QFile::exists(backup));
        if (confirm)
            QTRY_VERIFY(replace->isEnabled());
        press(confirm ? replace : cancel);
        QTRY_COMPARE(player.pending(), PlayerModel::None);
        QVERIFY(!player.restoringIncomplete());
        if (!confirm)
            QCOMPARE(readBytes(cardPath), partial);
    }
    QCOMPARE(readBytes(backup), partial);
    QCOMPARE(readBytes(cardPath), expectedCard);
    QCOMPARE(readBytes(exported), expectedCard);
    PlayerModel cold(profile.path(), {});
    cold.setRequestedPak(0, PlayerModel::ControllerPak);
    cold.openGame(fixture);
    QTRY_COMPARE_WITH_TIMEOUT(cold.phase(), PlayerModel::Playing, 15000);
    QCOMPARE(cold.installedPaks().first(), PlayerModel::ControllerPak);
    expectedCard[0x7fe0] = 3;
    QTRY_COMPARE(readBytes(cardPath), expectedCard);
    cold.endSession();
    QTRY_COMPARE(cold.phase(), PlayerModel::Home);
    QCOMPARE(readBytes(backup), partial);
}

void Workflow::createControllerCards()
{
    if (QQuickStyle::name() != QStringLiteral("Basic"))
        QQuickStyle::setStyle(QStringLiteral("Basic"));
    // Windows CI runs this case, so card files cross UTF-16 paths there.
    QTemporaryDir profile(unicodeTemplate(QStringLiteral("Profil")));
    QVERIFY(profile.isValid());
    const QDir paks(profile.filePath(QStringLiteral("paks")));
    QVERIFY(QDir().mkpath(paks.path()));
    const auto cardName = [&](int slot) {
        return paks.filePath(QStringLiteral("controller-%1.mpk").arg(slot));
    };
    const auto readCard = [&](int slot) {
        QFile card(cardName(slot));
        return card.open(QIODevice::ReadOnly) ? card.readAll() : QByteArray{};
    };
    const QByteArray existingSecond(32 * 1024, char(0x5a));
    const QByteArray existingFourth(32 * 1024, char(0x6b));
    for (int slot : {2, 4}) {
        const auto &bytes = slot == 2 ? existingSecond : existingFourth;
        QFile card(cardName(slot));
        QVERIFY(card.open(QIODevice::WriteOnly | QIODevice::NewOnly));
        QCOMPARE(card.write(bytes), bytes.size());
    }

    PlayerModel player(profile.path(), {});
    QVERIFY(player.ready());
    player.setRequestedPak(2, PlayerModel::RumblePak);
    const auto requested = player.requestedPaks();
    const auto overrides = player.sessionPaks();
    const auto assigned = player.cards();
    QQmlApplicationEngine engine;
    engine.setInitialProperties({{QStringLiteral("player"), QVariant::fromValue(&player)}});
    engine.loadFromModule(QStringLiteral("Pinch64.Player"), QStringLiteral("Main"));
    QCOMPARE(engine.rootObjects().size(), 1);
    auto *window = qobject_cast<QQuickWindow *>(engine.rootObjects().constFirst());
    QVERIFY(window);
    auto font = window->property("font").value<QFont>();
    font.setPointSize(20);
    QVERIFY(window->setProperty("font", font));
    window->resize(420, 400);
    QTRY_COMPARE(window->size(), QSize(420, 400));
    QVERIFY(QTest::qWaitForWindowExposed(window));
    window->requestActivate();
    QVERIFY(QTest::qWaitForWindowActive(window));

    auto *open = item(window, "openGameButton");
    auto *setup = item(window, "gameSetupButton");
    auto *importCard = item(window, "importCardButton");
    auto *create = item(window, "createCardButton");
    auto *importSave = item(window, "importSaveButton");
    auto *feedback = item(window, "setupMessage");
    QVERIFY(open && setup && importCard && create && importSave && feedback);
    QTRY_VERIFY(visibleFocus(open));
    // A held Return must not open the picker or activate a new focus target.
    QTest::keyPress(window, Qt::Key_Return);
    QTest::keyClick(window, Qt::Key_Tab);
    QTRY_VERIFY(visibleFocus(setup));
    QTest::keyRelease(window, Qt::Key_Return);
    QVERIFY(!importCard->isVisible());
    QTest::keyPress(window, Qt::Key_Enter, Qt::KeypadModifier);
    for (auto type : {QEvent::KeyRelease, QEvent::KeyPress}) {
        QKeyEvent repeat(type, Qt::Key_Enter, Qt::KeypadModifier, {}, true);
        QGuiApplication::sendEvent(window, &repeat);
        QVERIFY(!importCard->isVisible());
    }
    QTest::keyRelease(window, Qt::Key_Enter, Qt::KeypadModifier);
    QTRY_VERIFY(importCard->isVisible());
    for (int tabs = 0; tabs < 20 && !importCard->hasActiveFocus(); ++tabs)
        QTest::keyClick(window, Qt::Key_Tab);
    QTRY_VERIFY(visibleFocus(importCard));
    const auto *importAction = QAccessible::queryAccessibleInterface(importCard);
    QVERIFY(importAction);
    QCOMPARE(importAction->text(QAccessible::Name), QStringLiteral("Import card to free slot…"));
    QVERIFY(importAction->text(QAccessible::Description).contains(QStringLiteral("different free slot")));
    QTest::keyClick(window, Qt::Key_Tab);
    QTRY_VERIFY(visibleFocus(create));
    const auto *accessible = QAccessible::queryAccessibleInterface(create);
    QVERIFY(accessible);
    QCOMPARE(accessible->role(), QAccessible::Button);
    QCOMPARE(accessible->text(QAccessible::Name), QStringLiteral("Create card"));
    QVERIFY(!accessible->text(QAccessible::Description).isEmpty());
    QTRY_VERIFY(window->contentItem()->boundingRect().contains(create->mapRectToScene(create->boundingRect())));
    QTest::keyClick(window, Qt::Key_Tab);
    QTRY_VERIFY(visibleFocus(importSave));
    QTest::keyClick(window, Qt::Key_Backtab);
    QTRY_VERIFY(visibleFocus(create));

    auto *viewport = item(window, "homeView");
    QVERIFY(viewport);
    const auto resultInView = [&](QQuickItem *button) {
        const auto clip = viewport->boundingRect();
        return visibleFocus(button, viewport) && feedback->isVisible() && feedback->height() > 0
            && clip.contains(button->mapRectToItem(viewport, button->boundingRect()))
            && clip.contains(feedback->mapRectToItem(viewport, feedback->boundingRect()));
    };
    QList<QByteArray> created;
    for (int slot : {1, 3}) {
        QTest::keyClick(window, Qt::Key_Space);
        QTRY_VERIFY(window->property("setupFeedback").toString().startsWith(QStringLiteral("Created card %1.").arg(slot)));
        QTRY_VERIFY(resultInView(create));
        QCOMPARE(feedback->property("text").toString(), window->property("setupFeedback").toString());

        const auto bytes = readCard(slot);
        QCOMPARE(bytes.size(), 32 * 1024);
        const auto id = bytes.mid(0x20, 32);
        for (int copy : {0x60, 0x80, 0xc0})
            QCOMPARE(bytes.mid(copy, id.size()), id);
        QVERIFY(id.at(25) & 1);
        QCOMPARE(id.at(26), char(1));
        quint16 checksum = 0;
        for (int offset = 0; offset < 28; offset += 2)
            checksum += qFromBigEndian<quint16>(id.constData() + offset);
        QCOMPARE(qFromBigEndian<quint16>(id.constData() + 28), checksum);
        QCOMPARE(qFromBigEndian<quint16>(id.constData() + 30), quint16(0xfff2 - checksum));
        // The two allocation tables agree, with all 123 data blocks free and 16 empty notes.
        QCOMPARE(bytes.mid(0x200, 0x100), bytes.mid(0x100, 0x100));
        QCOMPARE(quint8(bytes.at(0x101)), quint8(123 * 3 % 256));
        QCOMPARE(bytes.mid(0x10a, 246), QByteArray::fromHex("0003").repeated(123));
        QCOMPARE(bytes.mid(0x300, 16 * 32), QByteArray(16 * 32, '\0'));
        created.append(bytes);
    }
    QVERIFY(created[0].mid(0x28, 8) != created[1].mid(0x28, 8));

    QTest::keyClick(window, Qt::Key_Space);
    QTRY_VERIFY(window->property("setupFeedback").toString().contains(QStringLiteral("No unused card")));
    QTRY_VERIFY(resultInView(create));
    QCOMPARE(paks.entryList({QStringLiteral("*.mpk")}, QDir::Files).size(), 4);
    // With feedback visible the next action must still be reachable.
    QTest::keyClick(window, Qt::Key_Tab);
    QTRY_VERIFY(visibleFocus(importSave, viewport));
    auto *hint = item(window, "importSaveHint");
    const auto *importSaveAction = QAccessible::queryAccessibleInterface(importSave);
    QVERIFY(hint && importSaveAction);
    const auto hintText = hint->property("text").toString();
    QVERIFY(hintText.contains(QStringLiteral("creates a missing save")));
    QVERIFY(hintText.contains(QStringLiteral("asks before replacing")));
    QVERIFY(importSaveAction->text(QAccessible::Description).contains(hintText));
    const auto hintInView = [&] {
        return visibleFocus(importSave, viewport) && hint->isVisible() && hint->height() > 0
            && viewport->boundingRect().contains(hint->mapRectToItem(viewport, hint->boundingRect()));
    };
    QTRY_VERIFY(hintInView());
    QTest::keyClick(window, Qt::Key_Tab);
    auto *openPaused = item(window, "openPausedButton");
    QVERIFY(openPaused);
    QTRY_VERIFY(visibleFocus(openPaused, viewport));
    QTest::keyClick(window, Qt::Key_Backtab);
    QTRY_VERIFY(hintInView());
    QTest::keyClick(window, Qt::Key_Backtab);
    QTRY_VERIFY(resultInView(create));
    // All numbered slots are full. The default picker must still offer
    // verified history and restore it to the bound game, not a free slot.
    // Known release identity only. The card and owner are test fixtures.
    const auto game = QByteArray::fromHex("0c8036b2176228e8a9fdfced918799b073c755ab5aa76b93dd056245c1c36fbe");
    const auto stem = paks.filePath(QString::fromLatin1(game.toHex()));
    const auto active = stem + QStringLiteral(".mpk");
    const QDir history(active + QStringLiteral(".previous"));
    QVERIFY(QDir().mkpath(history.path()));
    const auto digest = QCryptographicHash::hash(created[0], QCryptographicHash::Sha256).toHex();
    const auto name = QStringLiteral("pinch64-%1.raw").arg(QString::fromLatin1(digest));
    const auto retained = history.filePath(name);
    QVERIFY(QFile::copy(cardName(1), retained));
    QFile owner(stem + QStringLiteral(".owner"));
    const auto binding = QByteArray("Pinch64 game card 1\n") + game + created[0].mid(0x20, 32);
    QVERIFY(owner.open(QIODevice::WriteOnly | QIODevice::NewOnly));
    QCOMPARE(owner.write(binding), binding.size());
    owner.close();

    auto *picker = window->findChild<QObject *>(QStringLiteral("cardPicker"));
    QVERIFY(picker);
    QCOMPARE(picker->property("acceptLabel").toString(), QStringLiteral("Copy to free slot"));
    QVERIFY(!picker->property("title").toString().contains(QStringLiteral("restore"), Qt::CaseInsensitive));
    QVERIFY(picker->setProperty("selectedFile", QUrl::fromLocalFile(retained)));
    QTest::keyClick(window, Qt::Key_Backtab);
    QTRY_VERIFY(visibleFocus(importCard));
    QTest::keyClick(window, Qt::Key_Space);
    QTRY_VERIFY(pickerReady(window, picker));
    auto *filter = picker->property("selectedNameFilter").value<QObject *>();
    QVERIFY(filter);
    const auto patterns = filter->property("globs").toStringList();
    QVERIFY(QDir::match(patterns, name));
    QVERIFY(QDir::match(patterns, QStringLiteral("card.mpk")));
    QVERIFY(QMetaObject::invokeMethod(picker, "accept"));
    // A test display without a window manager may leave no active
    // window after the picker closes. Let the player restore item focus.
    QTRY_VERIFY(!picker->property("visible").toBool());
    window->requestActivate();
    QVERIFY(QTest::qWaitForWindowActive(window));
    QTRY_VERIFY(visibleFocus(importCard));
    QTRY_VERIFY(window->property("setupFeedback").toString().startsWith(QStringLiteral("Restored this game’s card.")));
    QTRY_VERIFY2(resultInView(importCard), qPrintable(QStringLiteral("viewport %1, action top %2, feedback bottom %3")
        .arg(viewport->height()).arg(importCard->mapToItem(viewport, QPointF()).y())
        .arg(feedback->mapRectToItem(viewport, feedback->boundingRect()).bottom())));
    // Reflow the same result without relying on another focus change.
    const auto narrowWidth = feedback->width();
    window->resize(720, 480);
    QTRY_VERIFY(feedback->width() > narrowWidth);
    QTRY_VERIFY(resultInView(importCard));
    window->resize(420, 400);
    QTRY_COMPARE(feedback->width(), narrowWidth);
    QTRY_VERIFY(resultInView(importCard));
    for (const auto &path : {active, retained}) {
        QFile file(path);
        QVERIFY(file.open(QIODevice::ReadOnly));
        QCOMPARE(file.readAll(), created[0]);
    }

    // With all slots occupied, a retained generation can be returned to
    // the bound game card without changing any controller assignments.
    auto current = created[0];
    current[0x700] = 0x42;
    QFile occupied(active);
    QVERIFY(occupied.open(QIODevice::WriteOnly));
    QCOMPARE(occupied.write(current), current.size());
    occupied.close();
    auto *restore = item(window, "restoreCardButton");
    auto *restorePicker = window->findChild<QObject *>(QStringLiteral("restoreCardPicker"));
    auto *confirm = window->findChild<QObject *>(QStringLiteral("recoveryConfirmDialog"));
    auto *cancel = item(window, "cancelRecoveryButton");
    auto *replace = item(window, "replaceRecoveryButton");
    QVERIFY(restore && restorePicker && confirm && cancel && replace);
    for (auto *action : {restore, importCard, importSave}) {
        QVERIFY(action->width() <= action->parentItem()->width());
        QVERIFY(action->height() >= action->property("implicitContentHeight").toReal());
    }
    const auto choosePrevious = [&](bool keyboard, bool missing = false) {
        QString firstDescription;
        QObject scope;
        connect(cancel, &QQuickItem::activeFocusChanged, &scope, [&](bool focused) {
            if (focused && firstDescription.isNull()) {
                const auto *action = QAccessible::queryAccessibleInterface(cancel);
                firstDescription = action ? action->text(QAccessible::Description) : QStringLiteral("");
            }
        });
        QVERIFY(restorePicker->setProperty("selectedFile", QUrl::fromLocalFile(retained)));
        if (keyboard)
            QTest::keyClick(window, Qt::Key_Return);
        else
            press(restore);
        QTRY_VERIFY(pickerReady(window, restorePicker));
        QVERIFY(QMetaObject::invokeMethod(restorePicker, "accept"));
        QTRY_VERIFY(!restorePicker->property("visible").toBool());
        window->requestActivate();
        QVERIFY(QTest::qWaitForWindowActive(window));
        QTRY_COMPARE(player.pending(), PlayerModel::ConfirmingRecovery);
        QTRY_VERIFY(confirm->property("opened").toBool() && visibleFocus(cancel));
        const auto *destination = item(window, "recoveryConfirmationDestination");
        const auto *source = item(window, "recoveryConfirmationSource");
        QVERIFY(destination && source);
        const auto *card = item(window, "recoveryConfirmationCard");
        QVERIFY(card);
        QTRY_COMPARE(card->property("text").toString(), QStringLiteral("Game card for Free64Doom v0.23"));
        QVERIFY(destination->property("text").toString().contains(QDir::toNativeSeparators(active)));
        QVERIFY(source->property("text").toString().contains(QDir::toNativeSeparators(retained)));
        const auto *action = QAccessible::queryAccessibleInterface(cancel);
        QVERIFY(action);
        QCOMPARE(firstDescription, action->text(QAccessible::Description));
        verifyRecoveryDescriptions(window, cancel, replace, QStringLiteral("Game card for Free64Doom v0.23"),
                                   missing ? QStringLiteral("This card is missing.")
                                           : QStringLiteral("This restores the entire Controller Pak"));
        for (auto *button : {cancel, replace})
            QTRY_VERIFY(window->contentItem()->boundingRect().contains(button->mapRectToScene(button->boundingRect())));
    };
    choosePrevious(false);
    auto *details = item(window, "recoveryDetails");
    auto *to = item(window, "recoveryConfirmationDestination");
    QVERIFY(details && to);
    QTRY_VERIFY(details->height() > 0);
    auto *target = item(window, "recoveryConfirmationCard");
    auto *cancelLabel = cancel->property("contentItem").value<QQuickItem *>();
    QVERIFY(target && cancelLabel);
    QTRY_VERIFY(details->boundingRect().contains(target->mapRectToItem(details, target->boundingRect())));
    QTRY_COMPARE(cancelLabel->property("lineCount").toInt(), 1);
    const auto endOfPath = [&] { return to->mapRectToItem(details, to->boundingRect()).bottom(); };
    QTRY_VERIFY(endOfPath() > details->height());
    for (int step = 0; step < 80 && endOfPath() > details->height(); ++step)
        player.controllerCommand(PlayerModel::ScrollDown);
    QTRY_VERIFY(endOfPath() <= details->height() + 1);
    QVERIFY(visibleFocus(cancel));
    player.controllerCommand(PlayerModel::ScrollUp);
    QTRY_VERIFY(endOfPath() > details->height());
    player.controllerCommand(PlayerModel::TogglePause);
    QTRY_COMPARE(player.pending(), PlayerModel::None);
    QTRY_VERIFY(visibleFocus(restore));
    QVERIFY(occupied.open(QIODevice::ReadOnly));
    QCOMPARE(occupied.readAll(), current);
    occupied.close();

    choosePrevious(true);
    QTRY_VERIFY(replace->isEnabled());
    player.controllerCommand(PlayerModel::NextControl);
    QTRY_VERIFY(visibleFocus(replace));
    player.controllerCommand(PlayerModel::ActivateControl);
    QTRY_COMPARE(player.pending(), PlayerModel::None);
    QTRY_VERIFY(player.recoveryFeedback().startsWith(QStringLiteral("Previous Controller Pak restored.")));
    QVERIFY(player.recoveryFeedback().contains(QStringLiteral("Free64Doom v0.23")));
    const auto previousHash = QCryptographicHash::hash(current, QCryptographicHash::Sha256).toHex();
    QFile previous(history.filePath(QStringLiteral("pinch64-%1.raw").arg(QString::fromLatin1(previousHash))));
    QVERIFY(previous.open(QIODevice::ReadOnly));
    QCOMPARE(previous.readAll(), current);
    QVERIFY(owner.open(QIODevice::ReadOnly));
    QCOMPARE(owner.readAll(), binding);
    for (const auto &path : {active, retained}) {
        QFile file(path);
        QVERIFY(file.open(QIODevice::ReadOnly));
        QCOMPARE(file.readAll(), created[0]);
    }
    // Restore a missing game card directly from its own retained history.
    QVERIFY(QFile::remove(active));
    for (auto *action : {cancel, replace}) {
        choosePrevious(false, true);
        QVERIFY(player.restoringMissingCard());
        QVERIFY(!QFile::exists(active));
        QTRY_VERIFY(action->isEnabled());
        press(action);
        QTRY_COMPARE(player.pending(), PlayerModel::None);
        if (action == cancel) {
            QVERIFY(!QFile::exists(active));
            QTRY_VERIFY(visibleFocus(restore));
        }
    }
    QVERIFY(player.recoveryFeedback().contains(QStringLiteral("Free64Doom v0.23")));
    for (const auto &path : {active, retained}) {
        QFile file(path);
        QVERIFY(file.open(QIODevice::ReadOnly));
        QCOMPARE(file.readAll(), created[0]);
    }

    // A missing card restored from Copy saves uses the same release
    // label, even after the picker path is cleared on completion.
    const QDir copy(profile.filePath(QStringLiteral("Pinch64-copy-1")));
    QVERIFY(QDir().mkpath(copy.path()));
    const auto fileName = QFileInfo(active).fileName();
    const auto exported = copy.filePath(fileName);
    QVERIFY(QFile::copy(active, exported));
    QFile receipt(copy.filePath(QStringLiteral("complete.sha256")));
    QVERIFY(receipt.open(QIODevice::WriteOnly | QIODevice::NewOnly));
    const auto manifest = QByteArray("Pinch64 copy 2\n") + receiptEntry(created[0], fileName) + "end\n";
    QCOMPARE(receipt.write(manifest), manifest.size());
    receipt.close();
    QVERIFY(QFile::remove(active));
    QVERIFY(player.recoverCard(QUrl::fromLocalFile(exported)));
    QTRY_COMPARE(player.pending(), PlayerModel::ConfirmingRecovery);
    QVERIFY(player.restoringMissingCard());
    QCOMPARE(player.recoveryCardName(), QStringLiteral("Game card for Free64Doom v0.23"));
    QTRY_VERIFY(replace->isEnabled());
    press(replace);
    QTRY_COMPARE(player.pending(), PlayerModel::None);
    QVERIFY(player.recoverySourcePath().isEmpty());
    QVERIFY(player.recoveryFeedback().contains(QStringLiteral("Free64Doom v0.23")));
    QVERIFY(occupied.open(QIODevice::ReadOnly));
    QCOMPARE(occupied.readAll(), created[0]);
    occupied.close();
    QCOMPARE(readCard(1), created[0]);
    QCOMPARE(readCard(2), existingSecond);
    QCOMPARE(readCard(3), created[1]);
    QCOMPARE(readCard(4), existingFourth);
    QCOMPARE(player.requestedPaks(), requested);
    QCOMPARE(player.sessionPaks(), overrides);
    QCOMPARE(player.cards(), assigned);
}

void Workflow::refuseCartridgeSaveAsCard()
{
    QTemporaryDir profile;
    QTemporaryDir sources;
    QVERIFY(profile.isValid() && sources.isValid());
    PlayerModel player(profile.path(), {});
    QVERIFY(player.ready());

    const QByteArray sram(32 * 1024, char(0x51));
    const auto saveName = QString(64, QLatin1Char('a')) + QStringLiteral(".sav");
    const auto digest = QCryptographicHash::hash(sram, QCryptographicHash::Sha256).toHex();
    const auto previous = sources.filePath(saveName + QStringLiteral(".previous"));
    QVERIFY(QDir().mkpath(previous));
    const auto rawName = QStringLiteral("pinch64-%1.raw").arg(QString::fromLatin1(digest));
    const auto readBytes = [](const QString &path) {
        QFile file(path);
        return file.open(QIODevice::ReadOnly) ? file.readAll() : QByteArray{};
    };
    const QDir paks(profile.filePath(QStringLiteral("paks")));
    for (const auto &path : {QDir(previous).filePath(rawName), sources.filePath(saveName)}) {
        QFile source(path);
        QVERIFY(source.open(QIODevice::WriteOnly | QIODevice::NewOnly));
        QCOMPARE(source.write(sram), sram.size());
        source.close();

        const auto message = player.importCard(QUrl::fromLocalFile(path));
        QVERIFY2(message.contains(QStringLiteral("Import cartridge save")), qPrintable(message));
        QCOMPARE(readBytes(path), sram);
        QVERIFY(paks.entryList({QStringLiteral("*.mpk")}, QDir::Files).isEmpty());
    }

    PlayerModel sourcePlayer(sources.path(), {});
    QVERIFY(sourcePlayer.ready());
    QVERIFY(sourcePlayer.createCard().startsWith(QStringLiteral("Created card 1.")));
    const auto rawCard = sources.filePath(QStringLiteral("standalone.raw"));
    const auto formattedCard = sources.filePath(QStringLiteral("paks/controller-1.mpk"));
    QVERIFY(QFile::copy(formattedCard, rawCard));
    const auto card = readBytes(rawCard);
    QCOMPARE(card.size(), 32 * 1024);
    const auto message = player.importCard(QUrl::fromLocalFile(rawCard));
    QVERIFY2(message.startsWith(QStringLiteral("Copied to card 1.")), qPrintable(message));
    QCOMPARE(readBytes(paks.filePath(QStringLiteral("controller-1.mpk"))), card);
    QCOMPARE(readBytes(rawCard), card);
}

void Workflow::importRecoverySave()
{
    if (QQuickStyle::name() != QStringLiteral("Basic"))
        QQuickStyle::setStyle(QStringLiteral("Basic"));
    QTemporaryDir profile;
    QTemporaryDir recovery;
    QVERIFY(profile.isValid() && recovery.isValid());
    qputenv("SDL_AUDIO_DRIVER", "disk");
    qputenv("SDL_AUDIO_DISK_OUTPUT_FILE", QFile::encodeName(profile.filePath(QStringLiteral("playback.raw"))));

    // Give the picker its own game library. With a large build tree the
    // XCB dialog can still be listing subdirectories when the test accepts.
    QTemporaryDir games;
    QVERIFY(games.isValid());
    const QFileInfo raw(QString::fromLocal8Bit(qgetenv("PINCH64_QT_FIXTURE")));
    const QFileInfo zip(QString::fromLocal8Bit(qgetenv("PINCH64_QT_ZIP_FIXTURE")));
    const auto fixture = QUrl::fromLocalFile(games.filePath(raw.fileName()));
    const auto alternate = fixture.resolved(QUrl(QStringLiteral("alternate.z64")));
    const auto archive = QUrl::fromLocalFile(games.filePath(zip.fileName()));
    QVERIFY(QFile::copy(raw.filePath(), fixture.toLocalFile()));
    QVERIFY(QFile::copy(raw.dir().filePath(alternate.fileName()), alternate.toLocalFile()));
    QVERIFY(QFile::copy(zip.filePath(), archive.toLocalFile()));
    const auto readBytes = [](const QString &path) {
        QFile file(path);
        return file.open(QIODevice::ReadOnly) ? file.readAll() : QByteArray{};
    };
    const auto rom = readBytes(fixture.toLocalFile());
    QVERIFY(!rom.isEmpty());
    const auto digest = QCryptographicHash::hash(rom, QCryptographicHash::Sha256).toHex();
    const auto saveName = QString::fromLatin1(digest) + QStringLiteral(".sav");
    const QDir saves(profile.filePath(QStringLiteral("saves")));
    const auto savePath = saves.absoluteFilePath(saveName);
    const auto nativeSavePath = QDir::toNativeSeparators(savePath);
    const QDir copy(recovery.filePath(QStringLiteral("Pinch64-copy-1")));
    QVERIFY(QDir().mkpath(copy.path()));
    QFile source(copy.filePath(saveName));
    QByteArray original(32 * 1024, char(0x5a));
    original.replace(0, 4, QByteArray::fromHex("0000002a"));
    QVERIFY(source.open(QIODevice::WriteOnly | QIODevice::NewOnly));
    QCOMPARE(source.write(original), original.size());
    source.close();
    QFile receipt(copy.filePath(QStringLiteral("complete.sha256")));
    const auto expectedReceipt = QByteArray("Pinch64 copy 2\n") + receiptEntry(original, saveName) + "end\n";
    QVERIFY(receipt.open(QIODevice::WriteOnly | QIODevice::NewOnly));
    QCOMPARE(receipt.write(expectedReceipt), expectedReceipt.size());
    receipt.close();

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
    auto *open = item(window, "openGameButton");
    auto *setup = item(window, "gameSetupButton");
    auto *importSave = item(window, "importSaveButton");
    auto *notice = item(window, "recoveryNotice");
    auto *sourcePicker = window->findChild<QObject *>(QStringLiteral("recoveryPicker"));
    auto *recoveryGamePicker = window->findChild<QObject *>(QStringLiteral("recoveryGamePicker"));
    auto *chooser = window->findChild<QObject *>(QStringLiteral("archiveDialog"));
    auto *archiveGames = item(window, "archiveGames");
    QVERIFY(open && setup && importSave && notice && sourcePicker && recoveryGamePicker && chooser && archiveGames);
    press(setup);
    QTRY_VERIFY(importSave->isVisible());

    const auto waitForPlayer = [&] {
        if (QGuiApplication::platformName() == QStringLiteral("offscreen"))
            window->requestActivate();
        QTRY_COMPARE(QGuiApplication::focusWindow(), window);
    };
    const auto selectRecoveryGame = [&](const QUrl &game) {
        QVERIFY(sourcePicker->setProperty("selectedFile", QUrl::fromLocalFile(source.fileName())));
        QVERIFY(recoveryGamePicker->setProperty("selectedFile", game));
        press(importSave);
        QTRY_VERIFY(pickerReady(window, sourcePicker));
        // Accept opens the next dialog immediately. Its predecessor can
        // still have focus while the new popup is becoming visible.
        const QPointer<QWindow> first = QGuiApplication::focusWindow();
        QVERIFY(QMetaObject::invokeMethod(sourcePicker, "accept"));
        QTRY_VERIFY(pickerReady(window, recoveryGamePicker, first.data()));
        QVERIFY(QMetaObject::invokeMethod(recoveryGamePicker, "accept"));
        waitForPlayer();
    };

    selectRecoveryGame(alternate);
    QTRY_VERIFY(player.recoveryFeedback().startsWith(QStringLiteral("Choose the matching")));
    QCOMPARE(player.phase(), PlayerModel::Home);
    QVERIFY(saves.entryList({QStringLiteral("*.sav")}, QDir::Files).isEmpty());

    selectRecoveryGame(archive);
    QTRY_COMPARE(player.pending(), PlayerModel::Choosing);
    QTRY_VERIFY(chooser->property("visible").toBool() && archiveGames->hasActiveFocus());
    QTest::keyClick(window, Qt::Key_Escape);
    QTRY_COMPARE(player.pending(), PlayerModel::None);
    QTRY_VERIFY(!chooser->property("visible").toBool());
    QCOMPARE(player.phase(), PlayerModel::Home);
    QVERIFY(player.recoveryFeedback().isEmpty());
    QVERIFY(!notice->isVisible());
    QTRY_VERIFY(visibleFocus(importSave));
    QTest::keyClick(window, Qt::Key_Space);
    QTRY_VERIFY(pickerReady(window, sourcePicker));
    QVERIFY(QMetaObject::invokeMethod(sourcePicker, "reject"));
    waitForPlayer();
    QTRY_VERIFY(visibleFocus(importSave));
    QVERIFY(!QFile::exists(savePath));
    QCOMPARE(readBytes(source.fileName()), original);
    QCOMPARE(readBytes(receipt.fileName()), expectedReceipt);

    // An edited save still has the matching name and size.
    auto corrupted = original;
    corrupted[4] = 0x35;
    QVERIFY(source.open(QIODevice::WriteOnly));
    QCOMPARE(source.write(corrupted), original.size());
    source.close();
    selectRecoveryGame(fixture);
    QTRY_VERIFY(player.recoveryFeedback().startsWith(QStringLiteral("Choose the matching")));
    QCOMPARE(player.phase(), PlayerModel::Home);
    QTRY_VERIFY(notice->isVisible());
    QCOMPARE(notice->property("text").toString(), player.recoveryFeedback());
    QVERIFY(saves.entryList({QStringLiteral("*.sav")}, QDir::Files).isEmpty());
    QCOMPARE(readBytes(source.fileName()), corrupted);
    QCOMPARE(readBytes(receipt.fileName()), expectedReceipt);
    QVERIFY(source.open(QIODevice::WriteOnly));
    QCOMPARE(source.write(original), original.size());
    source.close();

    {
        PlayerModel owner(profile.path(), {});
        QVERIFY(owner.ready());
        owner.openPaused(fixture);
        QTRY_COMPARE_WITH_TIMEOUT(owner.phase(), PlayerModel::Paused, 15000);
        QVERIFY(!QFile::exists(savePath));

        selectRecoveryGame(fixture);
        QTRY_VERIFY(player.recoveryFeedback().contains(QStringLiteral("in use"), Qt::CaseInsensitive));
        QCOMPARE(player.phase(), PlayerModel::Home);
        QTRY_VERIFY(notice->isVisible());
        const auto busy = QJsonDocument::fromJson(player.diagnosticReport(window).toUtf8()).object();
        QCOMPARE(busy.value("outcome").toString(), QStringLiteral("error"));
        QCOMPARE(busy.value("failure_category").toString(), QStringLiteral("recovery_in_use"));
        QCOMPARE(busy.value("session").toObject().value("recovery_target").toString(), QStringLiteral("cartridge"));
        const auto feedback = notice->property("text").toString();
        QCOMPARE(feedback, player.recoveryFeedback());
        QVERIFY(!feedback.contains(QStringLiteral("move"), Qt::CaseInsensitive));
        QVERIFY(!feedback.contains(nativeSavePath));
        QVERIFY(!QFile::exists(savePath));
        QCOMPARE(readBytes(source.fileName()), original);
        QCOMPARE(readBytes(receipt.fileName()), expectedReceipt);

        owner.endSession();
        QTRY_COMPARE(owner.phase(), PlayerModel::Home);
    }

    selectRecoveryGame(archive);
    QTRY_COMPARE(player.pending(), PlayerModel::Choosing);
    QTRY_VERIFY(chooser->property("visible").toBool() && archiveGames->hasActiveFocus());
    QCOMPARE(player.archiveGames(), (QStringList{QStringLiteral("alternate.z64"), QStringLiteral("fill-input.z64")}));
    QTest::keyClick(window, Qt::Key_Down);
    QTest::keyClick(window, Qt::Key_Down);
    QTRY_COMPARE(archiveGames->property("currentIndex").toInt(), 1);
    press(item(window, "openArchiveGame"));
    QTRY_VERIFY(player.recoveryFeedback().startsWith(QStringLiteral("Cartridge save imported")));
    QCOMPARE(player.phase(), PlayerModel::Home);
    QTRY_VERIFY(notice->isVisible());
    QCOMPARE(notice->property("text").toString(), player.recoveryFeedback());
    QCOMPARE(readBytes(savePath), original);
    QCOMPARE(readBytes(source.fileName()), original);

    auto *picker = window->findChild<QObject *>(QStringLiteral("gamePicker"));
    QVERIFY(picker && picker->setProperty("selectedFile", fixture));
    press(open);
    QTRY_VERIFY(pickerReady(window, picker));
    QVERIFY(QMetaObject::invokeMethod(picker, "accept"));
    waitForPlayer();
    QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Playing, 15000);
    auto advanced = original;
    advanced[3] = 0x2b; // The authored guest increments its first SRAM word at boot.
    QTRY_COMPARE(readBytes(savePath), advanced);
    auto *view = item(window, "gameView");
    QVERIFY(view);
    QTRY_VERIFY(view->hasActiveFocus());
    QTest::keyClick(window, Qt::Key_Escape);
    QTRY_COMPARE(player.phase(), PlayerModel::Paused);
    press(item(window, "returnButton"));
    QTRY_COMPARE(player.phase(), PlayerModel::Home);
    QTRY_VERIFY(importSave->isVisible());

    // A valid occupied save requires a separate decision. Cancel is the
    // default, even when the game was selected from a multi-member ZIP.
    auto *confirm = window->findChild<QObject *>(QStringLiteral("recoveryConfirmDialog"));
    auto *cancel = item(window, "cancelRecoveryButton");
    auto *replace = item(window, "replaceRecoveryButton");
    QVERIFY(confirm && cancel && replace);
    const auto checkChoice = [&] {
        QTRY_COMPARE(player.pending(), PlayerModel::ConfirmingRecovery);
        QTRY_VERIFY(confirm->property("opened").toBool() && cancel->hasActiveFocus());
        QCOMPARE(player.phase(), PlayerModel::Home);
        const auto *from = item(window, "recoveryConfirmationSource");
        const auto *to = item(window, "recoveryConfirmationDestination");
        QVERIFY(from && to);
        QVERIFY(from->property("text").toString().contains(QDir::toNativeSeparators(source.fileName())));
        QVERIFY(to->property("text").toString().contains(nativeSavePath));
        verifyRecoveryDescriptions(window, cancel, replace, fixture.fileName(),
                                   QStringLiteral("If the saves differ"));
        const auto *warning = item(window, "recoveryConfirmationWarning");
        QVERIFY(warning);
        const auto text = warning->property("text").toString();
        QVERIFY(text.contains(QStringLiteral("Later saves can remove")));
        const auto steps = text.split(QStringLiteral("After importing a .raw from history"));
        QCOMPARE(steps.size(), 2);
        for (const auto &step : steps) {
            QVERIFY(step.contains(QStringLiteral("Open paused")));
            QVERIFY(step.contains(QStringLiteral("Copy saves")));
        }
        QVERIFY(steps.last().contains(QStringLiteral("before playing")));
        QCOMPARE(readBytes(source.fileName()), original);
        QCOMPARE(readBytes(receipt.fileName()), expectedReceipt);
    };
    selectRecoveryGame(fixture);
    checkChoice();
    QTest::keyClick(window, Qt::Key_Escape);
    QTRY_COMPARE(player.pending(), PlayerModel::None);
    QTRY_VERIFY(!confirm->property("visible").toBool());
    QCOMPARE(readBytes(savePath), advanced);
    QVERIFY(player.recoveryFeedback().isEmpty());

    // A concurrent edit after the choice appears invalidates the decision.
    selectRecoveryGame(fixture);
    checkChoice();
    auto competing = advanced;
    competing[3] = 0x51;
    QFile edited(savePath);
    QVERIFY(edited.open(QIODevice::WriteOnly));
    QCOMPARE(edited.write(competing), competing.size());
    edited.close();
    QTRY_VERIFY(replace->isEnabled());
    // Model a close request during the write. Failure must remain visible.
    QVERIFY(window->setProperty("closeAfterReturn", true));
    press(replace);
    QTRY_COMPARE(player.pending(), PlayerModel::None);
    QTRY_VERIFY(!window->property("closeAfterReturn").toBool());
    QVERIFY(window->isVisible());
    QTRY_VERIFY(player.recoveryFeedback().contains(QStringLiteral("changed"), Qt::CaseInsensitive));
    const auto changedReport = QJsonDocument::fromJson(player.diagnosticReport(window).toUtf8()).object();
    QCOMPARE(changedReport.value("failure_category").toString(), QStringLiteral("recovery_changed"));
    QCOMPARE(readBytes(savePath), competing);

    // Acquire the writer only after the user has chosen both files.
    selectRecoveryGame(fixture);
    checkChoice();
    {
        PlayerModel owner(profile.path(), {});
        QVERIFY(owner.ready());
        owner.openPaused(fixture);
        QTRY_COMPARE_WITH_TIMEOUT(owner.phase(), PlayerModel::Paused, 15000);
        QTRY_VERIFY(replace->isEnabled());
        press(replace);
        QTRY_VERIFY(player.recoveryFeedback().contains(QStringLiteral("in use"), Qt::CaseInsensitive));
        QCOMPARE(readBytes(savePath), competing);
        owner.endSession();
        QTRY_COMPARE(owner.phase(), PlayerModel::Home);
    }

    selectRecoveryGame(archive);
    QTRY_COMPARE(player.pending(), PlayerModel::Choosing);
    QTRY_VERIFY(chooser->property("visible").toBool() && archiveGames->hasActiveFocus());
    QTest::keyClick(window, Qt::Key_Down);
    QTest::keyClick(window, Qt::Key_Down);
    QTRY_COMPARE(archiveGames->property("currentIndex").toInt(), 1);
    press(item(window, "openArchiveGame"));
    checkChoice();
    QTRY_VERIFY(replace->isEnabled());
    press(replace);
    QTRY_VERIFY(player.recoveryFeedback().startsWith(QStringLiteral("Cartridge save imported")));
    const QDir history(savePath + QStringLiteral(".previous"));
    const auto retained = [&](const QByteArray &bytes) {
        const auto hash = QCryptographicHash::hash(bytes, QCryptographicHash::Sha256).toHex();
        return history.filePath(QStringLiteral("pinch64-%1.raw").arg(QString::fromLatin1(hash)));
    };
    QCOMPARE(readBytes(retained(competing)), competing);
    QCOMPARE(readBytes(savePath), original);
    QCOMPARE(readBytes(source.fileName()), original);
    QCOMPARE(readBytes(receipt.fileName()), expectedReceipt);

    // A fresh machine must increment the recovered 42 to 43, not 81 to 82.
    player.openGame(fixture);
    QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Playing, 15000);
    QTRY_COMPARE(readBytes(savePath), advanced);
    QTRY_VERIFY(view->hasActiveFocus());
    QTest::keyClick(window, Qt::Key_Escape);
    QTRY_COMPARE(player.phase(), PlayerModel::Paused);
    press(item(window, "returnButton"));
    QTRY_COMPARE(player.phase(), PlayerModel::Home);

    // The selected generation can itself rotate out of history after play.
    source.setFileName(retained(original));
    QCOMPARE(readBytes(source.fileName()), original);
    selectRecoveryGame(fixture);
    checkChoice();
    press(cancel);
    QTRY_COMPARE(player.pending(), PlayerModel::None);
    QTRY_VERIFY(!confirm->property("visible").toBool());
    QCOMPARE(readBytes(savePath), advanced);
    QCOMPARE(readBytes(source.fileName()), original);

    // Exercise the separate missing-save path with the guest's retained copy.
    const auto kept = recovery.filePath(QStringLiteral("kept.sav"));
    QVERIFY(QFile::rename(savePath, kept));
    player.openPaused(fixture);
    QTRY_COMPARE(player.pending(), PlayerModel::None);
    QCOMPARE(player.phase(), PlayerModel::Home);
    QVERIFY(player.problem().contains(QStringLiteral("Import cartridge save")));
    const auto missing = QJsonDocument::fromJson(player.diagnosticReport(nullptr).toUtf8()).object();
    QCOMPARE(missing.value("failure_category").toString(), QStringLiteral("missing_save_with_history"));
    QVERIFY(!QFile::exists(savePath));
    QCOMPARE(readBytes(source.fileName()), original);
    selectRecoveryGame(fixture);
    QTRY_VERIFY(player.recoveryFeedback().startsWith(QStringLiteral("Cartridge save imported")));
    QCOMPARE(readBytes(savePath), original);
    QCOMPARE(readBytes(kept), advanced);
    QCOMPARE(readBytes(source.fileName()), original);

    // Even with an intact retained generation, ordinary boot must
    // refuse a truncated save until the player confirms restoration.
    const auto partial = original.left(13);
    QVERIFY(edited.open(QIODevice::WriteOnly));
    QCOMPARE(edited.write(partial), partial.size());
    edited.close();
    player.openPaused(fixture);
    QTRY_COMPARE(player.pending(), PlayerModel::None);
    QCOMPARE(player.phase(), PlayerModel::Home);
    QVERIFY(player.problem().contains(QStringLiteral("leave it in place")));
    QVERIFY(player.problem().contains(QStringLiteral("Import cartridge save…")));
    QCOMPARE(readBytes(savePath), partial);
    for (bool accept : {false, true}) {
        selectRecoveryGame(fixture);
        QTRY_COMPARE(player.pending(), PlayerModel::ConfirmingRecovery);
        QTRY_VERIFY(visibleFocus(cancel));
        QVERIFY(player.restoringIncomplete());
        QVERIFY(!player.recoveringCard());
        verifyRecoveryDescriptions(window, cancel, replace, fixture.fileName(),
                                   QStringLiteral("The stored cartridge save is incomplete."));
        QCOMPARE(readBytes(savePath), partial);
        QVERIFY(!QFile::exists(retained(partial)));
        if (accept)
            QTRY_VERIFY(replace->isEnabled());
        press(accept ? replace : cancel);
        QTRY_COMPARE(player.pending(), PlayerModel::None);
        if (!accept)
            QCOMPARE(readBytes(savePath), partial);
    }
    QCOMPARE(readBytes(savePath), original);
    QCOMPARE(readBytes(retained(partial)), partial);
    QCOMPARE(readBytes(source.fileName()), original);

    // Older copies have only an empty completion marker.
    QVERIFY(QFile::remove(savePath));
    QVERIFY(receipt.remove());
    QFile legacyMarker(copy.filePath(QStringLiteral("complete")));
    QVERIFY(legacyMarker.open(QIODevice::WriteOnly | QIODevice::NewOnly));
    legacyMarker.close();
    source.setFileName(copy.filePath(saveName));
    selectRecoveryGame(fixture);
    QTRY_VERIFY(player.recoveryFeedback().startsWith(QStringLiteral("Cartridge save imported")));
    QTRY_COMPARE(readBytes(savePath), original);
    QCOMPARE(readBytes(source.fileName()), original);
    QCOMPARE(legacyMarker.size(), 0);
    QCOMPARE(readBytes(fixture.toLocalFile()), rom);

    // Reproduce the close intent left by onClosing during the worker's
    // non-cancellable check, without depending on the filesystem latency.
    QVERIFY(edited.open(QIODevice::WriteOnly));
    QCOMPARE(edited.write(competing), competing.size());
    edited.close();
    QVERIFY(window->setProperty("closeAfterReturn", true));
    QVERIFY(player.recoverSave(fixture, QUrl::fromLocalFile(source.fileName())));
    QTRY_VERIFY(!window->isVisible());
    QCOMPARE(player.pending(), PlayerModel::None);
    QVERIFY(player.recoveryFeedback().isEmpty());
    QCOMPARE(readBytes(savePath), competing);
    QCOMPARE(readBytes(source.fileName()), original);
}

void Workflow::importForeignSave()
{
    if (QQuickStyle::name() != QStringLiteral("Basic"))
        QQuickStyle::setStyle(QStringLiteral("Basic"));
    QTemporaryDir profile;
    QTemporaryDir other;
    QVERIFY(profile.isValid() && other.isValid());
    qputenv("SDL_AUDIO_DRIVER", "disk");
    qputenv("SDL_AUDIO_DISK_OUTPUT_FILE", QFile::encodeName(profile.filePath(QStringLiteral("playback.raw"))));
    const auto fixture = QUrl::fromLocalFile(QString::fromLocal8Bit(qgetenv("PINCH64_QT_FIXTURE")));
    const auto readBytes = [](const QString &path) {
        QFile file(path);
        return file.open(QIODevice::ReadOnly) ? file.readAll() : QByteArray{};
    };
    const auto write = [](const QString &path, const QByteArray &bytes) {
        QFile file(path);
        return file.open(QIODevice::WriteOnly | QIODevice::NewOnly) && file.write(bytes) == bytes.size();
    };
    // Mupen64Plus stores 32-bit SRAM words in host order: reversed bytes on
    // little-endian hosts. The profile keeps cartridge order.
    const auto swapped = [](QByteArray bytes) {
        for (qsizetype i = 0; i + 4 <= bytes.size(); i += 4)
            std::reverse(bytes.begin() + i, bytes.begin() + i + 4);
        return bytes;
    };
    const auto digest = QCryptographicHash::hash(readBytes(fixture.toLocalFile()), QCryptographicHash::Sha256).toHex();
    const auto savePath = QDir(profile.filePath(QStringLiteral("saves")))
                              .absoluteFilePath(QString::fromLatin1(digest) + QStringLiteral(".sav"));
    QByteArray first(32 * 1024, char(0x5a));
    first.replace(0, 4, QByteArray::fromHex("0000002a"));
    QByteArray second(32 * 1024, char(0x3c));
    second.replace(0, 4, QByteArray::fromHex("00000061"));
    const auto sra = other.filePath(QStringLiteral("FILL INPUT.SRA"));
    QVERIFY(write(sra, swapped(first)));
    // Mupen64Plus-Next keeps every medium in one .srm. SRAM starts at 0x20800.
    QByteArray srm(0x48800, char(0xff));
    srm.replace(0x20800, second.size(), swapped(second));
    const auto combined = other.filePath(QStringLiteral("fill-input.srm"));
    QVERIFY(write(combined, srm));

    PlayerModel player(profile.path(), {});
    QVERIFY(player.ready());
    QQmlApplicationEngine engine;
    engine.setInitialProperties({{QStringLiteral("player"), QVariant::fromValue(&player)}});
    engine.loadFromModule(QStringLiteral("Pinch64.Player"), QStringLiteral("Main"));
    QCOMPARE(engine.rootObjects().size(), 1);
    auto *window = qobject_cast<QQuickWindow *>(engine.rootObjects().constFirst());
    QVERIFY(window);
    QVERIFY(QTest::qWaitForWindowExposed(window));
    auto *picker = window->findChild<QObject *>(QStringLiteral("recoveryPicker"));
    QVERIFY(picker);
    const auto filters = picker->property("nameFilters").toStringList().join(QLatin1Char(' '));
    for (const auto *pattern : {"*.eep", "*.sra", "*.fla", "*.srm", "*.SRA"})
        QVERIFY2(filters.contains(QLatin1String(pattern)), pattern);

    // A save for another board is refused before anything is written.
    const auto eeprom = other.filePath(QStringLiteral("fill-input.eep"));
    QVERIFY(write(eeprom, QByteArray(0x800, char(0x11))));
    QVERIFY(player.recoverSave(fixture, QUrl::fromLocalFile(eeprom)));
    QTRY_VERIFY(player.recoveryFeedback().startsWith(QStringLiteral("This save doesn’t fit")));
    QVERIFY(!QFile::exists(savePath));

    // An empty profile takes the converted save without a decision.
    QVERIFY(player.recoverSave(fixture, QUrl::fromLocalFile(sra)));
    QTRY_VERIFY(player.recoveryFeedback().startsWith(QStringLiteral("Cartridge save imported")));
    QCOMPARE(readBytes(savePath), first);
    QCOMPARE(readBytes(sra), swapped(first));

    // An occupied save names the conversion and keeps the stored save.
    auto *confirm = window->findChild<QObject *>(QStringLiteral("recoveryConfirmDialog"));
    auto *replace = item(window, "replaceRecoveryButton");
    QVERIFY(confirm && replace);
    QVERIFY(player.recoverSave(fixture, QUrl::fromLocalFile(combined)));
    QTRY_COMPARE(player.pending(), PlayerModel::ConfirmingRecovery);
    QTRY_VERIFY(confirm->property("opened").toBool());
    QVERIFY(player.recoveringForeignSave());
    const auto *from = item(window, "recoveryConfirmationSource");
    QVERIFY(from);
    const auto label = from->property("text").toString();
    QVERIFY2(label.contains(QStringLiteral("another emulator")), qPrintable(label));
    QVERIFY(label.contains(QDir::toNativeSeparators(combined)));
    QTRY_VERIFY(replace->isEnabled());
    press(replace);
    QTRY_VERIFY(player.recoveryFeedback().startsWith(QStringLiteral("Cartridge save imported")));
    QCOMPARE(readBytes(savePath), second);
    const auto hash = QCryptographicHash::hash(first, QCryptographicHash::Sha256).toHex();
    QCOMPARE(readBytes(QDir(savePath + QStringLiteral(".previous"))
                           .filePath(QStringLiteral("pinch64-%1.raw").arg(QString::fromLatin1(hash)))),
             first);
    QCOMPARE(readBytes(combined), srm);

    // A Mupen64Plus .mpk holds a card per controller. Only cards with saves
    // are copied; a blank card stays out.
    auto *cardPicker = window->findChild<QObject *>(QStringLiteral("cardPicker"));
    QVERIFY(cardPicker);
    QVERIFY(cardPicker->property("nameFilters").toStringList().join(QLatin1Char(' ')).contains(QStringLiteral("*.srm")));
    QByteArray cards(4 * 32 * 1024, '\0');
    cards.replace(32 * 1024, 32 * 1024, QByteArray(32 * 1024, char(0x5a)));
    const auto mpk = other.filePath(QStringLiteral("fill-input.mpk"));
    QVERIFY(write(mpk, cards));
    const auto copied = player.importCard(QUrl::fromLocalFile(mpk));
    QVERIFY2(copied.startsWith(QStringLiteral("Copied controller 2’s card to card 1.")), qPrintable(copied));
    QCOMPARE(readBytes(profile.filePath(QStringLiteral("paks/controller-1.mpk"))), cards.mid(32 * 1024, 32 * 1024));
    const auto blank = other.filePath(QStringLiteral("blank.mpk"));
    QVERIFY(write(blank, QByteArray(4 * 32 * 1024, '\0')));
    const auto none = player.importCard(QUrl::fromLocalFile(blank));
    QVERIFY2(none.contains(QStringLiteral("hold no saves")), qPrintable(none));
    QVERIFY(!QFile::exists(profile.filePath(QStringLiteral("paks/controller-2.mpk"))));
}

void Workflow::endWithExternallyEditedClock()
{
    if (QQuickStyle::name() != QStringLiteral("Basic"))
        QQuickStyle::setStyle(QStringLiteral("Basic"));
    QTemporaryDir profile;
    QVERIFY(profile.isValid());
    qputenv("SDL_AUDIO_DRIVER", "disk");
    qputenv("SDL_AUDIO_DISK_OUTPUT_FILE", QFile::encodeName(profile.filePath(QStringLiteral("playback.raw"))));
    const auto readBytes = [](const QString &path) {
        QFile file(path);
        return file.open(QIODevice::ReadOnly) ? file.readAll() : QByteArray{};
    };
    const auto writeBytes = [](const QString &path, const QByteArray &bytes) {
        QFile file(path);
        return file.open(QIODevice::WriteOnly) && file.write(bytes) == bytes.size() && file.flush();
    };
    // The fixture's header extension, with the Joybus clock bit added.
    auto rom = readBytes(QString::fromLocal8Bit(qgetenv("PINCH64_QT_FIXTURE")));
    QCOMPARE(rom.mid(0x3c, 3), QByteArray("EDE"));
    rom[0x3f] = char(rom[0x3f] | 1);
    const auto game = profile.filePath(QStringLiteral("clock.z64"));
    QVERIFY(writeBytes(game, rom));
    const auto digest = QCryptographicHash::hash(rom, QCryptographicHash::Sha256).toHex();
    const auto clockPath = profile.filePath(QStringLiteral("saves/%1.rtc").arg(QString::fromLatin1(digest)));
    // A clock file whose control block was never written (all ones, as ares
    // leaves it) mounts as zero, so the first field writes it again. A file
    // where its history folder belongs makes that write fail.
    QVERIFY(QDir().mkpath(profile.filePath(QStringLiteral("saves"))));
    QByteArray clockFile(8, char(0xff));
    clockFile += QByteArray(8, '\0');
    clockFile += QByteArray::fromHex("0000121506122601");
    QByteArray written(8, '\0');
    qToBigEndian<quint64>(quint64(QDateTime::currentSecsSinceEpoch()), written.data());
    clockFile += written;
    QVERIFY(writeBytes(clockPath, clockFile));
    const auto history = clockPath + QStringLiteral(".previous");
    QVERIFY(writeBytes(history, QByteArray("not a folder")));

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

    player.openGame(QUrl::fromLocalFile(game));
    QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Playing, 15000);
    // The failed clock write is shown without blocking the session.
    QTRY_VERIFY(player.problem().startsWith(QStringLiteral("Cartridge clock — Save failed.")));
    QVERIFY(player.problem().contains(QStringLiteral("You can keep playing or end the session.")));
    QVERIFY(!player.saveBlocked() && !player.saveConflict() && !player.returnFailed());
    QVERIFY(player.diagnosticReport(window).contains(QStringLiteral("cartridge_clock")));
    QCOMPARE(readBytes(clockPath), clockFile);
    // A change from outside then turns the retry into a conflict, still
    // apart from save conflicts and the play footer.
    QByteArray outside = clockFile;
    outside[8] = 0x22;
    QVERIFY(writeBytes(clockPath, outside));
    QTRY_VERIFY(player.problem().startsWith(QStringLiteral("The cartridge clock file changed outside Pinch64")));
    const auto conflictLines = player.problem().split(QLatin1Char('\n'));
    QCOMPARE(conflictLines.size(), 3);
    QCOMPARE(conflictLines.at(1), QDir::toNativeSeparators(clockPath));
    QVERIFY(conflictLines.at(2).startsWith(QStringLiteral("You can keep playing or end the session.")));
    QVERIFY(!player.saveBlocked() && !player.saveConflict() && !player.returnFailed());
    auto *status = visualItem(window->contentItem(), QStringLiteral("playStatus"));
    QVERIFY(status);
    QCOMPARE(status->property("saveWarning").toString(), QString());
    QCOMPARE(readBytes(clockPath), outside);
    // Once the write can succeed, the problem clears on a following field.
    QVERIFY(QFile::remove(history));
    QVERIFY(QFile::rename(clockPath, clockPath + QStringLiteral(".kept")));
    QTRY_VERIFY(player.problem().isEmpty());
    QCOMPARE(readBytes(clockPath).left(8), QByteArray(8, '\0'));
    QTest::keyClick(window, Qt::Key_Escape);
    QTRY_COMPARE(player.phase(), PlayerModel::Paused);

    // A clock file changed outside Pinch64 is kept, and ending still works.
    const QByteArray external(32, char(0x11));
    QVERIFY(writeBytes(clockPath, external));
    auto *end = item(window, "returnButton");
    QVERIFY(end);
    QCOMPARE(end->property("text").toString(), QStringLiteral("End session"));
    press(end);
    QTRY_COMPARE(player.phase(), PlayerModel::Home);
    QVERIFY(!player.saveBlocked() && !player.saveConflict() && !player.returnFailed());
    QCOMPARE(readBytes(clockPath), external);
}

// WCAG 2.x relative luminance and contrast ratio.
double contrast(const QColor &a, const QColor &b)
{
    const auto luminance = [](const QColor &color) {
        const auto channel = [](double value) {
            return value <= 0.04045 ? value / 12.92 : std::pow((value + 0.055) / 1.055, 2.4);
        };
        return 0.2126 * channel(color.redF()) + 0.7152 * channel(color.greenF()) + 0.0722 * channel(color.blueF());
    };
    const double first = luminance(a);
    const double second = luminance(b);
    return (std::max(first, second) + 0.05) / (std::min(first, second) + 0.05);
}

void Workflow::contrastPalettes_data()
{
    QTest::addColumn<bool>("dark");
    QTest::addColumn<bool>("highContrast");
    QTest::newRow("light") << false << false;
    QTest::newRow("dark") << true << false;
    QTest::newRow("high contrast light") << false << true;
    QTest::newRow("high contrast dark") << true << true;
}

void Workflow::contrastPalettes()
{
    QFETCH(bool, dark);
    QFETCH(bool, highContrast);
    QQmlEngine engine;
    auto *theme = engine.singletonInstance<QObject *>(QStringLiteral("Pinch64.Player"), QStringLiteral("Theme"));
    QVERIFY(theme);
    // CI desktops don't request more contrast; a developer desktop may.
    if (theme->property("highContrast").toBool())
        QSKIP("this desktop requests more contrast");
    QVERIFY(theme->setProperty("dark", dark));
    QVERIFY(theme->setProperty("highContrast", highContrast));
    if (QSysInfo::productType() == QStringLiteral("windows") && highContrast)
        QSKIP("Windows contrast themes use the system palette");
    const auto color = [theme](const char *role) { return theme->property(role).value<QColor>(); };
    // Text needs 4.5:1 normally and 7:1 (WCAG AAA) when more contrast is
    // requested. Focus rings and control outlines need 3:1.
    const double textRatio = highContrast ? 7.0 : 4.5;
    const struct {
        const char *foreground;
        const char *background;
        double minimum;
    } pairs[] = {
        {"text", "background", textRatio}, {"text", "header", textRatio}, {"text", "surface", textRatio},
        {"text", "raised", textRatio}, {"text", "hover", textRatio}, {"secondary", "background", textRatio},
        {"secondary", "header", textRatio}, {"secondary", "surface", textRatio}, {"error", "header", textRatio}, {"error", "background", textRatio},
        {"error", "surface", textRatio}, {"actionText", "action", textRatio}, {"selectionText", "selection", textRatio},
        {"disabledText", "surface", highContrast ? 4.5 : 3.0}, {"focusRing", "surface", 3.0}, {"focusRing", "raised", 3.0},
        {"controlLine", "raised", 3.0}, {"controlLine", "surface", 3.0}, {"action", "surface", 3.0},
    };
    for (const auto &pair : pairs) {
        const auto ratio = contrast(color(pair.foreground), color(pair.background));
        QVERIFY2(ratio >= pair.minimum, qPrintable(QStringLiteral("%1 on %2: %3:1")
            .arg(QLatin1String(pair.foreground), QLatin1String(pair.background)).arg(ratio, 0, 'f', 2)));
    }
}

// Every plural string has finished English forms that differ between one
// and two, and the player resolves them from the compiled translation.
void Workflow::pluralForms()
{
    QFile file(QStringLiteral(PINCH64_PLURALS_TS));
    QVERIFY2(file.open(QIODevice::ReadOnly), qPrintable(file.fileName()));
    QXmlStreamReader xml(&file);
    QString context;
    QString source;
    QStringList forms;
    int messages = 0;
    while (!xml.atEnd()) {
        xml.readNext();
        if (xml.isEndElement() && xml.name() == u"message") {
            ++messages;
            QCOMPARE(forms.size(), 2);
            QVERIFY2(!forms[0].isEmpty() && !forms[1].isEmpty() && forms[0] != forms[1], qPrintable(source));
            const auto c = context.toUtf8();
            const auto text = source.toUtf8();
            QCOMPARE(QCoreApplication::translate(c.constData(), text.constData(), nullptr, 1), forms[0]);
            QCOMPARE(QCoreApplication::translate(c.constData(), text.constData(), nullptr, 2), forms[1]);
        }
        if (!xml.isStartElement())
            continue;
        if (xml.name() == u"message")
            forms.clear();
        else if (xml.name() == u"name")
            context = xml.readElementText();
        else if (xml.name() == u"source")
            source = xml.readElementText();
        else if (xml.name() == u"translation")
            QVERIFY2(xml.attributes().value(u"type").isEmpty(), qPrintable(source + u" is unfinished"));
        else if (xml.name() == u"numerusform")
            forms << xml.readElementText();
    }
    QVERIFY2(!xml.hasError(), qPrintable(xml.errorString()));
    QVERIFY(messages > 0);
}

void Workflow::pseudoLocale_data()
{
    QTest::addColumn<bool>("rtl");
    QTest::addColumn<qreal>("textScale");
    QTest::newRow("long") << false << 1.0;
    QTest::newRow("right-to-left") << true << 1.0;
    QTest::newRow("double text size") << false << 2.0;
}

// Home, play and Pause under a pseudolocale or at double the system text
// size: every visible string comes from a translation, longer or larger text
// stays inside its control and the window, and a right-to-left translation
// mirrors the layout. Removing the translation and restoring the font leave
// the defaults for the cases that follow.
void Workflow::pseudoLocale()
{
    QFETCH(bool, rtl);
    QFETCH(qreal, textScale);
    const bool translated = textScale == 1.0;
    QTemporaryDir profile;
    QVERIFY(profile.isValid());
    qputenv("SDL_AUDIO_DRIVER", "disk");
    qputenv("SDL_AUDIO_DISK_OUTPUT_FILE", QFile::encodeName(profile.filePath(QStringLiteral("audio.raw"))));
    PseudoTranslator translator(rtl ? PseudoTranslator::Direction::RightToLeft
                                    : PseudoTranslator::Direction::LeftToRight);
    if (translated)
        QVERIFY(QCoreApplication::installTranslator(&translator));
    QCOMPARE(QGuiApplication::layoutDirection(), rtl ? Qt::RightToLeft : Qt::LeftToRight);
    // The player sizes all text from the application font, which follows
    // the system text size.
    const auto systemFont = QGuiApplication::font();
    QVERIFY(systemFont.pointSizeF() > 0);
    auto restoreFont = qScopeGuard([&] { QGuiApplication::setFont(systemFont); });
    auto largeFont = systemFont;
    largeFont.setPointSizeF(systemFont.pointSizeF() * textScale);
    QGuiApplication::setFont(largeFont);
    {
        PlayerModel player(profile.path(), {});
        QVERIFY(player.ready());
        QQmlApplicationEngine engine;
        engine.setInitialProperties({{QStringLiteral("player"), QVariant::fromValue(&player)}});
        engine.loadFromModule(QStringLiteral("Pinch64.Player"), QStringLiteral("Main"));
        QCOMPARE(engine.rootObjects().size(), 1);
        auto *window = qobject_cast<QQuickWindow *>(engine.rootObjects().constFirst());
        QVERIFY(window);
        QVERIFY(QTest::qWaitForWindowExposed(window));
        const QStringList data{QStringLiteral("Pinch64")};
        auto problems = localeProblems(window, data, translated);
        QVERIFY2(problems.isEmpty(), qPrintable(problems.join(u'\n')));
        auto *open = item(window, "openGameButton");
        auto *setup = item(window, "gameSetupButton");
        QVERIFY(open && setup);
        QCOMPARE(open->mapToScene({}).x() > setup->mapToScene({}).x(), rtl);
        // A file dialog reads its patterns from the end of each filter.
        // Translations must not reach them.
        static const QRegularExpression filter(QStringLiteral(
            "^(.*)\\(([a-zA-Z0-9_.,*? +;#\\-\\[\\]@\\{\\}/!<>\\$%&=^~:\\|]*)\\)$"));
        for (const auto *name : {"gamePicker", "cardPicker", "restoreCardPicker", "recoveryPicker",
                 "recoveryGamePicker", "reportPicker"}) {
            auto *dialog = window->findChild<QObject *>(QString::fromLatin1(name));
            QVERIFY2(dialog, name);
            const auto filters = dialog->property("nameFilters").toStringList();
            QVERIFY2(!filters.isEmpty(), name);
            for (const auto &entry : filters)
                QVERIFY2(filter.match(entry).hasMatch(), qPrintable(entry));
        }

        player.openGame(QUrl::fromLocalFile(QString::fromLocal8Bit(qgetenv("PINCH64_QT_FIXTURE"))));
        QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Playing, 15000);
        // The header keeps its actions in the smallest window while playing.
        const auto fullSize = window->size();
        window->resize(window->minimumSize());
        QTRY_COMPARE(window->size(), window->minimumSize());
        const auto playing = data + QStringList{player.gameName()};
        QTRY_VERIFY2((problems = localeProblems(window, playing, translated)).isEmpty(),
            qPrintable(problems.join(u'\n')));
        QVERIFY(item(window, "pauseButton")->isVisible());
        QVERIFY(item(window, "fullscreenButton")->isVisible());
        window->resize(fullSize);
        QTRY_COMPARE(window->size(), fullSize);
        window->requestActivate();
        QVERIFY(QTest::qWaitForWindowActive(window));
        QTest::keyClick(window, Qt::Key_Escape);
        QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Paused, 15000);
        auto *resume = item(window, "resumeButton");
        QVERIFY(resume);
        QTRY_VERIFY(resume->isVisible());
        const auto paused = data + QStringList{player.gameName()};
        const std::pair<const char *, const char *> dialogs[] = {
            {"controllersButton", "closeControllerDialog"}, {"paksButton", "closePakDialog"},
            {"progressButton", "closeProgressButton"}, {"keyboardButton", "closeKeyboard"}};
        // Long text breaks first in the smallest window.
        for (const QSize size : {window->size(), window->minimumSize()}) {
            const bool full = size != window->minimumSize();
            window->resize(size);
            QTRY_COMPARE(window->size(), size);
            QTRY_VERIFY2((problems = localeProblems(window, paused, translated)).isEmpty(),
                qPrintable(problems.join(u'\n')));
            for (const auto &[button, close] : dialogs) {
                press(item(window, button));
                auto *closeButton = item(window, close);
                QTRY_VERIFY(closeButton && closeButton->isVisible());
                // A dialog's layout can briefly exceed its width while it opens.
                QTRY_VERIFY2((problems = localeProblems(window, paused, translated)).isEmpty(),
                    qPrintable(QString::fromLatin1(button) + u'\n' + problems.join(u'\n')));
                // Each dialog's title was checked, and at full width, where
                // no button row wraps, the dialog is mirrored too.
                auto *dialog = closeButton->parentItem();
                while (dialog && !dialog->inherits("QQuickPopupItem"))
                    dialog = dialog->parentItem();
                QVERIFY(dialog);
                const auto title = dialog->parent()->property("title").toString();
                QVERIFY2(!translated || title.contains(u'⟦'), qPrintable(title));
                // Button rows can settle after the dialog's text.
                const auto mirrored = [&] {
                    const auto box = dialog->mapRectToScene(dialog->boundingRect());
                    const auto at = closeButton->mapRectToScene(closeButton->boundingRect()).center().x();
                    return (at < box.center().x()) == rtl;
                };
                if (full)
                    QTRY_VERIFY2(mirrored(), button);
                press(closeButton);
                QTRY_VERIFY(!closeButton->isVisible());
            }
        }
        player.endSession();
        QTRY_COMPARE_WITH_TIMEOUT(player.phase(), PlayerModel::Home, 15000);
    }
    if (translated)
        QVERIFY(QCoreApplication::removeTranslator(&translator));
    QCOMPARE(QGuiApplication::layoutDirection(), Qt::LeftToRight);
}

QTEST_MAIN(Workflow)
#include "workflow.moc"
