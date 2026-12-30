//! Thai in a text document: its lines broken between words, and drawn from the bundled Thai face
//! as Type 3 fonts (`pdfcraft_fonts::shaped_text`), as PdfCraft draws Thai everywhere else.

use std::sync::LazyLock;

use icu_segmenter::options::LineBreakOptions;
use icu_segmenter::{LineSegmenter, LineSegmenterBorrowed};
use pdfcraft_cos::{Dict, Document, Object};
use pdfcraft_fonts::shaped_text::{Piece, ShapedFonts, clusters, is_thai, thai_message, thai_pieces, thai_reach, thai_width};
use pdfcraft_fonts::wrap_with;

use crate::CreateError;
use crate::text_font::TextFont;

/// The dictionary segmenter Edit text wraps Thai with; its data is compiled in.
static SEGMENTER: LazyLock<LineSegmenterBorrowed<'static>> = LazyLock::new(|| LineSegmenter::new_dictionary(LineBreakOptions::default()));

/// `word` (text without spaces) cut where a line may end beside its Thai: between dictionary words,
/// never before a sign that follows a letter (a following vowel, a mark, ฯ, ๆ) nor after a leading
/// vowel. The pieces join with nothing.
fn pieces(word: &str) -> Vec<&str> {
    let may_end = |before: char, after: char| {
        (is_thai(before) || is_thai(after))
            && !matches!(after, '\u{e2f}'..='\u{e3a}' | '\u{e45}'..='\u{e4e}')
            && !matches!(before, '\u{e40}'..='\u{e44}')
    };
    let mut out = Vec::new();
    let mut start = 0;
    for at in SEGMENTER.segment_str(word) {
        let sides = word.get(..at).and_then(|s| s.chars().next_back()).zip(word.get(at..).and_then(|s| s.chars().next()));
        if sides.is_some_and(|(before, after)| may_end(before, after)) {
            out.extend(word.get(start..at));
            start = at;
        }
    }
    out.extend(word.get(start..));
    out
}

/// `text` in lines at most `width` wide: as [`wrap_with`] breaks it, but a paragraph with Thai,
/// which is written without spaces between words, also between its words.
pub(crate) fn wrap(text: &str, size: f64, width: f64, font: &TextFont) -> Vec<String> {
    let measure = |s: &str, size: f64| thai_width(s, size, |s, size| font.width(s, size));
    if !text.chars().any(is_thai) {
        return wrap_with(text, size, width, measure);
    }
    let space = measure(" ", size);
    let mut lines = Vec::new();
    for para in text.replace("\r\n", "\n").split(['\n', '\r']) {
        if !para.chars().any(is_thai) {
            lines.extend(wrap_with(para, size, width, measure));
            continue;
        }
        let mut line = String::new();
        let mut line_width = 0.0;
        for (i, word) in para.split(' ').enumerate() {
            for (j, piece) in pieces(word).into_iter().enumerate() {
                let gap = i > 0 && j == 0;
                let piece_width = measure(piece, size);
                let with_piece = line_width + if gap { space } else { 0.0 } + piece_width;
                if with_piece <= width {
                    if gap {
                        line.push(' ');
                    }
                    line.push_str(piece);
                    line_width = with_piece;
                    continue;
                }
                // Indentation alone is not a line.
                if !line.trim().is_empty() {
                    lines.push(std::mem::take(&mut line));
                }
                // A piece wider than a line is broken between letters.
                let mut broken = if piece_width > width { wrap_with(piece, size, width, measure) } else { vec![piece.to_string()] };
                line = broken.pop().unwrap_or_default();
                line_width = measure(&line, size);
                lines.extend(broken);
            }
        }
        lines.push(line);
    }
    lines
}

/// The Type 3 fonts that draw a document's Thai, added to it once for every page.
pub(crate) struct ThaiText {
    shaped: ShapedFonts,
    /// By the names every page gives them.
    pub(crate) fonts: Dict,
    /// From the lowest to the highest its Thai reaches on a line, in ems.
    pub(crate) reach: f64,
}

impl ThaiText {
    /// The fonts for the Thai of `lines`; `None` without any.
    pub(crate) fn new(doc: &mut Document, lines: &[String]) -> Result<Option<Self>, CreateError> {
        let thai: Vec<&str> = lines.iter().map(String::as_str).filter(|l| l.chars().any(is_thai)).collect();
        if thai.is_empty() {
            return Ok(None);
        }
        let shaped: Vec<Vec<Piece>> =
            thai.iter().map(|l| thai_pieces(l).map_err(|e| CreateError::Invalid(thai_message(e, l)))).collect::<Result<_, _>>()?;
        let mut fonts = Dict::new();
        let shaped =
            ShapedFonts::new(clusters(shaped.iter().map(Vec::as_slice)), pdfcraft_fonts::shaped_glyph, &Dict::new(), &mut fonts, "Th", &mut |o| {
                Object::Ref(doc.add(o))
            })
            .map_err(|(e, c)| CreateError::Invalid(thai_message(e, &c.text)))?;
        let [below, above] = thai.iter().filter_map(|l| thai_reach(l)).fold([0.0f64; 2], |[below, above], [b, a]| [below.min(b), above.max(a)]);
        Ok(Some(Self { shaped, fonts, reach: above - below }))
    }

    /// A page's content: `lines`, `line_h` apart, the first with its baseline at `at`, their text
    /// that isn't Thai in `font` (`/F1`).
    pub(crate) fn page(&self, lines: &[String], font: &TextFont, size: f64, line_h: f64, at: (f64, f64)) -> Result<Vec<u8>, CreateError> {
        let (x, mut y) = at;
        let mut c = format!("BT /F1 {size} Tf\n").into_bytes();
        let mut current = None;
        for line in lines {
            let pieces = thai_pieces(line).map_err(|e| CreateError::Invalid(thai_message(e, line)))?;
            // Refused here, as `show_line` can't: `from_text` has checked it already.
            for p in &pieces {
                if let Piece::Latin(s) = p {
                    font.codes(s)?;
                }
            }
            let encode = |s: &str| font.codes(s).unwrap_or_default();
            self.shaped.show_line(&mut c, &pieces, x, y, size, "F1", encode, |s| font.width(s, size), &mut current);
            y -= line_h;
        }
        c.extend_from_slice(b"ET\n");
        Ok(c)
    }
}
