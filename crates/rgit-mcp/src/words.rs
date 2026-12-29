//! How answers are written: short, plain, and never longer than somebody reads.

use std::fmt::Write as _;

/// Letters in one answer. More would push everything else out of the assistant's memory.
const MOST: usize = 40_000;

/// An answer that stops by itself when it is long enough.
#[derive(Default)]
pub struct Answer {
    text: String,
    is_full: bool,
}

impl Answer {
    /// Whether there is room for more.
    pub fn line(&mut self, line: impl AsRef<str>) -> bool {
        let line = line.as_ref();
        if self.is_full || self.text.len() + line.len() > MOST {
            self.is_full = true;
            return false;
        }
        let _ = writeln!(self.text, "{line}");
        true
    }

    pub fn is_full(&self) -> bool {
        self.is_full
    }

    /// `more` says how to get what did not fit.
    pub fn end(mut self, more: &str) -> String {
        if self.is_full {
            let _ = write!(
                self.text,
                "\n[There is more, but this answer is full. {more}]"
            );
        }
        self.text.trim_end().to_owned()
    }
}

/// `2026-12-28 11:49` in UTC.
pub fn date(time: i64) -> String {
    let (days, seconds) = (time.div_euclid(86_400), time.rem_euclid(86_400));
    // Years that begin in March have the odd day at their end.
    let days = days + 719_468;
    let era = days.div_euclid(146_097);
    let day = days.rem_euclid(146_097);
    let year = (day - day / 1_460 + day / 36_524 - day / 146_096) / 365;
    let rest = day - (365 * year + year / 4 - year / 100);
    let month = (5 * rest + 2) / 153;
    let (day, month) = (rest - (153 * month + 2) / 5 + 1, (month + 2) % 12 + 1);
    let year = year + era * 400 + i64::from(month <= 2);
    let (hours, minutes) = (seconds / 3_600, seconds / 60 % 60);
    format!("{year:04}-{month:02}-{day:02} {hours:02}:{minutes:02}")
}

/// `1 file`, `2 files`.
pub fn count(number: usize, what: &str) -> String {
    let many = if number == 1 { "" } else { "s" };
    format!("{number} {what}{many}")
}

/// So much of an id is enough to find the commit again.
pub fn short(id: rgit_core::ObjectId) -> String {
    id.to_hex_with_len(10).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_right() {
        assert_eq!(date(0), "1970-01-01 00:00");
        assert_eq!(date(951_782_400), "2000-02-29 00:00");
        assert_eq!(date(1_798_458_591), "2026-12-28 11:49");
        assert_eq!(date(-1), "1969-12-31 23:59");
    }

    #[test]
    fn an_answer_ends() {
        let mut answer = Answer::default();
        while answer.line("a line") {}
        assert!(answer.is_full() && !answer.line(""));
        let text = answer.end("Ask again.");
        assert!(text.ends_with("Ask again.]") && text.len() < MOST + 100);
    }
}
