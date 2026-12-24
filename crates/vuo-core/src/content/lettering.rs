//! Raised, lowered and struck-out text as plain characters.
//!
//! Qt 5.6 `StyledText` has no tag for any of the three. Characters chosen by
//! what Sailfish's fonts draw well: raised small letters and digits, lowered
//! digits. Rest falls back to `^` and `_`, or stays as it is where that reads
//! better.

use std::borrow::Cow;

use crate::content::block::SpanStyle;

const LONGEST_WORD: usize = 3;
const STROKE: char = '\u{336}';

#[must_use]
pub(crate) fn letter(text: &str, style: SpanStyle) -> Cow<'_, str> {
    let placed = if style.superscript {
        placed(text, '^', raised)
    } else if style.subscript {
        placed(text, '_', lowered)
    } else {
        Cow::Borrowed(text)
    };
    if style.strike {
        Cow::Owned(struck(&placed))
    } else {
        placed
    }
}

fn placed(text: &str, sign: char, map: fn(char) -> Option<char>) -> Cow<'_, str> {
    let core = text.trim();
    if core.is_empty() || core.contains('[') || has_a_word(core) {
        return Cow::Borrowed(text);
    }
    let all_known = core
        .chars()
        .all(|c| map(c).is_some() || !c.is_alphanumeric());
    let shown: String = if all_known {
        core.chars().map(|c| map(c).unwrap_or(c)).collect()
    } else if sign == '^' && is_an_ending(core) || !core.chars().all(is_of_a_formula) {
        return Cow::Borrowed(text);
    } else if core.chars().all(char::is_alphanumeric) {
        format!("{sign}{core}")
    } else {
        format!("{sign}({core})")
    };
    Cow::Owned(text.replacen(core, &shown, 1))
}

fn has_a_word(text: &str) -> bool {
    text.split(|c: char| !c.is_alphabetic())
        .any(|word| word.chars().count() > LONGEST_WORD)
        && text.contains(char::is_whitespace)
}

fn is_an_ending(text: &str) -> bool {
    text.chars().count() > 1 && text.chars().all(|c| c.is_alphabetic() && c < '\u{370}')
}

fn is_of_a_formula(c: char) -> bool {
    !c.is_alphabetic() || c < '\u{530}'
}

fn raised(c: char) -> Option<char> {
    Some(match c {
        '0' => '\u{2070}',
        '1' => '\u{b9}',
        '2' => '\u{b2}',
        '3' => '\u{b3}',
        '4' => '\u{2074}',
        '5' => '\u{2075}',
        '6' => '\u{2076}',
        '7' => '\u{2077}',
        '8' => '\u{2078}',
        '9' => '\u{2079}',
        '+' => '\u{207a}',
        '-' | '\u{2212}' => '\u{207b}',
        '=' => '\u{207c}',
        '(' => '\u{207d}',
        ')' => '\u{207e}',
        'a' => '\u{1d43}',
        'b' => '\u{1d47}',
        'c' => '\u{1d9c}',
        'd' => '\u{1d48}',
        'e' => '\u{1d49}',
        'f' => '\u{1da0}',
        'g' => '\u{1d4d}',
        'h' => '\u{2b0}',
        'i' => '\u{2071}',
        'j' => '\u{2b2}',
        'k' => '\u{1d4f}',
        'l' => '\u{2e1}',
        'm' => '\u{1d50}',
        'n' => '\u{207f}',
        'o' => '\u{1d52}',
        'p' => '\u{1d56}',
        'r' => '\u{2b3}',
        's' => '\u{2e2}',
        't' => '\u{1d57}',
        'u' => '\u{1d58}',
        'v' => '\u{1d5b}',
        'w' => '\u{2b7}',
        'x' => '\u{2e3}',
        'y' => '\u{2b8}',
        'z' => '\u{1dbb}',
        _ => return None,
    })
}

fn lowered(c: char) -> Option<char> {
    Some(match c {
        '0' => '\u{2080}',
        '1' => '\u{2081}',
        '2' => '\u{2082}',
        '3' => '\u{2083}',
        '4' => '\u{2084}',
        '5' => '\u{2085}',
        '6' => '\u{2086}',
        '7' => '\u{2087}',
        '8' => '\u{2088}',
        '9' => '\u{2089}',
        '+' => '\u{208a}',
        '-' | '\u{2212}' => '\u{208b}',
        '=' => '\u{208c}',
        '(' => '\u{208d}',
        ')' => '\u{208e}',
        _ => return None,
    })
}

fn struck(text: &str) -> String {
    let mut out = String::with_capacity(text.len().saturating_mul(3));
    for c in text.chars() {
        out.push(c);
        if takes_a_stroke(c) {
            out.push(STROKE);
        }
    }
    out
}

