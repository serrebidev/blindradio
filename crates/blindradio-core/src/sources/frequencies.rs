//! What is where on shortwave and below, from the schedules Eike Bierwirth collects as EiBi
//! (<http://www.eibispace.de>), free for programs to use. One file a season, read once a day at most.
//! `data/eibi-names.tsv` holds the names behind its codes, from its own notes.

use crate::net::get_if_changed;
use crate::Result;
use jiff::civil::{Date, DateTime, Weekday};
use jiff::{ToSpan, tz::TimeZone};
use std::collections::HashMap;
use std::ops::RangeInclusive;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, RwLock};
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

const FILE: &str = "eibi.csv";
const TAG_FILE: &str = "eibi.tag";
const RECHECK: Duration = Duration::from_secs(24 * 60 * 60);
const DEADLINE: Duration = Duration::from_secs(20);
const DAY: u16 = 24 * 60;
/// Where a Morse station's tone sits in the sideband it is heard on.
const TONE: u64 = 700;

/// Names by kind (`L`anguage, `C`ountry, `T`arget) and code.
static NAMES: LazyLock<HashMap<(&str, &str), &str>> = LazyLock::new(|| {
	include_str!("../../data/eibi-names.tsv").lines()
		.filter_map(|l| {
			let mut parts = l.split('\t');
			Some(((parts.next()?, parts.next()?), parts.next()?))
		})
		.collect()
});

#[derive(Clone, Debug, PartialEq)]
enum Days {
	Daily,
	/// One bit a weekday, Monday first.
	Week(u8),
	/// Day and month.
	Date(i8, i8),
	/// The first to the fifth such weekday of a month; 0 is the last.
	Nth(i8, Weekday),
	/// The schedule cannot say when: irregular, a test, a reserve.
	Unsure,
}

/// One entry of the schedule.
#[derive(Clone, Debug, PartialEq)]
pub struct Broadcast {
	pub hz: u64,
	/// `am`, `usb` or `lsb`.
	pub mode: &'static str,
	pub station: String,
	language: String,
	/// Where the station belongs, and whom it is meant for.
	country: String,
	target: String,
	/// Minutes into the day, UTC.
	start: u16,
	end: u16,
	days: Days,
	/// As the schedule writes them.
	day_text: String,
	/// Day and month it starts and stops, where that is not the whole season.
	from: Option<(i8, i8)>,
	until: Option<(i8, i8)>,
}

fn weekday(text: &str) -> Option<i8> {
	["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"].iter().position(|d| *d == text).map(|i| i as i8 + 1)
}

fn days(text: &str) -> Days {
	const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
	let day = |number: i8| Weekday::from_monday_one_offset(number).ok();
	if matches!(text, "" | "USB" | "LSB") {
		return Days::Daily;
	}
	if text.bytes().all(|b| (b'1'..=b'7').contains(&b)) {
		return Days::Week(text.bytes().fold(0, |week, b| week | 1 << (b - b'1')));
	}
	// `24Dec`
	if let Some(at) = text.find(|c: char| !c.is_ascii_digit()).filter(|at| *at > 0)
		&& let Some(month) = MONTHS.iter().position(|m| *m == &text[at..])
		&& let Ok(number) = text[..at].parse()
	{
		return Days::Date(number, month as i8 + 1);
	}
	// `1.Sa`, `Last7`
	let nth = text.strip_prefix("Last").map(|d| (0, d))
		.or_else(|| text.split_once('.').and_then(|(n, d)| Some((n.parse().ok().filter(|n| (1..=5).contains(n))?, d))));
	if let Some((nth, name)) = nth {
		return weekday(name).or_else(|| name.parse().ok()).and_then(day).map_or(Days::Unsure, |d| Days::Nth(nth, d));
	}
	// `Mo-Fr`, `Fr-Mo`, `Tu,Th`, `SaSu`
	let mut week = 0u8;
	for part in text.split(',') {
		let run = part.split_once('-').and_then(|(from, to)| Some((weekday(from)?, weekday(to)?)));
		if let Some((from, to)) = run {
			let mut at = from;
			loop {
				week |= 1 << (at - 1);
				if at == to {
					break;
				}
				at = at % 7 + 1;
			}
			continue;
		}
		let names = part.as_bytes().chunks(2).map(|c| std::str::from_utf8(c).ok().and_then(weekday)).collect::<Option<Vec<_>>>();
		let Some(names) = names.filter(|n| !n.is_empty()) else {
			return Days::Unsure;
		};
		week = names.iter().fold(week, |week, d| week | 1 << (d - 1));
	}
	Days::Week(week)
}

