//! What the commits of a project say about it: who, when, how much and where.
//!
//! [`Repo::statistics`] reads them once. [`Statistics::digest`] counts what a page shows about a
//! part of them, without Git, so another period or person costs nothing.

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    sync::Arc,
};

use gix::ObjectId;

use crate::{GitCommand, Refs, Repo, Result};

const DAY: i64 = 24 * 60 * 60;
/// Weeks in the calendar: a year, and the week it began in.
pub const WEEKS: usize = 53;
/// Points in the small curve of a person.
pub const TREND: usize = 24;
/// The upper ends of the groups of sizes, in changed lines. The last group has none.
pub const SIZES: [u32; 5] = [10, 50, 200, 500, 1000];

/// One commit, as far as it can be counted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fact {
    pub id: ObjectId,
    /// When it was written, in seconds since the Unix epoch.
    pub time: i64,
    /// The clock of its author: seconds east of UTC.
    pub offset: i32,
    /// An index into [`Statistics::people`].
    pub person: usize,
    pub is_merge: bool,
    pub summary: Box<str>,
    /// `None` until its lines were counted. A merge changes nothing by itself.
    pub changes: Option<Arc<[Touched]>>,
}

/// What a commit did to a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Touched {
    pub path: Arc<str>,
    pub added: u32,
    pub removed: u32,
}

impl Fact {
    fn lines(&self) -> (u64, u64) {
        let changes = self.changes.iter().flat_map(|changes| changes.iter());
        changes.fold((0, 0), |(added, removed), file| {
            (
                added + u64::from(file.added),
                removed + u64::from(file.removed),
            )
        })
    }

    /// The day on the clock of its author.
    fn day(&self) -> i64 {
        (self.time + i64::from(self.offset)).div_euclid(DAY)
    }
}

#[derive(Clone, Debug, Default)]
pub struct Statistics {
    /// Newest first. Stashes are no commits of the project.
    pub commits: Vec<Fact>,
    pub people: Vec<Arc<str>>,
}

/// Which commits to count.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Slice {
    /// Only the last so many days.
    pub days: Option<u32>,
    pub person: Option<usize>,
}

