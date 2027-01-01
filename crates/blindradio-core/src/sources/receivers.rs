//! Radios people share on the web, from their public lists: FM-DX, KiwiSDR, UberSDR, OpenWebRX and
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
use tokio::sync::{Mutex, OnceCell, mpsc};

pub(super) const ROOT: &str = "receivers";
const CACHE_AGE: Duration = Duration::from_secs(15 * 60);
/// A list that did not answer is asked again sooner.
const RETRY_AGE: Duration = Duration::from_secs(60);
/// Lists up to this old are shown while new ones are read: receivers come and go slowly.
const STALE_AGE: Duration = Duration::from_secs(2 * 60 * 60);
const LIST: Duration = Duration::from_secs(10);
/// What an owner set up changes rarely.
const SETUP_AGE: Duration = Duration::from_secs(60 * 60);
/// A SpyServer fills up and frees up.
const SPY_AGE: Duration = Duration::from_secs(10 * 60);
const SILENT_AGE: Duration = Duration::from_secs(5 * 60);
const ASK: Duration = Duration::from_secs(4);
const ASK_SPY: Duration = Duration::from_secs(2);
/// A folder opens after this long with those that have answered. The rest are still waited for, so
/// the next one opens with them.
const COUNTRY_WAIT: Duration = Duration::from_secs(3);
const EVERYWHERE_WAIT: Duration = Duration::from_secs(12);
/// Receivers asked at the same time. A Mac lets a program open only 256 connections and files.
const ASKED_AT_ONCE: usize = 96;
/// SpyServers one search tries to reach.
const SEARCH_ASKS: usize = 12;
/// A receiver farther than this from every place with a known country gets none.
const NEAR_KM: f64 = 150.0;
/// In ids, so never translated there.
const ELSEWHERE: &str = crate::t("Other");
/// The folder of FM receivers that let their guests tune.
const TUNABLE: &str = "tune";
/// How much of an owner's own words is kept.
const ABOUT_LENGTH: usize = 600;