impl Days {
	fn on(&self, date: Date) -> bool {
		match self {
			Days::Daily => true,
			Days::Week(week) => week & 1 << date.weekday().to_monday_zero_offset() != 0,
			Days::Date(day, month) => (date.day(), date.month()) == (*day, *month),
			Days::Nth(0, day) => date.weekday() == *day && date.day() + 7 > date.days_in_month(),
			Days::Nth(nth, day) => date.weekday() == *day && (date.day() - 1) / 7 + 1 == *nth,
			Days::Unsure => false,
		}
	}
}

/// The names behind `E` or `A,F`.
fn languages(code: &str) -> String {
	code.split(',').filter_map(|c| NAMES.get(&("L", c)).copied()).collect::<Vec<_>>().join(" and ")
}

/// The place behind `Eu`, `SAf` or a country's code.
fn target(code: &str) -> String {
	if let Some(name) = NAMES.get(&("T", code)).or_else(|| NAMES.get(&("C", code))) {
		return (*name).to_owned();
	}
	let side = match code.chars().next() {
		Some('N') => "northern",
		Some('E') => "eastern",
		Some('S') => "southern",
		Some('W') => "western",
		Some('C') => "central",
		_ => return String::new(),
	};
	NAMES.get(&("T", &code[1..])).map(|name| format!("{side} {name}")).unwrap_or_default()
}

/// `2412`: day, then month.
fn day_month(text: &str) -> Option<(i8, i8)> {
	let number: u16 = text.parse().ok().filter(|_| text.len() == 4)?;
	let (day, month) = ((number / 100) as i8, (number % 100) as i8);
	((1..=31).contains(&day) && (1..=12).contains(&month)).then_some((day, month))
}

fn minutes(text: &str) -> Option<u16> {
	let number: u16 = text.parse().ok().filter(|_| text.len() == 4)?;
	Some(number / 100 * 60 + number % 100).filter(|m| *m <= DAY && number % 100 < 60)
}

/// One line: frequency; times; days; country; station; language; target; site; kind; start; stop.
fn broadcast(line: &str) -> Option<Broadcast> {
	let fields: Vec<&str> = line.trim_end().split(';').collect();
	let [khz, times, day_text, country, station, language, to, _, kind, from, until] = fields[..] else {
		return None;
	};
	// Its author keeps entries that are off the air, and signals that are only an echo of another.
	if kind == "8" || matches!(day_text, "harm" | "imod") {
		return None;
	}
	let khz: f64 = khz.parse().ok().filter(|k| (10.0..=30_000.0).contains(k))?;
	let (start, end) = times.split_once('-')?;
	let hz = (khz * 1000.0).round() as u64;
	let (hz, mode) = match language {
		// Heard as a tone in a sideband.
		"-CW" => (hz.saturating_sub(TONE), "usb"),
		"-HF" | "-TY" => (hz, "usb"),
		_ if day_text == "LSB" => (hz, "lsb"),
		_ if day_text == "USB" || station.contains("Volmet") => (hz, "usb"),
		_ => (hz, "am"),
	};
	Some(Broadcast {
		hz,
		mode,
		station: crate::station::known(station)?,
		language: languages(language),
		country: NAMES.get(&("C", country)).copied().unwrap_or_default().to_owned(),
		target: target(to),
		start: minutes(start)?,
		end: minutes(end)?,
		days: days(day_text),
		day_text: day_text.to_owned(),
		from: day_month(from),
		until: day_month(until),
	})
}

fn read(body: &[u8]) -> Vec<Broadcast> {
	// Latin-1: each byte is its own character.
	let text: String = body.iter().map(|b| char::from(*b)).collect();
	text.lines().filter_map(broadcast).collect()
}

/// `day` and `month` in the year that puts them nearest to `today`.
fn nearest(today: Date, (day, month): (i8, i8)) -> Option<Date> {
	(-1..=1)
		.filter_map(|year| Date::new(today.year() + year, month, day).ok())
		.min_by_key(|d| (*d - today).get_days().abs())
}