/// How much time one point of a curve stands for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Span {
    #[default]
    Day,
    Week,
    Month,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Bucket {
    /// Its first day, counted from the Unix epoch.
    pub day: i64,
    pub commits: u32,
    pub added: u64,
    pub removed: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Totals {
    pub commits: usize,
    pub merges: usize,
    pub people: usize,
    pub active_days: usize,
    pub added: u64,
    pub removed: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Person {
    /// An index into [`Statistics::people`].
    pub ix: usize,
    pub commits: usize,
    pub added: u64,
    pub removed: u64,
    /// Days with at least one commit.
    pub active_days: usize,
    /// When the newest one was written.
    pub last: i64,
    /// Commits over the whole period, in equal parts.
    pub trend: Vec<u32>,
}

/// Something with a name that is compared by a number.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ranked {
    pub name: Arc<str>,
    pub commits: usize,
    pub lines: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Big {
    pub id: ObjectId,
    pub summary: Box<str>,
    pub person: usize,
    pub time: i64,
    pub added: u64,
    pub removed: u64,
}

/// A day of the calendar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Day {
    pub commits: u32,
    pub newest: Option<ObjectId>,
}

/// Everything about one [`Slice`].
#[derive(Clone, Debug, Default)]
pub struct Digest {
    pub totals: Totals,
    /// The same number of days before, when the slice has a beginning.
    pub before: Option<Totals>,
    /// The first and the last day that is shown, counted from the Unix epoch.
    pub days: (i64, i64),
    /// Days in a row with commits, at most.
    pub streak: usize,
    pub span: Span,
    /// Without gaps, oldest first.
    pub buckets: Vec<Bucket>,
    /// Weeks from Monday to Sunday, one after another. The first day is `calendar_start`.
    pub calendar: Vec<Day>,
    pub calendar_start: i64,
    /// Commits by day of the week, Monday first, and by hour.
    pub clock: [[u32; 24]; 7],
    /// Commits by changed lines, in the groups of [`SIZES`] and one for the rest.
    pub sizes: [u32; SIZES.len() + 1],
    /// Everybody in the period, also when the slice is about one of them. Most commits first.
    pub people: Vec<Person>,
    pub files: Vec<Ranked>,
    /// Files by the end of their names.
    pub kinds: Vec<Ranked>,
    /// How messages begin.
    pub words: Vec<Ranked>,
    pub biggest: Vec<Big>,
    /// Commits whose lines were not counted.
    pub uncounted: usize,
}

/// More rows than anybody reads.
const RANKED: usize = 12;

impl Repo {
    /// All commits that a branch or a tag leads to, without their lines. What `known` has counted
    /// already is taken from there.
    pub fn statistics(&self, refs: &Refs, known: &Statistics) -> Result<Statistics> {
        let tips = refs
            .head
            .id()
            .into_iter()
            .chain(refs.branches.iter().map(|branch| branch.id))
            .chain(refs.remotes.iter().map(|branch| branch.id))
            .chain(refs.tags.iter().map(|tag| tag.id))
            .collect::<BTreeSet<_>>();
        if tips.is_empty() {
            return Ok(Statistics::default());
        }
        let output = GitCommand::new(["log", "--stdin", "--date=raw"])
            // `%aN` joins people with two names when the project has a `.mailmap`.
            .arg("--format=%H%x1f%P%x1f%ad%x1f%aN%x1f%s")
            .input(lines(tips))
            .run(&self.root())?;
        let mut statistics = parse_facts(&String::from_utf8_lossy(&output));
        let mut counted: HashMap<ObjectId, Arc<[Touched]>> = known
            .commits
            .iter()
            .filter_map(|fact| Some((fact.id, fact.changes.clone()?)))
            .collect();
        for fact in &mut statistics.commits {
            fact.changes = if fact.is_merge {
                Some(Arc::default())
            } else {
                counted.remove(&fact.id)
            };
        }
        Ok(statistics)
    }

    /// Counts the lines of up to `limit` commits that have none yet. Slow: Git compares files.
    pub fn count_lines(&self, statistics: &mut Statistics, limit: usize) -> Result<()> {
        let missing: Vec<_> = statistics
            .commits
            .iter()
            .filter(|fact| fact.changes.is_none())
            .map(|fact| fact.id)
            .take(limit)
            .collect();
        if missing.is_empty() {
            return Ok(());
        }
        let output = GitCommand::new(["log", "--stdin", "--no-walk=unsorted", "--root"])
            .args(["--numstat", "--find-renames", "--no-ext-diff"])
            .arg("--format=%x01%H")
            .input(lines(missing))
            .run(&self.root())?;
        let mut counted = parse_lines(&String::from_utf8_lossy(&output));
        for fact in &mut statistics.commits {
            if let Some(changes) = counted.remove(&fact.id) {
                fact.changes = Some(changes);
            }
        }
        Ok(())
    }
}

fn lines(ids: impl IntoIterator<Item = ObjectId>) -> String {
    ids.into_iter().map(|id| format!("{id}\n")).collect()
}

fn parse_facts(text: &str) -> Statistics {
    let mut statistics = Statistics::default();
    let mut known: HashMap<&str, usize> = HashMap::new();
    for line in text.lines() {
        let mut fields = line.splitn(5, '\x1f');
        let (Some(id), Some(parents), Some(date), Some(name), Some(summary)) = (
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
        ) else {
            continue;
        };
        let Ok(id) = id.parse() else {
            continue;
        };
        let (time, zone) = date.split_once(' ').unwrap_or((date, ""));
        let person = *known.entry(name).or_insert_with(|| {
            statistics.people.push(name.into());
            statistics.people.len() - 1
        });
        statistics.commits.push(Fact {
            id,
            time: time.parse().unwrap_or_default(),
            offset: offset(zone),
            person,
            is_merge: parents.contains(' '),
            summary: summary.into(),
            changes: None,
        });
    }
    statistics
}

/// Seconds from `+0530`.
fn offset(zone: &str) -> i32 {
    let number: i32 = zone.parse().unwrap_or_default();
    // A clock that is wrong by days would move a commit to another week.
    ((number / 100) * 3600 + (number % 100) * 60).clamp(-14 * 3600, 14 * 3600)
}

fn parse_lines(text: &str) -> HashMap<ObjectId, Arc<[Touched]>> {
    // The same few files come again and again.
    let mut paths: HashSet<Arc<str>> = HashSet::new();
    let mut counted = HashMap::new();
    for commit in text.split('\x01').skip(1) {
        let mut rows = commit.lines();
        let Some(Ok(id)) = rows.next().map(str::parse) else {
            continue;
        };
        let touched = rows.filter_map(|row| {
            let mut fields = row.splitn(3, '\t');
            let (added, removed, path) = (fields.next()?, fields.next()?, fields.next()?);
            let path = renamed(path);
            let path = match paths.get(path.as_str()) {
                Some(path) => path.clone(),
                None => {
                    let path: Arc<str> = path.into();
                    paths.insert(path.clone());
                    path
                }
            };
            // Git writes `-` for files that have no lines.
            Some(Touched {
                path,
                added: added.parse().unwrap_or_default(),
                removed: removed.parse().unwrap_or_default(),
            })
        });
        counted.insert(id, touched.collect());
    }
    counted
}

/// The new name from `src/{old => new}/file` or `old => new`.
fn renamed(path: &str) -> String {
    if let Some((start, rest)) = path.split_once('{')
        && let Some((change, end)) = rest.split_once('}')
        && let Some((_, new)) = change.split_once(" => ")
    {
        // A folder that has gone leaves two slashes behind.
        return format!("{start}{new}{end}").replace("//", "/");
    }
    let new = path.split_once(" => ").map_or(path, |(_, new)| new);
    new.to_owned()
}

/// The end of a file name, or the whole name of a file like `Makefile`.
fn kind(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    let name = name.trim_matches('"');
    match name.rfind('.') {
        Some(at) if at > 0 => &name[at..],
        _ => name,
    }
}

/// The first word of a message: `fix(ui): ...` and `Fix ...` begin alike.
fn first_word(summary: &str) -> Option<String> {
    let word: String = summary
        .trim_start()
        .chars()
        .take_while(|c| c.is_alphabetic())
        .collect();
    let mut letters = word.chars();
    let first = letters.next()?;
    Some(
        first
            .to_uppercase()
            .chain(letters.flat_map(char::to_lowercase))
            .collect(),
    )
}

/// Monday is 0. The epoch was a Thursday.
fn weekday(day: i64) -> usize {
    usize::try_from((day + 3).rem_euclid(7)).unwrap_or_default()
}

/// Months since the year 0, from a day since the epoch.
fn month_of(day: i64) -> i64 {
    let (year, month) = civil(day);
    year * 12 + month - 1
}

/// Year and month. The civil calendar algorithm by Howard Hinnant.
fn civil(day: i64) -> (i64, i64) {
    let day = day + 719_468;
    let era = day.div_euclid(146_097);
    let day_of_era = day.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted = (5 * day_of_year + 2) / 153;
    let month = (shifted + 2) % 12 + 1;
    (era * 400 + year_of_era + i64::from(month <= 2), month)
}

/// The first day of a month from [`month_of`].
fn first_day(month: i64) -> i64 {
    let (year, month) = (month.div_euclid(12), month.rem_euclid(12) + 1);
    let year = year - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let year_of_era = year.rem_euclid(400);
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5;
    era * 146_097 + year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year - 719_468
}

impl Span {
    fn for_days(days: i64) -> Self {
        match days {
            ..=92 => Self::Day,
            93..=1100 => Self::Week,
            _ => Self::Month,
        }
    }

    /// The number of the bucket a day is in.
    fn number(self, day: i64) -> i64 {
        match self {
            Self::Day => day,
            Self::Week => (day + 3).div_euclid(7),
            Self::Month => month_of(day),
        }
    }

    fn start(self, number: i64) -> i64 {
        match self {
            Self::Day => number,
            Self::Week => number * 7 - 3,
            Self::Month => first_day(number),
        }
    }
}

fn index(number: i64) -> Option<usize> {
    usize::try_from(number).ok()
}

fn totals<'a>(facts: impl Iterator<Item = &'a Fact>) -> Totals {
    let mut totals = Totals::default();
    let (mut people, mut days) = (HashSet::new(), HashSet::new());
    for fact in facts {
        let (added, removed) = fact.lines();
        totals.commits += 1;
        totals.merges += usize::from(fact.is_merge);
        totals.added += added;
        totals.removed += removed;
        people.insert(fact.person);
        days.insert(fact.day());
    }
    totals.people = people.len();
    totals.active_days = days.len();
    totals
}

