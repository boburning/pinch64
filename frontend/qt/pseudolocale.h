// SPDX-License-Identifier: GPL-3.0-or-later
#ifndef PINCH64_PSEUDOLOCALE_H
#define PINCH64_PSEUDOLOCALE_H

#include <QTranslator>

// A development pseudolocale that needs no translation files. Every
// translatable string becomes about 40% longer, with accented letters and
// ⟦ ⟧ markers, so untranslated text, clipped labels and glyph fallback show
// up in a normal session. The right-to-left variant starts each string with
// a right-to-left mark, so text aligns and orders its runs as a right-to-left
// paragraph, and reverses the application layout direction, which Qt reads
// through the translator.
// Placeholders such as %1, %L1 and %n, and line breaks, stay unchanged.
class PseudoTranslator : public QTranslator {
public:
    enum class Direction { LeftToRight, RightToLeft };

    explicit PseudoTranslator(Direction direction, QObject *parent = nullptr)
        : QTranslator(parent), m_direction(direction)
    {
    }

    static QString transform(const QString &source, Direction direction = Direction::LeftToRight)
    {
        static const QString plain = QStringLiteral("AaCcEeIiNnOoSsUuYyZz");
        static const QString accented = QStringLiteral("ÅåÇçÉéÎîÑñÖöŠšÜüÝýŽž");
        QString text;
        text.reserve(source.size() * 2 + 4);
        if (direction == Direction::RightToLeft)
            text += QChar(0x200f);
        text += QStringLiteral("⟦");
        // Each word grows by about 40%, so long text still wraps where
        // the original could.
        qsizetype letters = 0;
        const auto pad = [&] {
            text += QString((letters * 2 + 2) / 5, u'·');
            letters = 0;
        };
        for (qsizetype i = 0; i < source.size(); ++i) {
            const auto c = source.at(i);
            const auto localized = i + 2 < source.size() && source.at(i + 1) == u'L';
            const auto next = localized ? i + 2 : i + 1;
            if (c == u'%' && next < source.size()
                && (source.at(next).isDigit() || source.at(next) == u'n')) {
                text += source.mid(i, next - i + 1);
                i = next;
                while (i + 1 < source.size() && source.at(i + 1).isDigit())
                    text += source.at(++i);
                continue;
            }
            if (c.isSpace() && letters > 0)
                pad();
            if (c.isLetter())
                ++letters;
            const auto index = plain.indexOf(c);
            text += index < 0 ? c : accented.at(index);
        }
        if (letters > 0)
            pad();
        text += QStringLiteral("⟧");
        return text;
    }

    bool isEmpty() const override { return false; }

    QString translate(const char *context, const char *sourceText, const char *disambiguation,
        int n) const override
    {
        Q_UNUSED(disambiguation);
        Q_UNUSED(n);
        if (!sourceText)
            return {};
        if (qstrcmp(context, "QGuiApplication") == 0 && qstrcmp(sourceText, "QT_LAYOUT_DIRECTION") == 0)
            return m_direction == Direction::RightToLeft ? QStringLiteral("RTL") : QStringLiteral("LTR");
        return transform(QString::fromUtf8(sourceText), m_direction);
    }

private:
    Direction m_direction;
};

#endif
