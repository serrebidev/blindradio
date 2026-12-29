//! Radios people share on the web, from their public lists: FM-DX, KiwiSDR, OpenWebRX and
//! SpyServer, sorted by what there is to hear and by country. Playing one is `receiver.rs`.

use super::{Node, answers};
use crate::net::get_bytes_within;
use crate::receiver::{AMERICAN, Kind, Want, web_bands};
use crate::station::{Details, Source, Station, known};
use crate::{CoreError, Result};
use futures_util::StreamExt;
use reqwest::{Client, Url};
use serde_json::Value;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

pub(super) const ROOT: &str = "receivers";
const CACHE_AGE: Duration = Duration::from_secs(15 * 60);
/// A list that did not answer is asked again sooner.
const RETRY_AGE: Duration = Duration::from_secs(60);
/// The bands an owner set up change rarely.
const BANDS_AGE: Duration = Duration::from_secs(60 * 60);
const ASK: Duration = Duration::from_secs(5);
/// Receivers asked at the same time.
const ASKED_AT_ONCE: usize = 48;
/// SpyServers one search tries to reach.
const SEARCH_ASKS: usize = 12;
/// A receiver farther than this from every place with a known country gets none.
const NEAR_KM: f64 = 150.0;
const ELSEWHERE: &str = "Other";

fn title(want: Want) -> &'static str {
	match want {
		Want::Fm => "FM Radio",
		Want::Am => "AM and Shortwave",
		Want::Dab => "Digital Radio (DAB)",
		Want::Talk => "Aircraft, Marine and Two-Way (VHF and UHF)",
	}
}

/// A receiver from any of the lists.
#[derive(Clone, Debug)]
struct Row {
	kind: Kind,
	station: Station,
	at: Option<(f64, f64)>,
	/// OpenWebRX, where a list says so: it receives below 30 MHz, and above.
	low: bool,
	high: bool,
}

/// A place with a known country.
struct Point {
	at: (f64, f64),
	country: String,
	city: Option<String>,
	host: Option<String>,
}

type Bands = Vec<(String, (u64, u64))>;
/// When the list was read, how long it stays good, and the list.
type Kept = (Instant, Duration, Arc<Vec<Row>>);

pub(super) struct Receivers {
	/// FM-DX, KiwiSDR, Receiverbook, rx-tx.info, Airspy.
	lists: [String; 5],
	rows: Mutex<Option<Kept>>,
	/// What OpenWebRX receivers said they are set up for, by address. `None`: no answer.
	bands: Mutex<HashMap<String, (Instant, Option<Bands>)>>,
}

fn folder(id: String, name: &str) -> Node {
	Node::Folder { id, name: name.into() }
}

/// Flags, antennas and other pictures, some eight in a row: a screen reader says every one.
fn picture(c: char) -> bool {
	matches!(c, '\u{200d}' | '\u{20e3}' | '\u{2600}'..='\u{27bf}' | '\u{2b00}'..='\u{2bff}' | '\u{fe0f}' | '\u{1f000}'..='\u{1faff}' | '\u{e0000}'..='\u{e007f}')
}

/// One line without pictures, starting with a letter or digit: typing the first letter in a list
/// would not find it otherwise.
pub(crate) fn plain(text: &str) -> String {
	let line = |text: &str| known(&text.split_whitespace().collect::<Vec<_>>().join(" "));
	let line = line(&text.replace(picture, " ")).or_else(|| line(text)).unwrap_or_default();
	match line.trim_start_matches(|c: char| !c.is_alphanumeric() && c != '(') {
		"" => line,
		plain => plain.to_owned(),
	}
}

/// Text from a list, with an escape some names carry twice (`\\u26f0`) undone.
fn text(value: &Value) -> Option<String> {
	let raw = value.as_str()?;
	let raw = if raw.contains("\\u") {
		serde_json::from_str(&format!("\"{raw}\"")).unwrap_or_else(|_| raw.to_owned())
	} else {
		raw.to_owned()
	};
	known(&plain(&raw))
}

fn country_of(code: &str) -> Option<String> {
	let code = code.trim().to_uppercase();
	let name = super::moondust::country_name(&code);
	(name != code && !name.is_empty()).then(|| name.to_owned())
}

