// SPDX-License-Identifier: GPL-3.0-or-later

#include "player.h"
#include "pseudolocale.h"

#include <QApplication>
#include <QCommandLineParser>
#include <QDir>
#include <QFileInfo>
#include <QFontDatabase>
#include <QIcon>
#include <QQmlApplicationEngine>
#include <QQuickStyle>
#include <QStandardPaths>
#include <cstdlib>

int main(int argc, char **argv)
{
    configurePlayerWindowUpdates();
    QApplication app(argc, argv);
    app.setApplicationName(QStringLiteral("Pinch64"));
    app.setOrganizationDomain(QStringLiteral("io.github.boburning.pinch64"));
    app.setDesktopFileName(QStringLiteral("io.github.boburning.pinch64"));
    QQuickStyle::setStyle(QStringLiteral("Basic"));
    QTranslator plurals;
    if (!installPluralForms(plurals))
        qWarning("Could not load the English plural forms");
    // Development only: PINCH64_PSEUDO_LOCALE=long or rtl.
    const auto pseudo = qgetenv("PINCH64_PSEUDO_LOCALE");
    PseudoTranslator translator(pseudo == "rtl" ? PseudoTranslator::Direction::RightToLeft
                                                : PseudoTranslator::Direction::LeftToRight);
    if (pseudo == "long" || pseudo == "rtl")
        app.installTranslator(&translator);
    if (QFontDatabase::families().contains(QStringLiteral("Inter"))) {
        auto font = app.font();
        font.setFamily(QStringLiteral("Inter"));
        app.setFont(font);
    }

    QCommandLineParser parser;
    parser.addHelpOption();
    const QCommandLineOption profile(QStringLiteral("profile"),
        QObject::tr("Use an isolated data directory."), QObject::tr("directory"));
    const QCommandLineOption brand(QStringLiteral("brand-dir"),
        QObject::tr("Load private artwork from an extracted v3.1 runtime directory."), QObject::tr("directory"));
    parser.addOption(profile);
    parser.addOption(brand);
    parser.addPositionalArgument(QStringLiteral("game"), QObject::tr("Open a cartridge image or ZIP."));
    parser.process(app);
    const auto files = parser.positionalArguments();
    if (files.size() > 1)
        parser.showHelp(EXIT_FAILURE);
    const auto data = parser.isSet(profile) ? QDir(parser.value(profile)).absolutePath()
        : QStandardPaths::writableLocation(QStandardPaths::AppLocalDataLocation);
    if (data.isEmpty() || (parser.isSet(profile) && parser.value(profile).isEmpty()))
        return EXIT_FAILURE;
    if (parser.isSet(brand) && !parser.value(brand).isEmpty()) {
        const auto icon = QDir(parser.value(brand)).absoluteFilePath(QStringLiteral("icons/pinch64-256.png"));
        if (QFileInfo(icon).isFile())
            app.setWindowIcon(QIcon(icon));
    }

    PlayerModel player(data, parser.value(brand));
    if (!player.ready())
        return EXIT_FAILURE;
    QQmlApplicationEngine engine;
    engine.setInitialProperties({{QStringLiteral("player"), QVariant::fromValue(&player)}});
    engine.loadFromModule(QStringLiteral("Pinch64.Player"), QStringLiteral("Main"));
    if (engine.rootObjects().isEmpty())
        return EXIT_FAILURE;
    if (!files.isEmpty())
        player.openGame(QUrl::fromLocalFile(QFileInfo(files.constFirst()).absoluteFilePath()));
    return app.exec();
}