fn ranked<K: Into<Arc<str>>>(
    counts: HashMap<K, (usize, u64)>,
    by: impl Fn(&Ranked) -> u64,
) -> Vec<Ranked> {
    let mut all: Vec<_> = counts
        .into_iter()
        .map(|(name, (commits, lines))| Ranked {
            name: name.into(),
            commits,
            lines,
        })
        .collect();
    all.sort_by(|a, b| by(b).cmp(&by(a)).then_with(|| a.name.cmp(&b.name)));
    all.truncate(RANKED);
    all
}

impl Statistics {
    /// Whether the lines of every commit were counted.
    pub fn is_counted(&self) -> bool {
        self.commits.iter().all(|fact| fact.changes.is_some())
    }

    /// Counts a slice. `now` is in seconds since the Unix epoch.
    pub fn digest(&self, slice: Slice, now: i64) -> Digest {
        // East of here it may be tomorrow already. Later than that is a wrong clock.
        let tomorrow = now.div_euclid(DAY) + 1;
        let day_of = |fact: &Fact| fact.day().min(tomorrow);
        let is_chosen = |fact: &&Fact| slice.person.is_none_or(|person| fact.person == person);
        let newest = self.commits.iter().map(day_of).max().unwrap_or(tomorrow);
        // Today is the end, also when nobody has done anything today.
        let last = newest.max(tomorrow - 1);
        let first = match slice.days {
            Some(days) => last - i64::from(days) + 1,
            None => self.commits.iter().map(day_of).min().unwrap_or(last),
        };
        let in_period: Vec<&Fact> = self
            .commits
            .iter()
            .filter(|fact| day_of(fact) >= first)
            .collect();
        let chosen: Vec<&Fact> = in_period.iter().copied().filter(is_chosen).collect();
        let before = slice.days.map(|days| {
            let from = first - i64::from(days);
            totals(
                self.commits
                    .iter()
                    .filter(is_chosen)
                    .filter(|fact| (from..first).contains(&day_of(fact))),
            )
        });

        let span = Span::for_days(last - first + 1);
        let start = span.number(first);
        let mut buckets: Vec<_> = (start..=span.number(last))
            .map(|number| Bucket {
                // The first one may begin before the period.
                day: span.start(number).max(first),
                ..Bucket::default()
            })
            .collect();
        let calendar_start = last - i64::try_from(weekday(last) + (WEEKS - 1) * 7).unwrap_or(0);
        let mut digest = Digest {
            totals: totals(chosen.iter().copied()),
            before,
            days: (first, last),
            streak: streak(chosen.iter().map(|fact| day_of(fact)).collect()),
            span,
            calendar: vec![Day::default(); WEEKS * 7],
            calendar_start,
            people: people(&in_period, first, last, day_of),
            uncounted: chosen.iter().filter(|fact| fact.changes.is_none()).count(),
            ..Digest::default()
        };
        let mut files: HashMap<Arc<str>, (usize, u64)> = HashMap::new();
        let mut kinds: HashMap<&str, (usize, u64)> = HashMap::new();
        let mut words: HashMap<String, (usize, u64)> = HashMap::new();
        for fact in &chosen {
            let day = day_of(fact);
            let (added, removed) = fact.lines();
            if let Some(bucket) = index(span.number(day) - start).and_then(|ix| buckets.get_mut(ix))
            {
                bucket.commits += 1;
                bucket.added += added;
                bucket.removed += removed;
            }
            if let Some(day) =
                index(day - calendar_start).and_then(|ix| digest.calendar.get_mut(ix))
            {
                day.commits += 1;
                // The newest commit comes first.
                day.newest = day.newest.or(Some(fact.id));
            }
            let second = (fact.time + i64::from(fact.offset)).rem_euclid(DAY);
            if let Some(hour) = index(second / 3600) {
                digest.clock[weekday(fact.day())][hour.min(23)] += 1;
            }
            if fact.is_merge {
                continue;
            }
            if let Some(word) = first_word(&fact.summary) {
                words.entry(word).or_default().0 += 1;
            }
            let Some(changes) = &fact.changes else {
                continue;
            };
            let size = SIZES.partition_point(|end| u64::from(*end) < added + removed);
            digest.sizes[size] += 1;
            let mut touched_kinds = HashSet::new();
            for file in changes.iter() {
                let lines = u64::from(file.added) + u64::from(file.removed);
                let entry = files.entry(file.path.clone()).or_default();
                *entry = (entry.0 + 1, entry.1 + lines);
                let kind = kind(&file.path);
                let entry = kinds.entry(kind).or_default();
                *entry = (
                    entry.0 + usize::from(touched_kinds.insert(kind)),
                    entry.1 + lines,
                );
            }
        }
        digest.buckets = buckets;
        digest.files = ranked(files, |file| file.commits as u64);
        digest.kinds = ranked(kinds, |kind| kind.lines);
        digest.words = ranked(words, |word| word.commits as u64);
        digest.biggest = biggest(&chosen);
        digest
    }
}

