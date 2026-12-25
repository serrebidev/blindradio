//! How well a station answers what was typed in Search. Lower is better.

use super::{SearchQuery, Sort, fold};
use crate::station::Station;

/// How well the name fits, the station's place in its directory's own answer (most of them put
/// the popular ones first), and the directory's place.
pub(super) type Key = (u8, usize, usize);

/// Receivers near a place of that name come after every station.
pub(super) const RECEIVER: u8 = 10;

/// Words that tell no station from another.
fn filler(word: &str) -> bool {
	let number = word.strip_prefix("fm").or_else(|| word.strip_prefix("am")).unwrap_or(word);
	matches!(word, "fm" | "am" | "radio" | "the" | "station" | "online" | "live" | "hd" | "mhz")
		|| (!number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()))
}

fn words(text: &str) -> impl Iterator<Item = String> {
	text.split(|c: char| !c.is_alphanumeric()).map(|w| fold(w).0).filter(|w| !w.is_empty())
}

/// `slam` of "Slam FM", "SLAMFM" and "Radio SLAM! 100.5".
fn core(text: &str) -> Vec<String> {
	words(text)
		.filter(|w| !filler(w))
		.map(|w| w.strip_suffix("fm").filter(|rest| rest.len() > 2).map(Into::into).unwrap_or(w))
		.collect()
}

/// "Slam FM" is SLAM!, and Slam 100.5. A number that was typed has to be there.
pub(super) fn same_name(name: &str, query: &str) -> bool {
	let wanted = core(query);
	!wanted.is_empty()
		&& core(name) == wanted
		&& words(query)
			.filter(|w| w.bytes().all(|b| b.is_ascii_digit()))
			.all(|number| words(name).any(|w| w.trim_start_matches(|c: char| !c.is_ascii_digit()) == number))
}

/// The name without its filler, to ask a directory that lists "Slam FM" as SLAM!.
pub(super) fn plainer(query: &str) -> Option<String> {
	let plain = core(query).join(" ");
	let digits = query.bytes().any(|b| b.is_ascii_digit());
	(!digits && plain.len() > 2 && plain != words(query).collect::<Vec<_>>().join(" ")).then_some(plain)
}

fn fit(station: &Station, query: &str) -> u8 {
	let (name, edges) = fold(&station.name);
	let (wanted, _) = fold(query);
	let call = station.details.call_sign.as_deref().unwrap_or_default();
	// Where `word` sits as a whole word, or only begins at one.
	let whole = |word: &str| {
		name.match_indices(word).any(|(at, _)| edges.contains(&at) && edges.contains(&(at + word.len())))
	};
	let begins = |word: &str| name.match_indices(word).any(|(at, _)| edges.contains(&at));
	if name == wanted || fold(call).0 == wanted {
		0
	} else if same_name(&station.name, query) || same_name(call, query) {
		1
	} else if name.starts_with(&wanted) && edges.contains(&wanted.len()) {
		2
	} else if whole(&wanted) {
		3
	} else if words(query).all(|w| whole(&w)) {
		4
	} else if words(query).all(|w| begins(&w)) {
		5
	} else {
		6
	}
}

/// `index`: the station's place in the answer of the directory at `rank`.
pub(super) fn key(station: &Station, q: &SearchQuery, index: usize, rank: usize) -> Key {
	if q.sort != Sort::default() {
		// An order somebody chose stays as the directory gave it.
		return (0, rank, index);
	}
	// The first result plays, so one its directory says will not play comes after every station
	// whose name begins with what was typed.
	let dead = if station.details.unavailable.is_some() { 3 } else { 0 };
	(fit(station, q.name.trim()) + dead, index, rank)
}

#[cfg(test)]
mod tests {
	use super::*;

	fn fits(name: &str, query: &str) -> u8 {
		let station = Station {
			id: name.into(),
			name: name.into(),
			url: "http://x".into(),
			source: Default::default(),
			info: None,
			details: Default::default(),
		};
		fit(&station, query)
	}

	#[test]
	fn the_station_itself_comes_before_names_that_only_hold_the_word() {
		let order = ["SLAM!", "Slam 100.5", "SLAM! Hardstyle", "Power Slam Radio", "Slammin' Vinyl", "Radio Islam"];
		let fits: Vec<u8> = order.iter().map(|name| fits(name, "slam")).collect();
		assert_eq!(fits, [0, 1, 2, 3, 5, 6]);
	}

	#[test]
	fn filler_words_do_not_hide_a_station() {
		assert!(same_name("SLAM!", "slam fm") && same_name("SLAMFM", "slam radio"));
		assert!(!same_name("SLAM! Hardstyle", "slam fm"));
		assert!(!same_name("Radio 2", "radio 1"), "nothing left to compare");
		assert!(!same_name("Veronica", "veronica 2") && same_name("Veronica FM2", "veronica 2"));
		assert_eq!(plainer("Slam FM").as_deref(), Some("slam"));
		assert_eq!((plainer("slam"), plainer("radio 1"), plainer("BBC Radio 2")), (None, None, None));
		assert!(fits("Radio 10", "radio 10") < fits("Radio 100", "radio 10"));
		assert!(fits("Capital FM", "capital fm") < fits("Capital", "capital fm"));
	}
}