/// `place` joins the name when it is not in there already: Search looks at names.
fn row(kind: Kind, name: String, address: &str, place: Option<String>, country: Option<String>) -> Option<Row> {
	let url = Url::parse(address.trim()).ok()?;
	// The rules for local addresses read web ones.
	let web = Url::parse(&address.trim().replacen("sdr://", "http://", 1)).ok()?;
	let scheme = if kind == Kind::SpyServer { url.scheme() == "sdr" } else { matches!(url.scheme(), "http" | "https") };
	if !scheme || crate::page::is_local(&web) || !url.username().is_empty() {
		return None;
	}
	let lower = name.to_lowercase();
	let name = match &place {
		Some(p) if !lower.contains(&p.to_lowercase()) => format!("{name}, {p}"),
		_ => name,
	};
	// The dial must not open the ones beside the one playing.
	crate::receiver::remember(url.as_str());
	Some(Row {
		kind,
		station: Station {
			id: format!("{}:{url}", match kind {
				Kind::FmDx => "fmdx",
				Kind::Kiwi => "kiwi",
				Kind::OpenWebRx => "webrx",
				Kind::SpyServer => "spy",
			}),
			name,
			url: url.to_string(),
			source: Source::Network(kind.label().into()),
			info: None,
			details: Details {
				genre: Some("Radio receiver".into()),
				country,
				location: place,
				homepage: (kind != Kind::SpyServer).then(|| url.to_string()),
				..Details::default()
			},
		},
		at: None,
		low: true,
		high: true,
	})
}

/// `[54.7, 9.3]`, as numbers or as text.
fn place(pair: &Value) -> Option<(f64, f64)> {
	let part = |v: &Value| v.as_f64().or_else(|| v.as_str()?.trim().parse().ok());
	Some((part(&pair[0])?, part(&pair[1])?)).filter(|at| *at != (0.0, 0.0))
}

fn fm_dx(list: &Value) -> Vec<Row> {
	const ONLINE: u64 = 1;
	list["dataset"].as_array().into_iter().flatten()
		.filter(|r| r["status"].as_u64() == Some(ONLINE))
		.filter_map(|r| {
			let country = r["country"].as_str().and_then(country_of).or_else(|| text(&r["countryName"]));
			let row = row(Kind::FmDx, text(&r["name"])?, r["url"].as_str()?, text(&r["city"]), country)?;
			Some(Row { at: place(&r["coords"]), ..row })
		})
		.collect()
}

fn kiwi(list: &Value) -> Vec<Row> {
	list["receivers"].as_array().into_iter().flatten()
		.filter(|r| {
			// `ext_api`: the slots its owner gives to programs other than its own page.
			r["ext_api"].as_u64().unwrap_or(0) > 0
				&& r["status"] == "active"
				&& r["offline"] != true
				&& r["flagged"] != true
		})
		.filter_map(|r| {
			let row = row(Kind::Kiwi, text(&r["name"])?, r["url"].as_str()?, text(&r["loc"]), None)?;
			Some(Row { at: place(&r["gps"]), ..row })
		})
		.collect()
}

/// Receiverbook's map page holds its list as one line of script. Only its OpenWebRX rows: it knows
/// the KiwiSDRs too, but not which are open to other programs.
fn open_web_rx(page: &str) -> Vec<Row> {
	let list = page.split_once("var receivers = ")
		.and_then(|(_, rest)| {
			serde_json::Deserializer::from_str(rest).into_iter::<Value>().next()?.ok()
		})
		.unwrap_or_default();
	list.as_array().into_iter().flatten()
		.flat_map(|site| {
			let label = text(&site["label"]);
			let at = place(&site["location"]["coordinates"]).map(|(long, lat)| (lat, long));
			site["receivers"].as_array().into_iter().flatten()
				.filter(|r| r["type"] == "OpenWebRX")
				.filter_map(move |r| {
					let row = row(Kind::OpenWebRx, text(&r["label"])?, r["url"].as_str()?, label.clone(), None)?;
					Some(Row { at, ..row })
				})
		})
		.collect()
}

/// What tells a receiver from others, however its address is written.
fn host(url: &str) -> Option<String> {
	let url = Url::parse(url.trim()).ok()?;
	Some(format!("{}:{}{}", url.host_str()?.to_lowercase(), url.port_or_known_default()?, url.path().trim_end_matches('/')))
}