fn people(facts: &[&Fact], first: i64, last: i64, day_of: impl Fn(&Fact) -> i64) -> Vec<Person> {
    let mut people: HashMap<usize, Person> = HashMap::new();
    let days = last - first + 1;
    let mut active: HashSet<(usize, i64)> = HashSet::new();
    for fact in facts {
        let person = people.entry(fact.person).or_insert_with(|| Person {
            ix: fact.person,
            trend: vec![0; TREND],
            ..Person::default()
        });
        let (added, removed) = fact.lines();
        person.commits += 1;
        person.added += added;
        person.removed += removed;
        person.last = person.last.max(fact.time);
        person.active_days += usize::from(active.insert((fact.person, day_of(fact))));
        let part = index((day_of(fact) - first) * TREND as i64 / days);
        if let Some(count) = part.and_then(|part| person.trend.get_mut(part)) {
            *count += 1;
        }
    }
    let mut people: Vec<_> = people.into_values().collect();
    people.sort_by_key(|person| (std::cmp::Reverse(person.commits), person.ix));
    people
}

fn streak(days: BTreeSet<i64>) -> usize {
    let (mut longest, mut now, mut last) = (0, 0, None);
    for day in days {
        now = if last == Some(day - 1) { now + 1 } else { 1 };
        longest = longest.max(now);
        last = Some(day);
    }
    longest
}

