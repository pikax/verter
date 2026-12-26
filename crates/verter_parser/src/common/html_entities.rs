//! HTML entity decoding for the parser.
//!
//! Decodes named, numeric, and hex HTML entities found in template text nodes.
//! Used during parsing to produce decoded text content.

use crate::common::Span;

#[cfg(test)]
thread_local! {
    /// How many bytes were looked at for the end of a reference.
    static BYTES_SEARCHED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Decode a single HTML entity at the start of `s` (which must begin with `&`).
/// Returns the decoded char and the byte length consumed (including `&` and `;`).
fn decode_html_entity(s: &str) -> Option<(char, usize)> {
    if !s.starts_with('&') {
        return None;
    }
    // The names are short: a `;` further away belongs to something else.
    let semi = s.bytes().skip(1).take(33).position(|byte| {
        #[cfg(test)]
        BYTES_SEARCHED.with(|searched| searched.set(searched.get() + 1));
        byte == b';'
    })?;
    let entity = &s[1..semi + 1];
    let ch = match entity {
        // XML predefined entities
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        // Common HTML entities
        "nbsp" => '\u{00A0}',
        "copy" => '\u{00A9}',
        "reg" => '\u{00AE}',
        "trade" => '\u{2122}',
        "mdash" => '\u{2014}',
        "ndash" => '\u{2013}',
        "hellip" => '\u{2026}',
        "laquo" => '\u{00AB}',
        "raquo" => '\u{00BB}',
        "bull" => '\u{2022}',
        "middot" => '\u{00B7}',
        "iexcl" => '\u{00A1}',
        "iquest" => '\u{00BF}',
        "cent" => '\u{00A2}',
        "pound" => '\u{00A3}',
        "yen" => '\u{00A5}',
        "euro" => '\u{20AC}',
        "curren" => '\u{00A4}',
        "sect" => '\u{00A7}',
        "para" => '\u{00B6}',
        "deg" => '\u{00B0}',
        "plusmn" => '\u{00B1}',
        "micro" => '\u{00B5}',
        "times" => '\u{00D7}',
        "divide" => '\u{00F7}',
        "frac14" => '\u{00BC}',
        "frac12" => '\u{00BD}',
        "frac34" => '\u{00BE}',
        "sup1" => '\u{00B9}',
        "sup2" => '\u{00B2}',
        "sup3" => '\u{00B3}',
        // Typographic
        "lsquo" => '\u{2018}',
        "rsquo" => '\u{2019}',
        "ldquo" => '\u{201C}',
        "rdquo" => '\u{201D}',
        "sbquo" => '\u{201A}',
        "bdquo" => '\u{201E}',
        "dagger" => '\u{2020}',
        "Dagger" => '\u{2021}',
        "permil" => '\u{2030}',
        "prime" => '\u{2032}',
        "Prime" => '\u{2033}',
        "lsaquo" => '\u{2039}',
        "rsaquo" => '\u{203A}',
        "oline" => '\u{203E}',
        // Arrows
        "larr" => '\u{2190}',
        "uarr" => '\u{2191}',
        "rarr" => '\u{2192}',
        "darr" => '\u{2193}',
        "harr" => '\u{2194}',
        // Math
        "fnof" => '\u{0192}',
        "infin" => '\u{221E}',
        "radic" => '\u{221A}',
        "sum" => '\u{2211}',
        "prod" => '\u{220F}',
        "minus" => '\u{2212}',
        "lowast" => '\u{2217}',
        "sim" => '\u{223C}',
        "asymp" => '\u{2248}',
        "ne" => '\u{2260}',
        "equiv" => '\u{2261}',
        "le" => '\u{2264}',
        "ge" => '\u{2265}',
        "sub" => '\u{2282}',
        "sup" => '\u{2283}',
        "nsub" => '\u{2284}',
        "sube" => '\u{2286}',
        "supe" => '\u{2287}',
        "oplus" => '\u{2295}',
        "otimes" => '\u{2297}',
        "perp" => '\u{22A5}',
        // Spacing / formatting
        "ensp" => '\u{2002}',
        "emsp" => '\u{2003}',
        "thinsp" => '\u{2009}',
        "zwnj" => '\u{200C}',
        "zwj" => '\u{200D}',
        "lrm" => '\u{200E}',
        "rlm" => '\u{200F}',
        // Latin extended
        "Agrave" => '\u{00C0}',
        "Aacute" => '\u{00C1}',
        "Acirc" => '\u{00C2}',
        "Atilde" => '\u{00C3}',
        "Auml" => '\u{00C4}',
        "Aring" => '\u{00C5}',
        "AElig" => '\u{00C6}',
        "Ccedil" => '\u{00C7}',
        "Egrave" => '\u{00C8}',
        "Eacute" => '\u{00C9}',
        "Ecirc" => '\u{00CA}',
        "Euml" => '\u{00CB}',
        "Igrave" => '\u{00CC}',
        "Iacute" => '\u{00CD}',
        "Icirc" => '\u{00CE}',
        "Iuml" => '\u{00CF}',
        "ETH" => '\u{00D0}',
        "Ntilde" => '\u{00D1}',
        "Ograve" => '\u{00D2}',
        "Oacute" => '\u{00D3}',
        "Ocirc" => '\u{00D4}',
        "Otilde" => '\u{00D5}',
        "Ouml" => '\u{00D6}',
        "Oslash" => '\u{00D8}',
        "Ugrave" => '\u{00D9}',
        "Uacute" => '\u{00DA}',
        "Ucirc" => '\u{00DB}',
        "Uuml" => '\u{00DC}',
        "Yacute" => '\u{00DD}',
        "THORN" => '\u{00DE}',
        "szlig" => '\u{00DF}',
        "agrave" => '\u{00E0}',
        "aacute" => '\u{00E1}',
        "acirc" => '\u{00E2}',
        "atilde" => '\u{00E3}',
        "auml" => '\u{00E4}',
        "aring" => '\u{00E5}',
        "aelig" => '\u{00E6}',
        "ccedil" => '\u{00E7}',
        "egrave" => '\u{00E8}',
        "eacute" => '\u{00E9}',
        "ecirc" => '\u{00EA}',
        "euml" => '\u{00EB}',
        "igrave" => '\u{00EC}',
        "iacute" => '\u{00ED}',
        "icirc" => '\u{00EE}',
        "iuml" => '\u{00EF}',
        "eth" => '\u{00F0}',
        "ntilde" => '\u{00F1}',
        "ograve" => '\u{00F2}',
        "oacute" => '\u{00F3}',
        "ocirc" => '\u{00F4}',
        "otilde" => '\u{00F5}',
        "ouml" => '\u{00F6}',
        "oslash" => '\u{00F8}',
        "ugrave" => '\u{00F9}',
        "uacute" => '\u{00FA}',
        "ucirc" => '\u{00FB}',
        "uuml" => '\u{00FC}',
        "yacute" => '\u{00FD}',
        "thorn" => '\u{00FE}',
        "yuml" => '\u{00FF}',
        // Numeric/hex references
        _ if entity.starts_with('#') => {
            let num = &entity[1..];
            let code_point = if num.starts_with('x') || num.starts_with('X') {
                u32::from_str_radix(&num[1..], 16).ok()?
            } else {
                num.parse::<u32>().ok()?
            };
            char::from_u32(code_point)?
        }
        _ => return None,
    };
    Some((ch, semi + 2))
}

/// Decode HTML entities in `s` and append the result to `buf`.
/// Handles `&quot;` → `"`, `&amp;` → `&`, `&lt;` → `<`, `&gt;` → `>`,
/// `&apos;` → `'`, `&nbsp;` → U+00A0, and numeric/hex references.
pub fn decode_html_entities_into(buf: &mut String, s: &str) {
    // Fast path: no ampersands means no entities
    if !s.contains('&') {
        buf.push_str(s);
        return;
    }

    let bytes = s.as_bytes();
    let mut copy_from = 0;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'&' {
            if let Some((decoded, entity_len)) = decode_html_entity(&s[i..]) {
                // Flush unmodified region
                if copy_from < i {
                    buf.push_str(&s[copy_from..i]);
                }
                buf.push(decoded);
                i += entity_len;
                copy_from = i;
                continue;
            }
        }
        i += 1;
    }
    // Flush remaining
    if copy_from < bytes.len() {
        buf.push_str(&s[copy_from..]);
    }
}