/// rx-tx.info's map page: every receiver with its country, and OpenWebRX ones other lists lack.
fn rx_tx(page: &str) -> (Vec<Row>, Vec<Point>) {
	fn between<'a>(text: &'a str, from: &str, to: &str) -> Option<&'a str> {
		Some(text.split_once(from)?.1.split_once(to)?.0)
	}
	let line = |html: &str| known(&plain(&scraper::Html::parse_fragment(html).root_element().text().collect::<String>()));
	let (mut rows, mut points) = (Vec::new(), Vec::new());
	for part in page.split("data-lat=\"").skip(1) {
		let read = || {
			let at = (part.split_once('"')?.0.parse().ok()?, between(part, "data-lng=\"", "\"")?.parse().ok()?);
			let url = between(part, "<a href=\"", "\"")?.replace("&amp;", "&");
			let country = country_of(between(part, "<b>", "</b>")?)?;
			let city = line(between(part, "</b>:", "<br")?);
			let row = between(part, "<br />\nOpenWebRX [", "]").and_then(|bands| {
				let row = row(Kind::OpenWebRx, line(between(part, "<h3>", "</h3>")?)?, &url, city.clone(), Some(country.clone()))?;
				let has = |names: &[&str]| bands.split(", ").any(|b| names.contains(&b));
				Some(Row { at: Some(at), low: has(&["LF", "MF", "HF"]), high: has(&["VHF", "UHF"]), ..row })
			});
			Some((row, Point { at, country, city, host: host(&url) }))
		};
		if let Some((row, point)) = read() {
			rows.extend(row);
			points.push(point);
		}
	}
	(rows, points)
}

/// Airspy's list of SpyServers, those that reach the whole FM band and have a place free. It lists
/// many that nobody outside can reach: `Receivers::hears` asks.
fn spy_servers(list: &Value) -> Vec<Row> {
	let list = list.as_array().or_else(|| list.as_object()?.values().find_map(Value::as_array));
	list.into_iter().flatten()
		.filter(|r| {
			let number = |key: &str| r[key].as_u64().unwrap_or(0);
			r["online"] == true
				&& number("currentClientCount") < number("maxClients")
				&& (1..=88_000_000).contains(&number("minimumFrequency"))
				&& number("maximumFrequency") >= 107_500_000
		})
		.filter_map(|r| {
			let said = |key: &str, nothing: &str| text(&r[key]).filter(|t| !t.eq_ignore_ascii_case(nothing));
			let name = said("generalDescription", "no description")
				.or_else(|| said("ownerName", "anonymous"))
				.or_else(|| text(&r["deviceType"]))?;
			let at = &r["antennaLocation"];
			let at = at["lat"].as_f64().zip(at["long"].as_f64()).filter(|at| *at != (0.0, 0.0));
			let region = if at.is_some_and(|(_, long)| long < -30.0) { format!("#{AMERICAN}") } else { String::new() };
			let url = format!("sdr://{}:{}{region}", r["streamingHost"].as_str()?.trim(), r["streamingPort"].as_u64()?);
			Some(Row { at, low: false, ..row(Kind::SpyServer, name, &url, None, None)? })
		})
		.collect()
}

fn km((lat, long): (f64, f64), (lat2, long2): (f64, f64)) -> f64 {
	let (a, b) = (lat.to_radians(), lat2.to_radians());
	let half = |d: f64| (d / 2.0).sin().powi(2);
	let h = half(b - a) + a.cos() * b.cos() * half((long2 - long).to_radians());
	2.0 * 6371.0 * h.sqrt().min(1.0).asin()
}

