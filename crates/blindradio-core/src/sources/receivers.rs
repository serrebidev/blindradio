//! Radios people share on the web, from their public lists: FM-DX by country, KiwiSDR and
//! OpenWebRX. Playing one is `receiver.rs`.

use super::{Node, answers};
use crate::net::get_bytes_within;
use crate::receiver::Kind;
use crate::station::{Details, Source, Station, known};
use crate::{CoreError, Result};
use reqwest::{Client, Url};
use serde_json::Value;
use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

pub(super) const ROOT: &str = "receivers";
const CACHE_AGE: Duration = Duration::from_secs(15 * 60);
const KINDS: [(&str, Kind); 3] =
	[("fmdx", Kind::FmDx), ("kiwi", Kind::Kiwi), ("webrx", Kind::OpenWebRx)];

/// What there is to hear, before the name of the software.
fn title(kind: Kind) -> &'static str {
	match kind {
		Kind::FmDx => "FM Radio (FM-DX)",
		Kind::Kiwi => "Shortwave (KiwiSDR)",
		Kind::OpenWebRx => "Many Bands (OpenWebRX)",
	}
}

type Cached = Mutex<Option<(Instant, Arc<Vec<Station>>)>>;

pub(super) struct Receivers {
	/// In the order of `KINDS`.
	lists: [(String, Cached); 3],
}

fn folder(id: String, name: &str) -> Node {
	Node::Folder { id, name: name.into() }
}

/// Flags, antennas and other pictures, some eight in a row: a screen reader says every one.
fn picture(c: char) -> bool {
	matches!(c, '\u{200d}' | '\u{20e3}' | '\u{2600}'..='\u{27bf}' | '\u{2b00}'..='\u{2bff}' | '\u{fe0f}' | '\u{1f000}'..='\u{1faff}' | '\u{e0000}'..='\u{e007f}')
}

/// Text from a list: one line without pictures, and an escape some names carry twice (`\\u26f0`) undone.
fn text(value: &Value) -> Option<String> {
	let raw = value.as_str()?;
	let raw = if raw.contains("\\u") {
		serde_json::from_str(&format!("\"{raw}\"")).unwrap_or_else(|_| raw.to_owned())
	} else {
		raw.to_owned()
	};
	let line = |text: &str| known(&text.split_whitespace().collect::<Vec<_>>().join(" "));
	line(&raw.replace(picture, " ")).or_else(|| line(&raw))
}

/// `place` joins the name when it is not in there already: Search looks at names.
fn station(kind: Kind, name: String, address: &Value, place: Option<String>, country: Option<String>) -> Option<Station> {
	let url = Url::parse(address.as_str()?.trim()).ok()?;
	if !matches!(url.scheme(), "http" | "https") || crate::page::is_local(&url) || !url.username().is_empty() {
		return None;
	}
	// Signs in front: typing the first letter in a list would not find it.
	let name = match name.trim_start_matches(|c: char| !c.is_alphanumeric() && c != '(') {
		"" => name,
		plain => plain.to_owned(),
	};
	let slug = KINDS.iter().find(|(_, k)| *k == kind)?.0;
	let lower = name.to_lowercase();
	let name = match &place {
		Some(p) if !lower.contains(&p.to_lowercase()) => format!("{name}, {p}"),
		_ => name,
	};
	// The dial must not open the ones beside the one playing.
	crate::receiver::remember(url.as_str());
	Some(Station {
		id: format!("{slug}:{url}"),
		name,
		url: url.to_string(),
		source: Source::Network(kind.label().into()),
		info: Some(match &country {
			Some(c) => format!("{}, {c}", kind.label()),
			None => kind.label().into(),
		}),
		details: Details {
			genre: Some("Radio receiver".into()),
			country,
			location: place,
			homepage: Some(url.to_string()),
			..Details::default()
		},
	})
}

fn fm_dx(list: &Value) -> Vec<Station> {
	const ONLINE: u64 = 1;
	list["dataset"].as_array().into_iter().flatten()
		.filter(|r| r["status"].as_u64() == Some(ONLINE))
		.filter_map(|r| {
			// ISO's formal names: `United Kingdom of Great Britain and Northern Ireland (the)`.
			let country = text(&r["countryName"]).map(|c| {
				let c = c.trim_end_matches("(the)").trim();
				c.strip_suffix(" of Great Britain and Northern Ireland").unwrap_or(c).to_owned()
			});
			station(Kind::FmDx, text(&r["name"])?, &r["url"], text(&r["city"]), country)
		})
		.collect()
}

fn kiwi(list: &Value) -> Vec<Station> {
	list["receivers"].as_array().into_iter().flatten()
		.filter(|r| {
			// `ext_api`: the slots its owner gives to programs other than its own page.
			r["ext_api"].as_u64().unwrap_or(0) > 0
				&& r["status"] == "active"
				&& r["offline"] != true
				&& r["flagged"] != true
		})
		.filter_map(|r| station(Kind::Kiwi, text(&r["name"])?, &r["url"], text(&r["loc"]), None))
		.collect()
}