/// Returns true if the string contains any HTML entity (`&...;`).
pub fn has_html_entities(s: &str) -> bool {
    s.contains('&')
}

/// One character reference: where it is written and where the character it
/// names stands in the decoded text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DecodedReference {
    written: Span,
    decoded: Span,
}

/// A source whose character references are decoded in some of its ranges,
/// with the way from offsets of the decoded text to written ones and back.
#[derive(Debug)]
pub struct DecodedSource {
    text: String,
    /// In source order.
    references: Vec<DecodedReference>,
}

impl DecodedSource {
    /// `source` with the references inside `ranges` decoded once each.
    /// `None`, without allocating, when there is none to decode.
    #[must_use]
    pub fn new(source: &str, ranges: impl IntoIterator<Item = Span>) -> Option<Self> {
        let mut found: Vec<(Span, char)> = Vec::new();
        for range in ranges {
            let Some(text) = source.get(range.start as usize..range.end as usize) else {
                continue;
            };
            let mut at = 0;
            while let Some(next) = text[at..].find('&') {
                at += next;
                match decode_html_entity(&text[at..]) {
                    Some((character, length)) => {
                        let start = range.start + at as u32;
                        found.push((Span::new(start, start + length as u32), character));
                        at += length;
                    }
                    None => at += 1,
                }
            }
        }
        if found.is_empty() {
            return None;
        }
        found.sort_unstable_by_key(|(written, _)| written.start);
        found.dedup_by_key(|(written, _)| written.start);

        let mut text = String::with_capacity(source.len());
        let mut references = Vec::with_capacity(found.len());
        let mut copied = 0;
        for (written, character) in found {
            text.push_str(&source[copied..written.start as usize]);
            let start = text.len() as u32;
            text.push(character);
            references.push(DecodedReference {
                written,
                decoded: Span::new(start, text.len() as u32),
            });
            copied = written.end as usize;
        }
        text.push_str(&source[copied..]);
        Some(Self { text, references })
    }