/// One list of all, each with its country where that can be told.
fn joined(mut rows: Vec<Row>, more: Vec<Row>, mut points: Vec<Point>) -> Vec<Row> {
	points.extend(rows.iter().filter_map(|r| Some(Point {
		at: r.at?,
		country: r.station.details.country.clone()?,
		city: r.station.details.location.clone(),
		host: None,
	})));
	let by_host: HashMap<&str, usize> = points.iter().enumerate().filter_map(|(i, p)| Some((p.host.as_deref()?, i))).collect();
	let bands: HashMap<String, (bool, bool)> = more.iter().filter_map(|r| Some((host(&r.station.url)?, (r.low, r.high)))).collect();
	rows.extend(more);
	let mut seen = HashSet::new();
	rows.retain(|r| seen.insert((r.kind, host(&r.station.url).unwrap_or_else(|| r.station.url.clone()))));
	for r in &mut rows {
		let host = host(&r.station.url);
		if r.kind == Kind::OpenWebRx
			&& let Some((low, high)) = host.as_ref().and_then(|h| bands.get(h))
		{
			(r.low, r.high) = (*low, *high);
		}
		if r.station.details.country.is_none() {
			let point = host.and_then(|h| by_host.get(h.as_str())).map(|i| &points[*i]).or_else(|| {
				let at = r.at?;
				points.iter()
					// Cheap first: most are on another continent.
					.filter(|p| (p.at.0 - at.0).abs() < 2.0)
					.map(|p| (km(p.at, at), p))
					.filter(|(far, _)| *far <= NEAR_KM)
					.min_by(|a, b| a.0.total_cmp(&b.0))
					.map(|(_, p)| p)
			});
			r.station.details.country = point.map(|p| p.country.clone());
			if r.kind == Kind::SpyServer
				&& let Some(city) = point.and_then(|p| p.city.as_ref())
			{
				r.station.name = format!("{}, near {city}", r.station.name);
			}
		}
		let label = r.kind.label();
		r.station.info = Some(match &r.station.details.country {
			Some(c) => format!("{label}, {c}"),
			None => label.into(),
		});
	}
	rows.sort_by_cached_key(|r| r.station.name.to_lowercase());
	rows
}

/// Ready to play for `want`: an OpenWebRX receiver goes to a band that has it.
fn wanting(row: &Row, want: Want) -> Station {
	let mut station = row.station.clone();
	if row.kind == Kind::OpenWebRx
		&& let Ok(mut url) = Url::parse(&station.url)
	{
		url.set_fragment(Some(want.id()));
		station.url = url.into();
		station.id = format!("webrx:{}", station.url);
		crate::receiver::remember(&station.url);
	}
	station
}

impl Row {
	/// As far as the lists tell.
	fn may_have(&self, want: Want) -> bool {
		match self.kind {
			Kind::FmDx | Kind::SpyServer => want == Want::Fm,
			Kind::Kiwi => want == Want::Am,
			Kind::OpenWebRx => if want == Want::Am { self.low } else { self.high },
		}
	}

	fn country(&self) -> &str {
		self.station.details.country.as_deref().unwrap_or(ELSEWHERE)
	}
}

impl Receivers {
	pub(super) fn new(lists: [String; 5]) -> Self {
		Self { lists, rows: Mutex::default(), bands: Mutex::default() }
	}

	/// Ready before the first search asks.
	pub(super) async fn warm(&self, client: &Client) {
		let _ = self.rows(client).await;
	}

	/// A list that fails leaves the others' rows.
	async fn rows(&self, client: &Client) -> Result<Arc<Vec<Row>>> {
		let mut cache = self.rows.lock().await;
		if let Some((read, age, rows)) = &*cache
			&& read.elapsed() < *age
		{
			return Ok(rows.clone());
		}
		let get = |i: usize| get_bytes_within(client, &self.lists[i], Duration::from_secs(20));
		let (a, b, c, d, e) = tokio::join!(get(0), get(1), get(2), get(3), get(4));
		let replies = [&a, &b, &c, &d, &e];
		let all = replies.iter().all(|r| r.is_ok());
		if replies.iter().all(|r| r.is_err()) {
			return Err(a.err().unwrap_or_else(|| CoreError::Http("Unreachable".into())));
		}
		let rows = tokio::task::spawn_blocking(move || {
			let json = |body: Result<bytes::Bytes>| -> Value {
				body.ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
			};
			let page = |body: Result<bytes::Bytes>| body.map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
			let (more, points) = rx_tx(&page(d));
			let mut rows = fm_dx(&json(a));
			rows.extend(kiwi(&json(b)));
			rows.extend(open_web_rx(&page(c)));
			rows.extend(spy_servers(&json(e)));
			joined(rows, more, points)
		})
		.await
		.map_err(|_| CoreError::Http("Bad reply".into()))?;
		if rows.is_empty() {
			return Err(CoreError::Http("Bad reply".into()));
		}
		let rows = Arc::new(rows);
		*cache = Some((Instant::now(), if all { CACHE_AGE } else { RETRY_AGE }, rows.clone()));
		Ok(rows)
	}