impl Broadcast {
	/// Scheduled at `now`, UTC. Entries that cannot say when are not.
	pub fn on(&self, now: DateTime) -> bool {
		let at = now.hour() as u16 * 60 + now.minute() as u16;
		let on = |date: Date| {
			self.days.on(date)
				&& self.from.is_none_or(|d| nearest(date, d).is_none_or(|d| d <= date))
				&& self.until.is_none_or(|d| nearest(date, d).is_none_or(|d| date <= d))
		};
		if self.start < self.end {
			return (self.start..self.end).contains(&at) && on(now.date());
		}
		// Over midnight: the small hours belong to the day before.
		at >= self.start && on(now.date())
			|| at < self.end && now.date().yesterday().is_ok_and(on)
	}

	/// `9410 kHz, BBC, English, to eastern Africa, from United Kingdom, 05:00 to 07:00 UTC`.
	pub fn label(&self) -> String {
		// As the schedule has it, not where a Morse tone is tuned.
		let khz = self.listed_hz() as f64 / 1000.0;
		let time = |m: u16| format!("{:02}:{:02}", m / 60, m % 60);
		let mut text = format!("{khz} kHz, {}", self.station);
		for (words, part) in [("{place}".to_owned(), &self.language), (patois::t("to {place}"), &self.target), (patois::t("from {place}"), &self.country)] {
			if !part.is_empty() {
				text += &format!(", {}", words.replace("{place}", part));
			}
		}
		text += &if self.start == 0 && self.end == DAY {
			format!(", {}", patois::t("all day"))
		} else {
			format!(", {}", patois::t("{start} to {end} UTC").replace("{start}", &time(self.start)).replace("{end}", &time(self.end)))
		};
		if !matches!(self.day_text.as_str(), "" | "USB" | "LSB") {
			text += &format!(", {}", self.day_text);
		}
		text
	}

	fn is_morse(&self) -> bool {
		NAMES.get(&("L", "-CW")).is_some_and(|name| self.language == *name)
	}

	fn listed_hz(&self) -> u64 {
		if self.is_morse() { self.hz + TONE } else { self.hz }
	}

	/// Every word of `text` fits: a frequency in kHz, a range of them (`9400-9900`), or part of
	/// the station, language, country or target.
	fn fits(&self, text: &str) -> bool {
		const LEAST_KHZ: f64 = 100.0;
		let khz = self.listed_hz() as f64 / 1000.0;
		let number = |t: &str| t.parse::<f64>().ok().filter(|n| n.is_finite() && *n >= LEAST_KHZ);
		let mut words = Vec::new();
		for word in text.split_whitespace() {
			if word.eq_ignore_ascii_case("khz") {
				continue;
			}
			let range = word.split_once('-').and_then(|(a, b)| Some((number(a)?, number(b)?)));
			let fits = match (range, number(word)) {
				(Some((low, high)), _) => (low..=high).contains(&khz),
				// 9410 finds 9410.5 too.
				(None, Some(n)) => khz >= n && khz < n + 1.0,
				_ => {
					words.push(word);
					true
				}
			};
			if !fits {
				return false;
			}
		}
		let said = [&self.station, &self.language, &self.country, &self.target].map(String::as_str).join(" ");
		words.is_empty() || super::holds_words(&said, &words.join(" "))
	}
}

/// Entries that fit `text`, inside `reach` in Hz; with `now`, only those scheduled then.
pub fn search(all: &[Broadcast], text: &str, reach: RangeInclusive<u64>, now: Option<DateTime>) -> Vec<Broadcast> {
	all.iter()
		.filter(|b| reach.contains(&b.hz) && now.is_none_or(|now| b.on(now)) && b.fits(text))
		.cloned()
		.collect()
}

pub fn utc_now() -> DateTime {
	TimeZone::UTC.to_datetime(jiff::Timestamp::now())
}

/// The season's file: `b26` runs from the last Sunday of October 2026 to that of March 2027.
fn season(today: Date) -> String {
	let last_sunday = |month: i8| Date::new(today.year(), month, 31).ok()
		.and_then(|d| d.checked_sub(i64::from(d.weekday().to_sunday_zero_offset()).days()).ok())
		.unwrap_or(today);
	let (summer, winter) = (last_sunday(3), last_sunday(10));
	let (letter, year) = if today < summer {
		('b', today.year() - 1)
	} else if today < winter {
		('a', today.year())
	} else {
		('b', today.year())
	};
	format!("{letter}{:02}", year % 100)
}

type Kept = (Instant, Arc<Vec<Broadcast>>);

pub(super) struct Frequencies {
	base: String,
	read: Mutex<Option<Kept>>,
	dir: RwLock<Option<PathBuf>>,
}