/// Receiverbook's map page holds its list as one line of script. Only its OpenWebRX rows: it knows
/// the KiwiSDRs too, but not which are open to other programs.
fn open_web_rx(page: &str) -> Vec<Station> {
	let list = page.split_once("var receivers = ")
		.and_then(|(_, rest)| {
			serde_json::Deserializer::from_str(rest).into_iter::<Value>().next()?.ok()
		})
		.unwrap_or_default();
	list.as_array().into_iter().flatten()
		.flat_map(|site| {
			let place = text(&site["label"]);
			site["receivers"].as_array().into_iter().flatten()
				.filter(|r| r["type"] == "OpenWebRX")
				.filter_map(move |r| station(Kind::OpenWebRx, text(&r["label"])?, &r["url"], place.clone(), None))
		})
		.collect()
}

impl Receivers {
	pub(super) fn new(fmdx: String, kiwi: String, receiverbook: String) -> Self {
		Self { lists: [fmdx, kiwi, receiverbook].map(|url| (url, Mutex::new(None))) }
	}

	/// Ready before the first search asks.
	pub(super) async fn warm(&self, client: &Client) {
		let _ = tokio::join!(self.list(client, 0), self.list(client, 1), self.list(client, 2));
	}

	async fn list(&self, client: &Client, at: usize) -> Result<Arc<Vec<Station>>> {
		let (url, cache) = &self.lists[at];
		let mut cache = cache.lock().await;
		if let Some((read, rows)) = &*cache
			&& read.elapsed() < CACHE_AGE
		{
			return Ok(rows.clone());
		}
		let body = get_bytes_within(client, url, Duration::from_secs(30)).await?;
		let mut rows = match KINDS[at].1 {
			Kind::OpenWebRx => open_web_rx(&String::from_utf8_lossy(&body)),
			kind => {
				let list = serde_json::from_slice(&body)
					.map_err(|_| CoreError::Http("Bad reply".into()))?;
				if kind == Kind::FmDx { fm_dx(&list) } else { kiwi(&list) }
			}
		};
		let mut seen = HashSet::new();
		rows.retain(|s| seen.insert(s.url.clone()));
		// Many names open with a flag or an antenna sign: sort by the first letter or digit.
		rows.sort_by_cached_key(|s| {
			s.name.trim_start_matches(|c: char| !c.is_alphanumeric()).to_lowercase()
		});
		let rows = Arc::new(rows);
		*cache = Some((Instant::now(), rows.clone()));
		Ok(rows)
	}

	pub(super) async fn children(&self, client: &Client, id: &str) -> Result<Vec<Node>> {
		let mut path = id.splitn(3, '/').skip(1);
		let Some(slug) = path.next() else {
			return Ok(KINDS.map(|(slug, kind)| folder(format!("{ROOT}/{slug}"), title(kind))).into());
		};
		let Some(at) = KINDS.iter().position(|(s, _)| *s == slug) else {
			return Ok(vec![]);
		};
		let rows = self.list(client, at).await?;
		let country = path.next();
		if KINDS[at].1 == Kind::FmDx && country.is_none() {
			let countries: BTreeSet<&str> =
				rows.iter().map(|s| s.details.country.as_deref().unwrap_or(ELSEWHERE)).collect();
			return Ok(countries.into_iter().map(|c| folder(format!("{id}/{c}"), c)).collect());
		}
		Ok(rows.iter()
			.filter(|s| country.is_none_or(|c| s.details.country.as_deref().unwrap_or(ELSEWHERE) == c))
			.cloned()
			.map(Node::Station)
			.collect())
	}

	/// A list that fails leaves the others' answers.
	pub(super) async fn search(&self, client: &Client, name: &str) -> Result<Vec<Station>> {
		let (a, b, c) = tokio::join!(self.list(client, 0), self.list(client, 1), self.list(client, 2));
		Ok([a, b, c].into_iter()
			.flatten()
			.flat_map(|rows| rows.iter().filter(|s| answers(s, name)).cloned().collect::<Vec<_>>())
			.collect())
	}
}

const ELSEWHERE: &str = "Other";

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::json;

	#[test]
	fn lists_keep_what_can_play() {
		let fm = fm_dx(&json!({"dataset": [
			{"name": " Cheltenham", "city": "Cheltenham", "url": "https://a.example", "status": 1,
				"countryName": "United Kingdom of Great Britain and Northern Ireland (the)"},
			{"name": "Off", "url": "https://b.example", "status": 0},
			{"name": "Home", "url": "http://192.168.1.4", "status": 1},
		]}));
		assert_eq!(fm.len(), 1);
		assert_eq!((fm[0].name.as_str(), fm[0].details.country.as_deref()), ("Cheltenham", Some("United Kingdom")));
		let kiwis = kiwi(&json!({"receivers": [
			{"name": "\\u26f0 Hill 🇳🇱🇳🇱 \\u25ba", "loc": "Assen", "url": "http://k.example:8073", "status": "active", "offline": false, "ext_api": 2},
			{"name": "Web only", "url": "http://l.example:8073", "status": "active", "offline": false, "ext_api": 0},
			{"name": "Unknown", "url": "http://m.example:8073", "status": "active", "offline": false},
		]}));
		assert_eq!(kiwis.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["Hill ►, Assen"]);
		let web = open_web_rx(r#"<script>var receivers = [{"label":"Bern","receivers":[
			{"label":"HF","url":"http://o.example/","type":"OpenWebRX"},
			{"label":"K","url":"http://p.example/","type":"KiwiSDR"}]}];
			var x = 1;</script>"#);
		assert_eq!(web.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["HF, Bern"]);
		assert!(open_web_rx("<html>changed</html>").is_empty());
	}
}