	/// The bands of an OpenWebRX receiver, by its own word.
	async fn bands(&self, client: &Client, url: &str) -> Option<Bands> {
		if let Some((read, bands)) = self.bands.lock().await.get(url)
			&& read.elapsed() < BANDS_AGE
		{
			return bands.clone();
		}
		let status = Url::parse(url).ok()?.join("status.json").ok()?;
		let bands = get_bytes_within(client, status.as_str(), ASK).await.ok()
			.and_then(|body| serde_json::from_slice::<Value>(&body).ok())
			.map(|status| web_bands(&status));
		self.bands.lock().await.insert(url.to_owned(), (Instant::now(), bands.clone()));
		bands
	}

	async fn hears(&self, client: &Client, row: &Row, want: Want) -> bool {
		match row.kind {
			Kind::FmDx | Kind::Kiwi => true,
			Kind::OpenWebRx => self.bands(client, &row.station.url).await
				.is_some_and(|bands| bands.iter().any(|(name, range)| want.fits(name, *range))),
			Kind::SpyServer => match Url::parse(&row.station.url) {
				Ok(url) => crate::receiver::spy_answers(&url, Duration::from_secs(4)).await,
				Err(_) => false,
			},
		}
	}

	/// Those of `rows` that have it now, in the same order.
	async fn hearing(&self, client: &Client, rows: Vec<Row>, want: Want) -> Vec<Row> {
		futures_util::stream::iter(rows)
			.map(|row| async move {
				let hears = self.hears(client, &row, want).await;
				hears.then_some(row)
			})
			.buffered(ASKED_AT_ONCE)
			.filter_map(std::future::ready)
			.collect()
			.await
	}

	pub(super) async fn children(&self, client: &Client, id: &str) -> Result<Vec<Node>> {
		let mut path = id.splitn(3, '/').skip(1);
		let Some(slug) = path.next() else {
			return Ok(Want::ALL.map(|w| folder(format!("{ROOT}/{}", w.id()), title(w))).into());
		};
		let Some(want) = Want::ALL.into_iter().find(|w| w.id() == slug) else {
			return Ok(vec![]);
		};
		let country = path.next();
		let mut rows: Vec<Row> = self.rows(client).await?.iter()
			.filter(|r| r.may_have(want) && country.is_none_or(|c| r.country() == c))
			.cloned()
			.collect();
		// Few have DAB: without asking, most countries would open empty.
		if country.is_some() || want == Want::Dab {
			rows = self.hearing(client, rows, want).await;
		}
		if country.is_none() {
			let countries: BTreeSet<&str> = rows.iter().map(Row::country).filter(|c| *c != ELSEWHERE).collect();
			let other = rows.iter().any(|r| r.country() == ELSEWHERE).then_some(ELSEWHERE);
			return Ok(countries.into_iter().chain(other).map(|c| folder(format!("{id}/{c}"), c)).collect());
		}
		Ok(rows.iter().map(|r| Node::Station(wanting(r, want))).collect())
	}

