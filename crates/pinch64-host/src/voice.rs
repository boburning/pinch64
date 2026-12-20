// SPDX-License-Identifier: GPL-3.0-or-later

//! Readable names for Voice Recognition Unit dictionary words.

/// The kana a dictionary word spells, when the game loaded it in the
/// characters that `osVoiceCheckWord` accepts: Shift JIS hiragana, katakana
/// and the long-vowel mark, two bytes each. The order of the characters is
/// not checked. Other words, such as the phonetic codes
/// of the English unit, have no readable name here and give `None`.
#[must_use]
pub fn voice_word_name(word: &[u8]) -> Option<String> {
    let (pairs, []) = word.as_chunks::<2>() else {
        return None;
    };
    if pairs.is_empty() {
        return None;
    }
    pairs
        .iter()
        .map(|&pair| {
            let code = u16::from_be_bytes(pair);
            let scalar = match code {
                // ぁ (U+3041) to ん (U+3093).
                0x829f..=0x82f1 => 0x3041 + u32::from(code - 0x829f),
                // ァ (U+30A1) to ミ (U+30DF).
                0x8340..=0x837e => 0x30a1 + u32::from(code - 0x8340),
                // Shift JIS skips trail byte 0x7f: ム (U+30E0) to ヶ (U+30F6).
                0x8380..=0x8396 => 0x30e0 + u32::from(code - 0x8380),
                // ー
                0x815b => 0x30fc,
                _ => return None,
            };
            char::from_u32(scalar)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::voice_word_name;

    #[test]
    fn kana_words_read_as_kana() {
        // Shift JIS bytes from the JIS X 0208 kana rows, written out by hand.
        let cases: [(&[u8], &str); 5] = [
            (&[0x82, 0x9f, 0x82, 0xf1], "ぁん"),
            (
                &[0x82, 0xa0, 0x82, 0xb3, 0x82, 0xaa, 0x82, 0xa8],
                "あさがお",
            ),
            (
                &[0x83, 0x40, 0x83, 0x7e, 0x83, 0x80, 0x83, 0x96],
                "ァミムヶ",
            ),
            (&[0x82, 0xa8, 0x81, 0x5b, 0x82, 0xa2], "おーい"),
            (&[0x83, 0x94, 0x83, 0x41], "ヴア"),
        ];
        for (word, name) in cases {
            assert_eq!(voice_word_name(word).as_deref(), Some(name));
        }
    }

    #[test]
    fn other_words_have_no_name() {
        let cases: [&[u8]; 6] = [
            &[],
            &[0x82, 0xa9, 0x82],
            // Shift JIS 0x837f is no character.
            &[0x83, 0x7f],
            // Next to the kana: ゝ (0x8154), the row past ヶ, kanji.
            &[0x81, 0x54],
            &[0x83, 0x97],
            &[0x88, 0x9f],
        ];
        for word in cases {
            assert_eq!(voice_word_name(word), None, "{word:02x?}");
        }
        // A phonetic code word in the English unit's form.
        assert_eq!(voice_word_name(&[0x00, 0x12, 0x00, 0x08, 0x03, 0xa5]), None);
    }
}
