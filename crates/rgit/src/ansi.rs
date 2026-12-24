//! What a program prints for a terminal, as lines with colours.

use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ink {
    /// One of the 256 colours of a terminal. The first 16 belong to the design.
    Palette(u8),
    Rgb(u8, u8, u8),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub ink: Option<Ink>,
    pub is_bold: bool,
    pub is_dim: bool,
    pub is_underlined: bool,
    /// Text and background change places.
    pub is_reversed: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Line {
    pub text: String,
    /// Without gaps, in order.
    pub spans: Vec<(Range<usize>, Style)>,
}

/// Takes the output as it comes, in pieces that end anywhere.
#[derive(Default)]
pub struct Printed {
    lines: Vec<Line>,
    style: Style,
    /// The beginning of a character or of a control sequence.
    rest: Vec<u8>,
    /// After `\r`: the next character begins the line anew. That is how progress is shown.
    starts_over: bool,
    /// The last line is not finished.
    is_open: bool,
    is_full: bool,
}

const TAB: usize = 8;

impl Printed {
    pub fn lines(&self) -> &[Line] {
        &self.lines
    }

    /// More was printed than is kept.
    pub fn is_full(&self) -> bool {
        self.is_full
    }

    pub fn into_lines(self) -> Vec<Line> {
        self.lines
    }

    /// Goes on with the last line, although it was finished.
    pub fn append(&mut self, bytes: &[u8]) {
        self.is_open = !self.lines.is_empty();
        self.push(bytes, usize::MAX);
        self.is_open = false;
    }

    pub fn push(&mut self, bytes: &[u8], most: usize) {
        let mut bytes = [std::mem::take(&mut self.rest).as_slice(), bytes].concat();
        let whole = whole(&bytes);
        self.rest = bytes.split_off(whole);
        let text = String::from_utf8_lossy(&bytes);
        let mut rest = &*text;
        while let Some(c) = rest.chars().next() {
            if c == '\u{1b}' {
                let end = sequence(rest.as_bytes()).unwrap_or(rest.len());
                self.control(&rest[..end]);
                rest = &rest[end..];
                continue;
            }
            rest = &rest[c.len_utf8()..];
            match c {
                '\n' => {
                    if !self.is_open {
                        self.open(most);
                    }
                    self.is_open = false;
                    self.starts_over = false;
                }
                '\r' => self.starts_over = true,
                '\t' => {
                    let len = self
                        .lines
                        .last()
                        .map_or(0, |line| line.text.chars().count());
                    let at = if self.is_open { len % TAB } else { 0 };
                    for _ in at..TAB {
                        self.put(' ', most);
                    }
                }
                c if c.is_control() => {}
                c => self.put(c, most),
            }
        }
    }

    fn open(&mut self, most: usize) {
        self.is_open = true;
        if self.lines.len() < most {
            self.lines.push(Line::default());
        } else {
            self.is_full = true;
        }
    }

    fn put(&mut self, c: char, most: usize) {
        if !self.is_open {
            self.open(most);
        }
        if self.is_full {
            return;
        }
        let Some(line) = self.lines.last_mut() else {
            return;
        };
        if std::mem::take(&mut self.starts_over) {
            *line = Line::default();
        }
        let start = line.text.len();
        line.text.push(c);
        let end = line.text.len();
        match line.spans.last_mut() {
            Some((range, style)) if *style == self.style => range.end = end,
            _ => line.spans.push((start..end, self.style)),
        }
    }

    /// Only colours count. Everything else moves a cursor that is not there.
    fn control(&mut self, sequence: &str) {
        let Some(codes) = sequence
            .strip_prefix("\u{1b}[")
            .and_then(|sequence| sequence.strip_suffix('m'))
        else {
            return;
        };
        let mut codes = codes
            .split([';', ':'])
            .map(|code| code.parse::<u8>().unwrap_or(0));
        while let Some(code) = codes.next() {
            let style = &mut self.style;
            match code {
                0 => *style = Style::default(),
                1 => style.is_bold = true,
                2 => style.is_dim = true,
                4 => style.is_underlined = true,
                7 => style.is_reversed = true,
                22 => (style.is_bold, style.is_dim) = (false, false),
                24 => style.is_underlined = false,
                27 => style.is_reversed = false,
                30..=37 => style.ink = Some(Ink::Palette(code - 30)),
                90..=97 => style.ink = Some(Ink::Palette(code - 90 + 8)),
                39 => style.ink = None,
                38 | 48 => {
                    let mut next = || codes.next().unwrap_or(0);
                    let ink = match next() {
                        5 => Some(Ink::Palette(next())),
                        2 => Some(Ink::Rgb(next(), next(), next())),
                        _ => None,
                    };
                    if code == 38 {
                        style.ink = ink;
                    }
                }
                _ => {}
            }
        }
    }
}

/// The length of the control sequence at the beginning, if it is complete.
fn sequence(bytes: &[u8]) -> Option<usize> {
    match bytes.get(1)? {
        b'[' => {
            let end = bytes[2..].iter().position(|b| (0x40..=0x7e).contains(b))?;
            Some(end + 3)
        }
        // A title or a link. It ends with a bell or with `ESC \`.
        b']' => {
            let end = bytes.iter().position(|b| *b == 7).map(|ix| ix + 1);
            let other = bytes.windows(2).position(|pair| pair == b"\x1b\\");
            let other = other.map(|ix| ix + 2);
            end.into_iter().chain(other).min()
        }
        b if b.is_ascii() => Some(2),
        _ => Some(1),
    }
}

/// How many bytes can be read now: a character or a sequence that has only begun waits.
fn whole(bytes: &[u8]) -> usize {
    // Nothing that is meant as a sequence is longer.
    let tail = bytes.len().saturating_sub(256);
    if let Some(at) = bytes[tail..].iter().rposition(|b| *b == 0x1b)
        && sequence(&bytes[tail + at..]).is_none()
    {
        return tail + at;
    }
    match std::str::from_utf8(bytes) {
        Err(error) if error.error_len().is_none() => error.valid_up_to(),
        // Something wrong further ahead may hide an open end. It is shown as it is.
        _ => bytes.len(),
    }
}

/// The text alone, for the history and the clipboard.
pub fn plain(bytes: &[u8]) -> String {
    let mut printed = Printed::default();
    printed.push(bytes, usize::MAX);
    let lines: Vec<_> = printed.lines.into_iter().map(|line| line.text).collect();
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn printed(pieces: &[&[u8]]) -> Vec<Line> {
        let mut printed = Printed::default();
        for piece in pieces {
            printed.push(piece, 100);
        }
        printed.lines
    }

    #[test]
    fn colours_are_the_same_wherever_the_output_is_cut() {
        let text = "\u{1b}[33mabc\u{1b}[m \u{1b}[1;38;5;208mдва\u{1b}[0m\n\nend".as_bytes();
        let whole = printed(&[text]);
        assert_eq!(whole.len(), 3);
        assert_eq!(whole[0].text, "abc два");
        assert_eq!(whole[0].spans[0].1.ink, Some(Ink::Palette(3)));
        assert_eq!(whole[0].spans[2].1.ink, Some(Ink::Palette(208)));
        assert!(whole[0].spans[2].1.is_bold);
        for at in 1..text.len() {
            assert_eq!(printed(&[&text[..at], &text[at..]]), whole, "cut at {at}");
        }
    }

    #[test]
    fn progress_stays_on_one_line() {
        let lines = printed(&[b"Counting:  5%\rCounting: 100%\rCounting: 100%, done.\nnext\r\n"]);
        let text: Vec<_> = lines.iter().map(|line| &*line.text).collect();
        assert_eq!(text, ["Counting: 100%, done.", "next"]);
    }

    #[test]
    fn titles_links_and_bad_characters_do_no_harm() {
        assert_eq!(
            plain(b"\x1b]8;;https://a\x1b\\link\x1b]8;;\x07\x1b[K\ta\xff"),
            "link    a\u{fffd}"
        );
    }

    #[test]
    fn it_does_not_grow_for_ever() {
        let mut printed = Printed::default();
        printed.push(b"a\nb\nc\nd\n", 2);
        assert_eq!(printed.lines().len(), 2);
        assert!(printed.is_full());
    }
}