	pub(super) async fn search(&self, client: &Client, name: &str) -> Result<Vec<Station>> {
		let rows = self.rows(client).await?;
		let (spy, mut found): (Vec<Row>, Vec<Row>) = rows.iter()
			.filter(|r| answers(&r.station, name))
			.cloned()
			.partition(|r| r.kind == Kind::SpyServer);
		found.extend(self.hearing(client, spy.into_iter().take(SEARCH_ASKS).collect(), Want::Fm).await);
		Ok(found.into_iter().map(|r| r.station).collect())
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::json;

	fn names(rows: &[Row]) -> Vec<&str> {
		rows.iter().map(|r| r.station.name.as_str()).collect()
	}

	#[test]
	fn lists_keep_what_can_play() {
		let fm = fm_dx(&json!({"dataset": [
			{"name": " Cheltenham", "city": "Cheltenham", "url": "https://a.example", "status": 1, "country": "gb", "coords": ["51.9", "-2.07"]},
			{"name": "Off", "url": "https://b.example", "status": 0},
			{"name": "Home", "url": "http://192.168.1.4", "status": 1},
		]}));
		assert_eq!((names(&fm), fm[0].country(), fm[0].at), (vec!["Cheltenham"], "United Kingdom", Some((51.9, -2.07))));
		let kiwis = kiwi(&json!({"receivers": [
			{"name": "\\u26f0 Hill 🇳🇱🇳🇱 \\u25ba", "loc": "Assen", "url": "http://k.example:8073", "status": "active", "offline": false, "ext_api": 2},
			{"name": "Web only", "url": "http://l.example:8073", "status": "active", "offline": false, "ext_api": 0},
			{"name": "Unknown", "url": "http://m.example:8073", "status": "active", "offline": false},
		]}));
		assert_eq!(names(&kiwis), ["Hill ►, Assen"]);
		let web = open_web_rx(r#"<script>var receivers = [{"label":"Bern","location":{"coordinates":[7.4,46.9]},"receivers":[
			{"label":"HF","url":"http://o.example/","type":"OpenWebRX"},
			{"label":"K","url":"http://p.example/","type":"KiwiSDR"}]}];
			var x = 1;</script>"#);
		assert_eq!((names(&web), web[0].at), (vec!["HF, Bern"], Some((46.9, 7.4))));
		assert!(open_web_rx("<html>changed</html>").is_empty());
	}

	#[test]
	fn spy_servers_need_fm_and_a_free_place() {
		let server = |host: &str, used: u32, low: u32| json!({"online": true, "currentClientCount": used, "maxClients": 3,
			"minimumFrequency": low, "maximumFrequency": 1_700_000_000, "streamingHost": host, "streamingPort": 5555,
			"generalDescription": "no description", "ownerName": "anonymous", "deviceType": "RTL-SDR",
			"antennaLocation": {"lat": 40.7, "long": -74.2}});
		let rows = spy_servers(&json!({"servers": [
			server("spy.example", 0, 24_000_000), server("full.example", 3, 24_000_000),
			server("uhf.example", 0, 400_000_000), server("10.0.0.2", 0, 24_000_000),
		]}));
		assert_eq!((names(&rows), rows[0].station.url.as_str()), (vec!["RTL-SDR"], "sdr://spy.example:5555#region=2"));
		assert!(rows[0].station.details.homepage.is_none());
	}

	#[test]
	fn receivers_get_the_country_they_stand_in() {
		let page = r#"<div data-lat="46.95" data-lng="7.45" data-set-marker="true"><h3>Alps &amp; more</h3>
<a href="http://o.example:8073/" rel="nofollow">x</a><br />
JN36: (46.95, 7.45)<br />
<b>CH</b>: Bern<br />
OpenWebRX [HF]</div>
<div data-lat="47.0" data-lng="7.5"><h3>New</h3>
<a href="http://new.example/">x</a><br />
<b>CH</b>: Biel<br />
OpenWebRX [VHF, UHF]</div>"#;
		let (more, points) = rx_tx(page);
		assert_eq!((names(&more), points.len()), (vec!["Alps & more, Bern", "New, Biel"], 2));
		let book = open_web_rx(r#"var receivers = [{"label":"Bern","receivers":[{"label":"Mine","url":"http://o.example:8073","type":"OpenWebRX"}]}];"#);
		let kiwis = kiwi(&json!({"receivers": [
			{"name": "Near", "gps": [46.9, 7.4], "url": "http://k.example:8073", "status": "active", "ext_api": 2},
			{"name": "Sea", "gps": [0.5, -30.0], "url": "http://s.example:8073", "status": "active", "ext_api": 2},
		]}));
		let rows = joined(book.into_iter().chain(kiwis).collect(), more, points);
		assert_eq!(names(&rows), ["Mine, Bern", "Near", "New, Biel", "Sea"], "known by one address, once");
		assert_eq!(rows.iter().map(Row::country).collect::<Vec<_>>(), ["Switzerland", "Switzerland", "Switzerland", ELSEWHERE]);
		assert!(rows[0].may_have(Want::Am) && !rows[0].may_have(Want::Fm) && !rows[2].may_have(Want::Am));
		assert_eq!(wanting(&rows[2], Want::Dab).url, "http://new.example/#dab");
	}
}