fn biggest(facts: &[&Fact]) -> Vec<Big> {
    let mut all: Vec<_> = facts
        .iter()
        .map(|fact| (fact.lines(), fact))
        .filter(|((added, removed), _)| added + removed > 0)
        .collect();
    all.sort_by_key(|((added, removed), _)| std::cmp::Reverse(added + removed));
    all.truncate(8);
    all.into_iter()
        .map(|((added, removed), fact)| Big {
            id: fact.id,
            summary: fact.summary.clone(),
            person: fact.person,
            time: fact.time,
            added,
            removed,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_renamed_file_has_its_new_name() {
        assert_eq!(renamed("src/{old => new}/a.rs"), "src/new/a.rs");
        assert_eq!(renamed("src/{old => }/a.rs"), "src/a.rs");
        assert_eq!(renamed("a.rs => b.rs"), "b.rs");
        assert_eq!(renamed("{plain}.rs"), "{plain}.rs");
    }

    #[test]
    fn names_are_cut_where_it_helps() {
        assert_eq!(kind("a/b.min.js"), ".js");
        assert_eq!(kind("a/.gitignore"), ".gitignore");
        assert_eq!(kind("Makefile"), "Makefile");
        assert_eq!(first_word("fix(ui): x").as_deref(), Some("Fix"));
        assert_eq!(first_word("Исправить это").as_deref(), Some("Исправить"));
        assert_eq!(first_word("#12"), None);
    }

    #[test]
    fn days_weeks_and_months_begin_where_they_should() {
        assert_eq!(weekday(0), 3);
        for day in (-1000..60_000).step_by(17) {
            for span in [Span::Day, Span::Week, Span::Month] {
                let start = span.start(span.number(day));
                assert!(start <= day && span.number(start) == span.number(day));
                assert_ne!(span.number(start - 1), span.number(day));
            }
        }
        assert_eq!(weekday(Span::Week.start(3000)), 0);
        assert_eq!(offset("+0530"), 19_800);
        assert_eq!(offset("-0330"), -12_600);
    }

    #[test]
    fn days_in_a_row_are_counted_once() {
        assert_eq!(streak([1, 2, 3, 7, 8].into()), 3);
        assert_eq!(streak(BTreeSet::new()), 0);
    }
}