fn title(want: Want) -> String {
	match want {
		Want::Fm => patois::t("FM Radio"),
		Want::Am => patois::t("AM and Shortwave"),
		Want::Dab => patois::t("Digital Radio (DAB)"),
		Want::Talk => patois::t("Aircraft, Marine and Two-Way (VHF and UHF)"),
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

/// The joined lists.
struct Kept {
	read: Instant,
	/// When to read them again.
	due: Instant,
	/// Every list answered.
	all: bool,
	rows: Arc<Vec<Row>>,
}

/// What a receiver itself said. `None`: nothing, or not what was hoped for.
#[derive(Clone, Default)]
struct Said {
	at: Option<Instant>,
	/// One question at a time: whoever asks meanwhile gets the same answer.
	bands: Arc<OnceCell<Option<Bands>>>,
}

pub(super) struct Receivers {
	/// FM-DX, KiwiSDR, Receiverbook, rx-tx.info, Airspy, UberSDR.
	lists: [String; 6],
	rows: Mutex<Option<Kept>>,
	/// By address. OpenWebRX says what its bands are; a SpyServer that answers, and an FM-DX
	/// receiver that lets guests tune, have an empty list.
	said: parking_lot::Mutex<HashMap<String, Said>>,
}

fn folder(id: String, name: impl Into<String>) -> Node {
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

/// An owner's own words, their lines joined.
fn words(value: &Value) -> Option<String> {
	let lines: Vec<String> = value.as_str()?.lines().filter_map(|l| known(&plain(l))).collect();
	known(&lines.join("; ").chars().take(ABOUT_LENGTH).collect::<String>())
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
	crate::receiver::remember(url.as_str(), kind);
	Some(Row {
		kind,
		station: Station {
			id: format!("{}:{url}", match kind {
				Kind::FmDx => "fmdx",
				Kind::Kiwi => "kiwi",
				Kind::OpenWebRx => "webrx",
				Kind::SpyServer => "spy",
				Kind::Uber => "uber",
			}),
			name,
			url: url.to_string(),
			source: Source::Network(kind.label().into()),
			info: None,
			details: Details {
				genre: Some(patois::t("Radio receiver")),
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
			let mut row = row(Kind::FmDx, text(&r["name"])?, r["url"].as_str()?, text(&r["city"]), country)?;
			row.station.details.about = words(&r["desc"]);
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
			let mut row = row(Kind::Kiwi, text(&r["name"])?, r["url"].as_str()?, text(&r["loc"]), None)?;
			row.station.details.antenna = words(&r["antenna"]);
			// Its options follow, between invisible separators.
			row.station.details.equipment = r["sdr_hw"].as_str()
				.and_then(|hw| hw.split('\u{2063}').next())
				.and_then(|hw| known(&plain(hw)));
			Some(Row { at: place(&r["gps"]), ..row })
		})
		.collect()
}

/// UberSDR's own list, those with a place free that take a listener without a check for robots.
fn uber(list: &Value) -> Vec<Row> {
	list["instances"].as_array().into_iter().flatten()
		.filter(|r| {
			r["is_online"] == true && r["human_check"] != true && r["available_clients"].as_u64().unwrap_or(0) > 0
		})
		.filter_map(|r| {
			let country = r["country_code"].as_str().and_then(country_of).or_else(|| text(&r["country_name"]));
			let name = text(&r["name"]).or_else(|| text(&r["callsign"]))?;
			let mut row = row(Kind::Uber, name, r["public_url"].as_str()?, text(&r["location"]), country)?;
			row.station.details.call_sign = text(&r["callsign"]);
			Some(Row { at: r["latitude"].as_f64().zip(r["longitude"].as_f64()).filter(|at| *at != (0.0, 0.0)), ..row })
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
			let mut row = row(Kind::SpyServer, name, &url, None, None)?;
			row.station.details.equipment = text(&r["deviceType"]);
			Some(Row { at, low: false, ..row })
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
		crate::receiver::remember(&station.url, Kind::OpenWebRx);
	}
	station
}

/// One of the folders under Radio Receivers.
#[derive(Clone, Copy)]
struct Shelf {
	want: Want,
	/// Only receivers whose owner lets any listener tune.
	guests_tune: bool,
}

impl Shelf {
	fn of(slug: &str) -> Option<Shelf> {
		if slug == TUNABLE {
			return Some(Shelf { want: Want::Fm, guests_tune: true });
		}
		Want::ALL.into_iter().find(|w| w.id() == slug).map(|want| Shelf { want, guests_tune: false })
	}

	/// OpenWebRX is left out of the tunable ones: listeners tune there only inside the band it is on.
	fn may_have(self, row: &Row) -> bool {
		row.may_have(self.want) && !(self.guests_tune && row.kind == Kind::OpenWebRx)
	}
}

impl Row {
	/// As far as the lists tell.
	fn may_have(&self, want: Want) -> bool {
		match self.kind {
			Kind::FmDx | Kind::SpyServer => want == Want::Fm,
			Kind::Kiwi | Kind::Uber => want == Want::Am,
			Kind::OpenWebRx => if want == Want::Am { self.low } else { self.high },
		}
	}

	fn country(&self) -> &str {
		self.station.details.country.as_deref().unwrap_or(ELSEWHERE)
	}
}

impl Receivers {
	pub(super) fn new(lists: [String; 6]) -> Arc<Self> {
		Arc::new(Self { lists, rows: Mutex::default(), said: parking_lot::Mutex::default() })
	}

	/// Ready before the first search asks.
	pub(super) async fn warm(self: &Arc<Self>, client: &Client) {
		let _ = self.rows(client).await;
	}

	async fn rows(self: &Arc<Self>, client: &Client) -> Result<Arc<Vec<Row>>> {
		let mut cache = self.rows.lock().await;
		if let Some(kept) = &mut *cache
			&& (Instant::now() < kept.due || kept.read.elapsed() < STALE_AGE)
		{
			if Instant::now() >= kept.due {
				// Nobody else reads them meanwhile.
				kept.due = Instant::now() + RETRY_AGE;
				let (me, client) = (self.clone(), client.clone());
				tokio::spawn(async move {
					if let Ok(new) = me.read(&client).await {
						let mut cache = me.rows.lock().await;
						// A list that failed now would take its rows away.
						if new.all || cache.as_ref().is_none_or(|old| !old.all) {
							*cache = Some(new);
						}
					}
				});
			}
			return Ok(kept.rows.clone());
		}
		let new = self.read(client).await?;
		let rows = new.rows.clone();
		*cache = Some(new);
		Ok(rows)
	}

	/// A list that fails leaves the others' rows.
	async fn read(&self, client: &Client) -> Result<Kept> {
		let get = |i: usize| get_bytes_within(client, &self.lists[i], LIST);
		let (a, b, c, d, e, f) = tokio::join!(get(0), get(1), get(2), get(3), get(4), get(5));
		let replies = [&a, &b, &c, &d, &e, &f];
		let all = replies.iter().all(|r| r.is_ok());
		if replies.iter().all(|r| r.is_err()) {
			return Err(a.err().unwrap_or_else(|| CoreError::Http(patois::t("Unreachable"))));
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
			rows.extend(uber(&json(f)));
			joined(rows, more, points)
		})
		.await
		.map_err(|_| CoreError::Http(patois::t("Bad reply")))?;
		if rows.is_empty() {
			return Err(CoreError::Http(patois::t("Bad reply")));
		}
		let read = Instant::now();
		Ok(Kept { read, due: read + if all { CACHE_AGE } else { RETRY_AGE }, all, rows: Arc::new(rows) })
	}

	/// What the receiver at `url` said lately, or says to `ask` now.
	async fn said(&self, url: &str, good: Duration, ask: impl Future<Output = Option<Bands>>) -> Option<Bands> {
		let answer = {
			let mut all = self.said.lock();
			let said = all.entry(url.to_owned()).or_default();
			let age = if said.bands.get().is_some_and(Option::is_some) { good } else { SILENT_AGE };
			if said.at.is_some_and(|at| at.elapsed() >= age) {
				*said = Said::default();
			}
			said.at.get_or_insert_with(Instant::now);
			said.bands.clone()
		};
		answer.get_or_init(|| ask).await.clone()
	}

	async fn hears(&self, client: &Client, row: &Row, shelf: Shelf) -> bool {
		let url = &row.station.url;
		match row.kind {
			Kind::FmDx if shelf.guests_tune => self.said(url, SETUP_AGE, async {
				let at = Url::parse(url).ok()?;
				let page = get_bytes_within(client, url, ASK).await.ok()?;
				crate::receiver::guests_tune(&at, &String::from_utf8_lossy(&page)).then(Vec::new)
			}).await.is_some(),
			Kind::FmDx | Kind::Kiwi | Kind::Uber => true,
			Kind::OpenWebRx => self.said(url, SETUP_AGE, async {
				let status = Url::parse(url).ok()?.join("status.json").ok()?;
				let body = get_bytes_within(client, status.as_str(), ASK).await.ok()?;
				Some(web_bands(&serde_json::from_slice(&body).ok()?))
			}).await.is_some_and(|bands| bands.iter().any(|(name, range)| shelf.want.fits(name, *range))),
			Kind::SpyServer => self.said(url, SPY_AGE, async {
				crate::receiver::spy_answers(&Url::parse(url).ok()?, ASK_SPY).await.then(Vec::new)
			}).await.is_some(),
		}
	}

	/// Those of `rows` that say within `wait` that they have it now, in the same order. The others
	/// are still asked after that: their answers are kept.
	async fn hearing(self: &Arc<Self>, client: &Client, rows: Vec<Row>, shelf: Shelf, wait: Duration) -> Vec<Row> {
		let deadline = tokio::time::Instant::now() + wait;
		let (tx, mut rx) = mpsc::unbounded_channel();
		let (me, client) = (self.clone(), client.clone());
		tokio::spawn(async move {
			futures_util::stream::iter(rows.into_iter().enumerate())
				.for_each_concurrent(ASKED_AT_ONCE, |(at, row)| {
					let (me, client, tx) = (&me, &client, &tx);
					async move {
						if me.hears(client, &row, shelf).await {
							let _ = tx.send((at, row));
						}
					}
				})
				.await;
		});
		let mut heard = Vec::new();
		while let Ok(Some(one)) = tokio::time::timeout_at(deadline, rx.recv()).await {
			heard.push(one);
		}
		heard.sort_by_key(|(at, _)| *at);
		heard.into_iter().map(|(_, row)| row).collect()
	}

	pub(super) async fn children(self: &Arc<Self>, client: &Client, id: &str) -> Result<Vec<Node>> {
		let mut path = id.splitn(3, '/').skip(1);
		let Some(slug) = path.next() else {
			let mut shelves: Vec<Node> = Want::ALL.map(|w| folder(format!("{ROOT}/{}", w.id()), title(w))).into();
			shelves.insert(1, folder(format!("{ROOT}/{TUNABLE}"), patois::t("FM Radio You Can Tune")));
			return Ok(shelves);
		};
		let Some(shelf) = Shelf::of(slug) else {
			return Ok(vec![]);
		};
		let country = path.next();
		let rows: Vec<Row> = self.rows(client).await?.iter()
			.filter(|r| shelf.may_have(r) && country.is_none_or(|c| r.country() == c))
			.cloned()
			.collect();
		if country.is_some() {
			let rows = self.hearing(client, rows, shelf, COUNTRY_WAIT).await;
			return Ok(rows.iter().map(|r| Node::Station(if shelf.guests_tune { r.station.clone() } else { wanting(r, shelf.want) })).collect());
		}
		let rows = if shelf.want == Want::Dab {
			// Few have it: without asking, most countries would open empty.
			self.hearing(client, rows, shelf, EVERYWHERE_WAIT).await
		} else {
			// Asked while the listener looks for a country, so that one opens at once.
			self.hearing(client, rows.clone(), shelf, Duration::ZERO).await;
			rows
		};
		let countries: BTreeSet<&str> = rows.iter().map(Row::country).filter(|c| *c != ELSEWHERE).collect();
		let other = rows.iter().any(|r| r.country() == ELSEWHERE).then_some(ELSEWHERE);
		Ok(countries.into_iter().chain(other).map(|c| folder(format!("{id}/{c}"), if c == ELSEWHERE { patois::t(c) } else { c.to_owned() })).collect())
	}

	pub(super) async fn search(self: &Arc<Self>, client: &Client, name: &str) -> Result<Vec<Station>> {
		let rows = self.rows(client).await?;
		let (spy, mut found): (Vec<Row>, Vec<Row>) = rows.iter()
			.filter(|r| answers(&r.station, name))
			.cloned()
			.partition(|r| r.kind == Kind::SpyServer);
		let shelf = Shelf { want: Want::Fm, guests_tune: false };
		found.extend(self.hearing(client, spy.into_iter().take(SEARCH_ASKS).collect(), shelf, ASK_SPY).await);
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
			{"name": "Off", "url": "https://b.example", "status": 0, "desc": "x"},
			{"name": "Home", "url": "http://192.168.1.4", "status": 1},
		]}));
		assert_eq!((names(&fm), fm[0].country(), fm[0].at), (vec!["Cheltenham"], "United Kingdom", Some((51.9, -2.07))));
		let kiwis = kiwi(&json!({"receivers": [
			{"name": "\\u26f0 Hill 🇳🇱🇳🇱 \\u25ba", "loc": "Assen", "url": "http://k.example:8073", "status": "active", "offline": false, "ext_api": 2, "antenna": "Loop\n42 m", "sdr_hw": "KiwiSDR 2 v1.902 \u{2063} GPS"},
			{"name": "Web only", "url": "http://l.example:8073", "status": "active", "offline": false, "ext_api": 0},
			{"name": "Unknown", "url": "http://m.example:8073", "status": "active", "offline": false},
		]}));
		assert_eq!(names(&kiwis), ["Hill ►, Assen"]);
		let about = &kiwis[0].station.details;
		assert_eq!((about.antenna.as_deref(), about.equipment.as_deref()), (Some("Loop; 42 m"), Some("KiwiSDR 2 v1.902")));
		let ubers = uber(&json!({"instances": [
			{"name": "Yard", "callsign": "KH2R", "location": "Kerhonkson, NY", "country_code": "us", "public_url": "https://u.example/", "is_online": true, "available_clients": 3, "latitude": 41.7, "longitude": -74.2},
			{"name": "Full", "public_url": "https://v.example/", "is_online": true, "available_clients": 0},
			{"name": "Robots out", "public_url": "https://w.example/", "is_online": true, "available_clients": 3, "human_check": true},
		]}));
		assert_eq!((names(&ubers), ubers[0].station.id.as_str()), (vec!["Yard, Kerhonkson, NY"], "uber:https://u.example/"));
		assert!(ubers[0].may_have(Want::Am) && !ubers[0].may_have(Want::Fm));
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