fn takes_a_stroke(c: char) -> bool {
    match c {
        '\u{ad}' | '\u{300}'..='\u{36f}' => false,
        '\0'..='\u{8ff}' | '\u{1d00}'..='\u{1fff}' => !c.is_whitespace() && !c.is_control(),
        '\u{2010}'..='\u{2027}'
        | '\u{2030}'..='\u{205e}'
        | '\u{2070}'..='\u{22ff}'
        | '\u{3001}'..='\u{d7ff}' => true,
        _ => false,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use crate::content::{transform, BlockKind, Span, TransformContext};

    fn drawn(html: &str) -> String {
        let instance = url::Url::parse("https://miniflux.example/").unwrap();
        let doc = transform(html, &TransformContext::new(instance));
        match doc.blocks.first().map(|b| &b.kind) {
            Some(BlockKind::Paragraph { spans }) => Span::render_styled_text(spans),
            other => panic!("not a paragraph: {other:?}"),
        }
    }

    #[test]
    fn raised_text_never_reads_as_part_of_what_it_follows() {
        for (html, wanted) in [
            ("10<sup>6</sup> people", "10\u{2076} people"),
            ("5 × 10<sup>-3</sup>", "5 × 10\u{207b}\u{b3}"),
            ("10<sup>\u{2212}3</sup>", "10\u{207b}\u{b3}"),
            ("in 1998<sup> 4,5</sup>", "in 1998 \u{2074},\u{2075}"),
            ("19<sup>th</sup>", "19\u{1d57}\u{2b0}"),
            ("x<sup>n+1</sup>", "x\u{207f}\u{207a}\u{b9}"),
            ("x<sup>T</sup>", "x^T"),
            ("x<sup> T</sup>", "x ^T"),
            ("e<sup>iωt</sup>", "e^iωt"),
            ("e<sup>-E/kT</sup>", "e^(-E/kT)"),
        ] {
            assert_eq!(drawn(html), wanted, "{html}");
        }
    }

    #[test]
    fn lowered_digits_are_lowered_and_other_lowered_text_gets_a_sign() {
        for (html, wanted) in [
            ("H<sub>2</sub>O", "H\u{2082}O"),
            ("x<sub>max</sub>", "x_max"),
            ("x<sub>i+1</sub>", "x_(i+1)"),
            ("T<sub>ambient</sub>", "T_ambient"),
        ] {
            assert_eq!(drawn(html), wanted, "{html}");
        }
    }

    #[test]
    fn every_known_character_is_placed_as_itself() {
        for (html, wanted) in [
            (
                "x<sup>0123456789+-=()abcdefghijklmnoprstuvwxyz</sup>",
                "x⁰¹²³⁴⁵⁶⁷⁸⁹⁺⁻⁼⁽⁾ᵃᵇᶜᵈᵉᶠᵍʰⁱʲᵏˡᵐⁿᵒᵖʳˢᵗᵘᵛʷˣʸᶻ",
            ),
            ("x<sub>0123456789+-=()</sub>", "x₀₁₂₃₄₅₆₇₈₉₊₋₌₍₎"),
        ] {
            assert_eq!(drawn(html), wanted, "{html}");
        }
    }

    #[test]
    fn raised_words_and_brackets_stay_as_written() {
        for html in [
            "as shown<sup>[1]</sup>",
            "2<sup>ème</sup>",
            "Acme<sup>TM</sup>",
            "Acme<sup>®</sup>",
            "Note<sup>prices without tax</sup>",
            "Note<sub>prices without tax</sub>",
            "漢<sub>注</sub>",
            "a<sup> </sup>b",
        ] {
            let plain = ["<sup>", "</sup>", "<sub>", "</sub>"]
                .iter()
                .fold(html.to_owned(), |text, tag| text.replace(tag, ""));
            assert_eq!(drawn(html), plain, "{html}");
        }
    }

    #[test]
    fn struck_text_has_a_stroke_through_every_character_but_spaces() {
        for (html, wanted) in [
            ("<s>€ 5</s> 4", "€\u{336} 5\u{336} 4"),
            ("<del>a &amp;</del>", "a\u{336} &amp;\u{336}"),
            ("<strike>Она</strike>", "О\u{336}н\u{336}а\u{336}"),
            ("<s>x<sup>2</sup></s>", "x\u{336}\u{b2}\u{336}"),
            ("<s>昨日</s>", "昨\u{336}日\u{336}"),
        ] {
            assert_eq!(drawn(html), wanted, "{html}");
        }
    }

    #[test]
    fn a_stroke_never_splits_what_is_drawn_as_one() {
        for (html, wanted) in [
            ("<s>e\u{301}</s>", "e\u{336}\u{301}"),
            ("<s>हिन्दी</s>", "हिन्दी"),
            ("<s>☀\u{fe0f}</s>", "☀\u{fe0f}"),
            ("<s>👩\u{200d}🚀</s>", "👩\u{200d}🚀"),
            ("<s>x\u{ad}y</s>", "x\u{336}\u{ad}y\u{336}"),
        ] {
            assert_eq!(drawn(html), wanted, "{html}");
        }
    }

    #[test]
    fn search_text_keeps_the_letters_as_written() {
        let instance = url::Url::parse("https://miniflux.example/").unwrap();
        let doc = transform(
            "H<sub>2</sub>O <s>gone</s>",
            &TransformContext::new(instance),
        );
        assert_eq!(doc.blocks.first().unwrap().plain_text(), "H2O gone");
    }
}