    /// The decoded text.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The decoded offset of a written one. An offset inside a reference is
    /// where its character starts.
    #[must_use]
    pub fn to_decoded(&self, offset: u32) -> u32 {
        let after = self
            .references
            .partition_point(|reference| reference.written.start < offset);
        match self.references[..after].last() {
            None => offset,
            Some(last) if offset < last.written.end => last.decoded.start,
            Some(last) => last.decoded.end + (offset - last.written.end),
        }
    }

    /// The written range of a decoded one. A range that starts or ends within
    /// a reference's character covers the whole reference.
    #[must_use]
    pub fn to_written(&self, span: Span) -> Span {
        let written = |offset: u32, inside: fn(Span) -> u32| {
            let after = self
                .references
                .partition_point(|reference| reference.decoded.start < offset);
            match self.references[..after].last() {
                None => offset,
                Some(last) if offset < last.decoded.end => inside(last.written),
                Some(last) => last.written.end + (offset - last.decoded.end),
            }
        };
        Span::new(
            written(span.start, |reference| reference.start),
            written(span.end, |reference| reference.end),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{DecodedSource, Span, BYTES_SEARCHED};

    #[test]
    fn a_decoded_source_leads_back_to_what_is_written() {
        // Each row: the source, its decoded text, and pieces of the decoded
        // text with what is written for them.
        type Row = (
            &'static str,
            &'static str,
            &'static [(&'static str, &'static str)],
        );
        let rows: [Row; 5] = [
            (
                "foo&#98;ar + baz",
                "foobar + baz",
                &[("foobar", "foo&#98;ar"), ("b", "&#98;"), ("baz", "baz")],
            ),
            (
                "a &amp;&amp; 'b&gt;'",
                "a && 'b>'",
                &[("&&", "&amp;&amp;"), ("'b>'", "'b&gt;'")],
            ),
            (
                "ü&eacute;x + é",
                "üéx + é",
                &[("é", "&eacute;"), ("üé", "ü&eacute;"), ("x + é", "x + é")],
            ),
            ("&amp;lt; y", "&lt; y", &[("&", "&amp;"), ("y", "y")]),
            ("x &lt y &gt; z", "x &lt y > z", &[("> z", "&gt; z")]),
        ];
        for (source, text, pieces) in rows {
            let whole = Span::new(0, source.len() as u32);
            // A range given twice is still decoded once.
            let decoded = DecodedSource::new(source, [whole, whole]).expect(source);
            assert_eq!(decoded.text(), text);
            for (piece, expected) in pieces {
                let start = text.find(piece).expect(piece) as u32;
                let span = Span::new(start, start + piece.len() as u32);
                let written = decoded.to_written(span);
                assert_eq!(written.slice(source), *expected, "{piece} in {source}");
                assert_eq!(decoded.to_decoded(written.start), span.start, "{piece}");
                assert_eq!(decoded.to_decoded(written.end), span.end, "{piece}");
            }
        }
    }

    #[test]
    fn a_range_within_a_reference_covers_all_of_it() {
        let source = "(&eacute;)";
        let decoded = DecodedSource::new(source, [Span::new(1, 9)]).expect("a reference");
        // The character takes two bytes, from 1 to 3.
        for (span, expected) in [
            (Span::new(1, 2), "&eacute;"),
            (Span::new(2, 3), "&eacute;"),
            (Span::new(0, 2), "(&eacute;"),
            (Span::new(2, 4), "&eacute;)"),
            (Span::new(1, 1), ""),
            (Span::new(3, 3), ""),
        ] {
            assert_eq!(decoded.to_written(span).slice(source), expected, "{span:?}");
        }
        assert_eq!(decoded.to_decoded(4), 1);
    }

    #[test]
    fn only_references_inside_the_ranges_are_decoded() {
        let source = "&lt; &gt;";
        let decoded = DecodedSource::new(source, [Span::new(5, 9)]).expect("a reference");
        assert_eq!(decoded.text(), "&lt; >");
        for (source, end) in [("a && b & c", 10), ("a&b;", 4), (source, 0)] {
            assert!(DecodedSource::new(source, [Span::new(0, end)]).is_none());
        }
    }

    /// An `&` that begins no reference must not be compared with all that
    /// follows it.
    #[test]
    fn the_search_for_references_grows_with_the_text() {
        let searched = |count: usize| {
            let source = "a && b ".repeat(count);
            BYTES_SEARCHED.set(0);
            let whole = Span::new(0, source.len() as u32);
            assert!(DecodedSource::new(&source, [whole]).is_none());
            BYTES_SEARCHED.get()
        };
        let (small, middle, large) = (searched(100), searched(200), searched(300));
        assert!(small > 0);
        assert_eq!(middle - small, large - middle);

        // The longest text that is searched, and one byte more.
        for (zeros, found) in [(29, true), (30, false)] {
            let source = format!("&#{}98;", "0".repeat(zeros));
            let whole = Span::new(0, source.len() as u32);
            let decoded = DecodedSource::new(&source, [whole]);
            assert_eq!(decoded.is_some(), found, "{source}");
        }
    }
}