impl Frequencies {
	pub(super) fn new(base: String) -> Frequencies {
		Frequencies { base, read: Mutex::default(), dir: RwLock::default() }
	}

	pub(super) fn set_dir(&self, dir: PathBuf) {
		if let Ok(mut d) = self.dir.write() {
			*d = Some(dir);
		}
	}

	fn file(&self, name: &str) -> Option<PathBuf> {
		Some(self.dir.read().ok()?.as_ref()?.join(name))
	}

	fn save(&self, body: &[u8], tag: Option<&str>) {
		if let (Some(file), Some(tag_file)) = (self.file(FILE), self.file(TAG_FILE)) {
			let _ = file.parent().map(std::fs::create_dir_all);
			let _ = std::fs::write(file, body);
			let _ = std::fs::write(tag_file, tag.unwrap_or_default());
		}
	}

	pub(super) async fn all(&self, client: &reqwest::Client) -> Result<Arc<Vec<Broadcast>>> {
		let mut held = self.read.lock().await;
		if let Some((at, all)) = &*held
			&& at.elapsed() < RECHECK
		{
			return Ok(all.clone());
		}
		let file = self.file(FILE);
		let saved = file.as_ref().and_then(|f| std::fs::read(f).ok()).filter(|b| !read(b).is_empty());
		let fresh = file.and_then(|f| f.metadata().ok()?.modified().ok()?.elapsed().ok()).is_some_and(|age| age < RECHECK);
		let body = match saved {
			Some(body) if fresh => body,
			saved => {
				let tag = self.file(TAG_FILE).and_then(|f| std::fs::read_to_string(f).ok()).filter(|t| !t.is_empty());
				let url = format!("{}/sked-{}.csv", self.base, season(utc_now().date()));
				// Only a copy we hold may be asked for by tag: without one a 304 leaves nothing.
				let ask = saved.as_ref().and(tag.as_deref());
				match (get_if_changed(client, &url, ask, DEADLINE).await, saved) {
					(Ok(Some((body, tag))), saved) => {
						if read(&body).is_empty() {
							// A page about something else, under the same address.
							saved.ok_or_else(|| crate::CoreError::Http(patois::t("Bad reply")))?
						} else {
							self.save(&body, tag.as_deref());
							body.to_vec()
						}
					}
					(Ok(None), Some(body)) => {
						// Looked at today.
						self.save(&body, tag.as_deref());
						body
					}
					(Ok(None), None) => return Err(crate::CoreError::Http(patois::t("Bad reply"))),
					// Between seasons the new file can be late: the old one is mostly right.
					(Err(_), Some(body)) => body,
					(Err(e), None) => return Err(e),
				}
			}
		};
		let all = Arc::new(read(&body));
		*held = Some((Instant::now(), all.clone()));
		Ok(all)
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn at(text: &str) -> DateTime {
		text.parse().unwrap()
	}

	fn one(line: &str) -> Broadcast {
		broadcast(line).unwrap()
	}

	#[test]
	fn an_entry_reads_as_a_sentence() {
		let bbc = one("9410;0500-0700;;G;BBC;E;EAf;/ASC;1;;[1226]\r");
		assert_eq!((bbc.hz, bbc.mode), (9_410_000, "am"));
		assert_eq!(bbc.label(), "9410 kHz, BBC, English, to eastern Africa, from United Kingdom, 05:00 to 07:00 UTC");
		let two = one("6070.5;0000-2400;irr;D;Channel 292;E,D;Eu;r;1;;");
		assert_eq!(two.label(), "6070.5 kHz, Channel 292, English and German, to Europe, from Germany, all day, irr");
		assert!(broadcast("9410;0500-0700;;G;BBC;E;Af;;8;;").is_none(), "off the air");
		assert!(broadcast("kHz;Time(UTC);Days;ITU;Station;Lng;Target;Remarks;P;Start;Stop").is_none());
		assert!(broadcast("9410;0500").is_none());
	}

	#[test]
	fn some_need_a_sideband() {
		assert_eq!(one("5450;0000-2400;;G;RAF Volmet;E;Eu;;1;;").mode, "usb");
		assert_eq!(one("5000;0000-2400;LSB;D;X;E;Eu;;1;;").mode, "lsb");
		let morse = one("17.2;0730-0830;24Dec;S;SAQ Grimeton;-CW;Glo;gr;6;1712;2412");
		assert_eq!((morse.hz, morse.mode), (16_500, "usb"));
		assert!(morse.label().starts_with("17.2 kHz, SAQ Grimeton, Morse Station"), "{}", morse.label());
	}

	#[test]
	fn days_read_every_form() {
		let week = |text: &str| match days(text) {
			Days::Week(week) => (1..=7).filter(|d| week & 1 << (d - 1) != 0).collect::<Vec<u8>>(),
			other => panic!("{text}: {other:?}"),
		};
		assert_eq!(week("Mo-Fr"), [1, 2, 3, 4, 5]);
		assert_eq!(week("Fr-Mo"), [1, 5, 6, 7]);
		assert_eq!(week("Tu,Th"), [2, 4]);
		assert_eq!(week("SaSu"), [6, 7]);
		assert_eq!(week("1245"), [1, 2, 4, 5]);
		assert_eq!(days("24Dec"), Days::Date(24, 12));
		assert_eq!(days("1.Sa"), Days::Nth(1, Weekday::Saturday));
		assert_eq!(days("Last7"), Days::Nth(0, Weekday::Sunday));
		for text in ["irr", "alt", "tent", "Ram", "é", "1.", "9.Sa"] {
			assert_eq!(days(text), Days::Unsure, "{text}");
		}
	}

	#[test]
	fn what_is_on_now() {
		let on = |line: &str, when: &str| one(line).on(at(when));
		// 2026-12-30 is a Wednesday.
		assert!(on("9410;0500-0700;Mo-Fr;G;BBC;E;Af;;1;;", "2026-12-30T05:00"));
		assert!(!on("9410;0500-0700;Mo-Fr;G;BBC;E;Af;;1;;", "2026-12-30T07:00"));
		assert!(!on("9410;0500-0700;SaSu;G;BBC;E;Af;;1;;", "2026-12-30T05:00"));
		// Tuesday's programme goes on into Wednesday.
		assert!(on("9410;2300-0100;Tu;G;BBC;E;Af;;1;;", "2026-12-30T00:30"));
		assert!(!on("9410;2300-0100;Tu;G;BBC;E;Af;;1;;", "2026-12-30T23:30"));
		assert!(on("9410;0000-2400;;G;BBC;E;Af;;1;;", "2026-12-30T23:59"));
		assert!(on("9410;0000-2400;1.Sa;G;BBC;E;Af;;1;;", "2027-01-02T12:00"));
		assert!(on("9410;0000-2400;Last7;G;BBC;E;Af;;1;;", "2027-01-31T12:00"));
		assert!(!on("9410;0000-2400;Last7;G;BBC;E;Af;;1;;", "2027-01-24T12:00"));
		// Day and month, over the new year.
		assert!(on("9410;0000-2400;;G;BBC;E;Af;;6;2412;0601", "2026-12-30T12:00"));
		assert!(!on("9410;0000-2400;;G;BBC;E;Af;;6;0701;0803", "2026-12-30T12:00"));
		assert!(!on("9410;0000-2400;irr;G;BBC;E;Af;;1;;", "2026-12-30T12:00"));
	}

	#[test]
	fn a_search_takes_words_and_frequencies() {
		let all = read(b"9410;0500-0700;;G;BBC;E;EAf;;1;;\n9410.5;0000-2400;;D;R\xe1dio X;D;Eu;;1;;\n15000;0000-2400;;USA;WWV;-TS;NAm;;1;;\n");
		let found = |text: &str| search(&all, text, 0..=30_000_000, None).iter().map(|b| b.station.clone()).collect::<Vec<_>>();
		assert_eq!(found("9410"), ["BBC", "R\u{e1}dio X"]);
		assert_eq!(found("9000-9999 kHz english"), ["BBC"]);
		assert_eq!(found("radio"), ["R\u{e1}dio X"]);
		assert_eq!(found("united states"), ["WWV"]);
		assert_eq!(found("").len(), 3);
		assert_eq!(search(&all, "", 14_000_000..=16_000_000, None).len(), 1);
		assert_eq!(search(&all, "", 0..=30_000_000, Some(at("2026-12-30T12:00"))).len(), 2);
	}

	#[test]
	fn seasons_change_on_the_last_sunday() {
		for (day, file) in [
			("2026-12-30", "b26"), ("2027-01-01", "b26"), ("2027-03-27", "b26"), ("2027-03-28", "a27"),
			("2027-10-30", "a27"), ("2027-10-31", "b27"),
		] {
			assert_eq!(season(day.parse().unwrap()), file, "{day}");
		}
	}
}
