//! Station directories and the browse tree they share.

use crate::Result;
use crate::library::Folder;
use crate::station::{Source, Station};
use serde::Deserialize;
use std::collections::{BTreeSet, HashSet};
use std::sync::{Arc, RwLock};
use std::time::{Duration, UNIX_EPOCH};
use tokio::task::JoinSet;
use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

type TreeFuture<'a> = std::pin::Pin<
	Box<dyn std::future::Future<Output = Result<(Vec<Station>, Vec<Folder>)>> + Send + 'a>,
>;

// A short-lived list row; boxing Station would touch every match for no measured gain.
#[expect(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq)]
pub enum Node {
	Folder { id: String, name: String },
	Station(Station),
	LoadMore { id: String },
}

impl Node {
	/// The row's display name; a Load More row has none.
	pub fn name(&self) -> &str {
		match self {
			Node::Folder { name, .. } => name,
			Node::Station(s) => &s.name,
			Node::LoadMore { .. } => "",
		}
	}
}

/// Most stations a directory's folder files in one go (or reads back to update
/// one): a whole directory would crawl for hours and bloat the library.
pub const ADD_CAP: usize = 5000;

pub mod directory;
pub mod frequencies;
pub mod icecast;
pub mod iheart;
pub mod internet_radio;
pub mod iprd;
pub mod live365;
mod locus;
pub mod moondust;
pub mod networks;
pub mod orb;
mod played;
pub mod radio_browser;
pub mod radionet;
mod receivers;
pub(crate) use receivers::plain;
mod relevance;
pub mod rstreams;
pub mod shoutcast;
pub mod tunein;

/// What the Search window sends to every directory. Empty `name` and unset filters are ignored.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SearchQuery {
	pub name: String,
	pub genre: Option<String>,
	pub country: Option<String>,
	pub language: Option<String>,
	pub sort: Sort,
}

/// One Radio Browser `order` value for station lists. `Default` sends no order at all,
/// which leaves the API's own default (name, A to Z). Only Radio Browser supports
/// ordering; the other directories ignore a sort.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SortField {
	Default,
	Name,
	Votes,
	ClickCount,
	ClickTrend,
	Bitrate,
	Codec,
	Country,
	State,
	Language,
	Tags,
	Url,
	Homepage,
	Favicon,
	LastCheckOk,
	LastCheckTime,
	ClickTimestamp,
	ChangeTimestamp,
	Random,
}

impl SortField {
	/// Every field, in the order a sort control lists them.
	pub const ALL: [SortField; 19] = [
		SortField::Default,
		SortField::Name,
		SortField::Votes,
		SortField::ClickCount,
		SortField::ClickTrend,
		SortField::Bitrate,
		SortField::Codec,
		SortField::Country,
		SortField::State,
		SortField::Language,
		SortField::Tags,
		SortField::Url,
		SortField::Homepage,
		SortField::Favicon,
		SortField::LastCheckOk,
		SortField::LastCheckTime,
		SortField::ClickTimestamp,
		SortField::ChangeTimestamp,
		SortField::Random,
	];

	/// Short label for a sort control.
	pub fn label(self) -> String {
		match self {
			SortField::Default => patois::t("Default"),
			SortField::Name => patois::t("Name"),
			SortField::Votes => patois::t("Votes"),
			SortField::ClickCount => patois::t("Clicks"),
			SortField::ClickTrend => patois::t("Click trend"),
			SortField::Bitrate => patois::t("Bitrate"),
			SortField::Codec => patois::t("Codec"),
			SortField::Country => patois::t("Country"),
			SortField::State => patois::t("State"),
			SortField::Language => patois::t("Language"),
			SortField::Tags => patois::t("Tags"),
			SortField::Url => patois::t("URL"),
			SortField::Homepage => patois::t("Homepage"),
			SortField::Favicon => patois::t("Favicon"),
			SortField::LastCheckOk => patois::t("Last check OK"),
			SortField::LastCheckTime => patois::t("Last check time"),
			SortField::ClickTimestamp => patois::t("Last clicked"),
			SortField::ChangeTimestamp => patois::t("Last changed"),
			SortField::Random => patois::t("Random"),
		}
	}

	/// The API value; empty for `Default`.
	fn value(self) -> &'static str {
		match self {
			SortField::Default => "",
			SortField::Name => "name",
			SortField::Votes => "votes",
			SortField::ClickCount => "clickcount",
			SortField::ClickTrend => "clicktrend",
			SortField::Bitrate => "bitrate",
			SortField::Codec => "codec",
			SortField::Country => "country",
			SortField::State => "state",
			SortField::Language => "language",
			SortField::Tags => "tags",
			SortField::Url => "url",
			SortField::Homepage => "homepage",
			SortField::Favicon => "favicon",
			SortField::LastCheckOk => "lastcheckok",
			SortField::LastCheckTime => "lastchecktime",
			SortField::ClickTimestamp => "clicktimestamp",
			SortField::ChangeTimestamp => "changetimestamp",
			SortField::Random => "random",
		}
	}
}

/// Station list order: a field plus the API's `reverse` direction. The default is the
/// order browse and search have always used, most plays first.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sort {
	pub field: SortField,
	pub reverse: bool,
}

impl Default for Sort {
	fn default() -> Self {
		Sort {
			field: SortField::ClickCount,
			reverse: true,
		}
	}
}

impl Sort {
	/// The `order`/`reverse` query fragment; empty when the API default applies.
	pub fn query(self) -> String {
		let value = self.field.value();
		if value.is_empty() {
			String::new()
		} else {
			format!("order={value}&reverse={}", self.reverse)
		}
	}
}

/// What a directory can order its stations by. A value the directory does not
/// publish stays zero or empty.
#[derive(Default)]
pub struct Sortable {
	pub name: String,
	pub bitrate: u32,
	pub codec: String,
	pub tags: String,
	pub url: String,
	/// Plays or listeners, where the directory publishes one.
	pub popularity: u64,
}

/// One row's value under the chosen field; `None` when the directory does not
/// publish that field at all.
enum Key {
	Text(String),
	Num(u64),
}

impl PartialEq for Key {
	fn eq(&self, other: &Self) -> bool {
		match (self, other) {
			(Key::Text(a), Key::Text(b)) => a == b,
			(Key::Num(a), Key::Num(b)) => a == b,
			_ => false,
		}
	}
}

impl Eq for Key {}

impl PartialOrd for Key {
	fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
		Some(self.cmp(other))
	}
}

impl Ord for Key {
	fn cmp(&self, other: &Self) -> std::cmp::Ordering {
		match (self, other) {
			(Key::Text(a), Key::Text(b)) => a.cmp(b),
			(Key::Num(a), Key::Num(b)) => a.cmp(b),
			(Key::Text(_), Key::Num(_)) => std::cmp::Ordering::Less,
			(Key::Num(_), Key::Text(_)) => std::cmp::Ordering::Greater,
		}
	}
}

fn key_of(row: &Sortable, field: SortField) -> Option<Key> {
	Some(match field {
		SortField::Name => Key::Text(row.name.to_lowercase()),
		SortField::Bitrate => Key::Num(row.bitrate.into()),
		SortField::Codec => Key::Text(row.codec.to_lowercase()),
		SortField::Tags => Key::Text(row.tags.to_lowercase()),
		SortField::Url => Key::Text(row.url.to_lowercase()),
		// The closest thing a directory other than Radio Browser publishes.
		SortField::Votes | SortField::ClickCount | SortField::ClickTrend => {
			Key::Num(row.popularity)
		}
		_ => return None,
	})
}

/// Orders rows by the chosen field, in place. A field the directory does not publish,
/// or one where every row is equal, leaves the provider's order alone, `Reverse`
/// included. `Default` is the provider's own order.
pub fn sort_rows(rows: &mut [(Sortable, Station)], sort: Sort) {
	if sort.field == SortField::Random {
		// A cheap pseudo-random key per row; the seed makes each request differ.
		let mut seed = std::time::SystemTime::now()
			.duration_since(std::time::UNIX_EPOCH)
			.map_or(1, |d| d.as_nanos() as u64);
		rows.sort_by_cached_key(|_| {
			seed = seed
				.wrapping_mul(6364136223846793005)
				.wrapping_add(1442695040888963407);
			seed >> 33
		});
		return;
	}
	let Some(first) = rows.first().and_then(|(row, _)| key_of(row, sort.field)) else {
		return;
	};
	if !rows
		.iter()
		.any(|(row, _)| key_of(row, sort.field).is_some_and(|key| key != first))
	{
		return;
	}
	rows.sort_by_cached_key(|(row, _)| key_of(row, sort.field).unwrap_or(Key::Num(0)));
	if sort.reverse {
		rows.reverse();
	}
}

/// One entry of a station's published track history.
#[derive(Clone, Debug, PartialEq)]
pub struct HistoryItem {
	pub title: String,
	pub played_at: Option<std::time::SystemTime>,
}

/// Base URLs of the directories; tests point them at a local server.
#[derive(Clone, Debug)]
pub struct Endpoints {
	pub radio_browser: String,
	pub tunein: String,
	pub iheart: String,
	pub somafm: String,
	pub icecast: String,
	pub shoutcast: String,
	pub internet_radio: String,
	pub iprd: String,
	pub radionet: String,
	pub live365: String,
	pub locus: String,
	/// Radios shared on the web: FM-DX, KiwiSDR, OpenWebRX, SpyServer and UberSDR lists.
	pub fmdx: String,
	pub kiwi: String,
	pub receiverbook: String,
	pub rx_tx: String,
	pub airspy: String,
	pub uber: String,
	/// EiBi's shortwave schedules: the folder its files are in.
	pub eibi: String,
	pub orb: String,
	pub directory: String,
	pub moondust: String,
	/// The whole Moondust dataset in one file, for Search.
	pub moondust_archive: String,
	pub recommended: String,
	pub triton: String,
	pub live365_api: String,
	pub laut_fm: String,
	pub bbc: String,
	pub kexp: String,
	pub radio_paradise: String,
	/// Polska, one M3U file.
	pub rstreams: String,
}

impl Default for Endpoints {
	fn default() -> Self {
		Endpoints {
			radio_browser: radio_browser::PRIMARY.into(),
			tunein: "https://opml.radiotime.com".into(),
			iheart: "https://api.iheart.com".into(),
			somafm: "https://somafm.com".into(),
			icecast: "https://dir.xiph.org".into(),
			shoutcast: "https://directory.shoutcast.com".into(),
			internet_radio: "https://www.internet-radio.com".into(),
			iprd: "https://iprd-org.github.io/iprd".into(),
			radionet: "https://prod.radio-api.net".into(),
			live365: "https://live365.com".into(),
			locus: "https://locusonus.org".into(),
			fmdx: "https://servers.fmdx.org/api/".into(),
			kiwi: "https://cdn.aethersdr.com/kiwi.json".into(),
			receiverbook: "https://www.receiverbook.de/map".into(),
			rx_tx: "https://rx-tx.info/map-sdr-points".into(),
			airspy: "https://airspy.com/directory/status.json".into(),
			uber: "https://instances.ubersdr.org/api/instances".into(),
			// It has no HTTPS.
			eibi: "http://www.eibispace.de/dx".into(),
			orb: "https://onlineradiobox.com".into(),
			directory: "https://git.serrebiradio.com/api/v1/repos/serrebi/BlindRadio-directory".into(),
			moondust: "https://raw.githubusercontent.com/12moon-open/moondust/main".into(),
			moondust_archive: "https://github.com/12moon-open/moondust/releases/latest/download/dist.tar.gz".into(),
			recommended: "https://api.github.com/repos/deroverda/recommended-radio-streams".into(),
			triton: "https://np.tritondigital.com".into(),
			live365_api: "https://api.live365.com".into(),
			laut_fm: "https://api.laut.fm".into(),
			bbc: "https://rms.api.bbc.co.uk".into(),
			kexp: "https://api.kexp.org".into(),
			radio_paradise: "https://api.radioparadise.com".into(),
			rstreams: "https://rstreams.ovh/Polska.m3u".into(),
		}
	}
}

/// Values for the Search window's filter lists.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Filters {
	pub genres: Vec<String>,
	pub countries: Vec<String>,
	pub languages: Vec<String>,
}

/// All directories behind one browse tree and one search.
pub struct Sources {
	client: reqwest::Client,
	rb: radio_browser::RadioBrowser,
	tunein: tunein::TuneIn,
	iheart: iheart::IHeart,
	icecast: icecast::Icecast,
	shoutcast: shoutcast::Shoutcast,
	internet_radio: internet_radio::InternetRadio,
	iprd: iprd::Iprd,
	radionet: radionet::RadioNet,
	live365: live365::Live365,
	locus: locus::Locus,
	receivers: Arc<receivers::Receivers>,
	frequencies: frequencies::Frequencies,
	orb: orb::Orb,
	played: played::Played,
	directory: directory::Directory,
	moondust: moondust::Moondust,
	rstreams: rstreams::Rstreams,
	recommended: directory::Directory,
	somafm_base: String,
	disabled: RwLock<BTreeSet<String>>,
}

const SEARCH_TIMEOUT: Duration = Duration::from_secs(8);
/// How long the first results wait for better ones.
const LANDING_WAIT: Duration = Duration::from_millis(1200);

/// The directories Search asks, by browse id, best first. Receivers stay last.
const SEARCHED: [&str; 14] = [
	"rb",
	"tunein",
	"iheart",
	"icecast",
	"shoutcast",
	"internet-radio",
	"iprd",
	"radionet",
	"live365",
	"orb",
	"moondust",
	rstreams::ROOT,
	locus::ROOT,
	receivers::ROOT,
];

/// Lowercase letters and digits only, accents gone, with the offsets where words begin.
/// The end of the text counts as an edge too.
fn fold(text: &str) -> (String, Vec<usize>) {
	let mut folded = String::new();
	let mut edges = Vec::new();
	let mut previous = None::<char>;
	for c in text.nfd().filter(|c| !is_combining_mark(*c)) {
		if c.is_alphanumeric()
			&& previous.is_none_or(|p| !p.is_alphanumeric() || (p.is_lowercase() && c.is_uppercase()))
		{
			edges.push(folded.len());
		}
		if c.is_alphanumeric() {
			folded.extend(c.to_lowercase());
		}
		previous = Some(c);
	}
	edges.push(folded.len());
	(folded, edges)
}

/// Whether `text` holds every word of `query`. A word has to touch a word edge there, so
/// "cknw" finds "730 CKNW" but not "BlacknWhita". Spaces and case do not count, so
/// "serrebiradio" finds "Serrebi Radio" and "fm" finds "KISSFM". Scripts written without
/// spaces have no edges to touch: any place in the text will do.
/// ponytail: letters only, "radio 1" misses "Radio One"; add synonyms if that bites.
fn holds_words(text: &str, query: &str) -> bool {
	let (text, edges) = fold(text);
	query.split_whitespace().all(|word| {
		let word = fold(word).0;
		text.match_indices(&word).any(|(at, _)| {
			!word.is_ascii() || edges.contains(&at) || edges.contains(&(at + word.len()))
		}) || word.is_empty()
	})
}

/// Directories answer loosely: radio.net and iHeart by spelling distance, TuneIn by sound,
/// others by the song playing now. Only name, genre and call sign count as a match.
fn answers(station: &Station, name: &str) -> bool {
	let details = &station.details;
	let text = [
		Some(station.name.as_str()),
		details.genre.as_deref(),
		details.call_sign.as_deref(),
	]
	.into_iter()
	.flatten()
	.collect::<Vec<_>>()
	.join(" ");
	holds_words(&text, name) || relevance::same_name(&station.name, name)
}

fn ranked(stations: Vec<Station>, q: &SearchQuery, rank: usize) -> Vec<(relevance::Key, Station)> {
	let receivers = rank > 0 && SEARCHED[rank - 1] == receivers::ROOT;
	stations
		.into_iter()
		.enumerate()
		.map(|(index, s)| {
			let mut key = relevance::key(&s, q, index, rank);
			if receivers {
				key.0 = relevance::RECEIVER;
			}
			(key, s)
		})
		.collect()
}

/// `own` then the rows of `older` from before it. A list without times cannot be joined.
fn older_rows_follow(
	own: Option<Vec<HistoryItem>>,
	older: Option<Vec<HistoryItem>>,
) -> Option<Vec<HistoryItem>> {
	let Some(mut own) = own.filter(|o| !o.is_empty()) else {
		return older;
	};
	if let (Some(oldest), Some(older)) = (own.last().and_then(|i| i.played_at), older) {
		own.extend(older.into_iter().filter(|i| i.played_at.is_some_and(|at| at < oldest)));
	}
	Some(own)
}

/// `groovesalad` of `https://ice1.somafm.com/groovesalad-128-mp3`.
fn soma_channel(url: &str) -> Option<&str> {
	let (host, mount) = url.split_once("://")?.1.split_once('/')?;
	let channel = mount.split_once('-')?.0;
	(host.starts_with("ice") && host.ends_with(".somafm.com")).then_some(channel)
}

#[derive(Deserialize)]
struct SomaSongs {
	#[serde(default)]
	songs: Vec<SomaSong>,
}

#[derive(Deserialize)]
struct SomaSong {
	#[serde(default)]
	title: String,
	#[serde(default)]
	artist: String,
	#[serde(default)]
	date: String,
}

impl Sources {
	pub fn new(client: reqwest::Client, endpoints: Endpoints) -> Sources {
		Sources {
			client,
			played: played::Played::new(&endpoints),
			orb: orb::Orb::new(endpoints.orb),
			rb: radio_browser::RadioBrowser::new(endpoints.radio_browser),
			tunein: tunein::TuneIn::new(endpoints.tunein),
			iheart: iheart::IHeart::new(endpoints.iheart),
			icecast: icecast::Icecast::new(endpoints.icecast),
			shoutcast: shoutcast::Shoutcast::new(endpoints.shoutcast),
			internet_radio: internet_radio::InternetRadio::new(endpoints.internet_radio),
			iprd: iprd::Iprd::new(endpoints.iprd),
			radionet: radionet::RadioNet::new(endpoints.radionet),
			live365: live365::Live365::new(endpoints.live365),
			locus: locus::Locus::new(endpoints.locus),
			receivers: receivers::Receivers::new([
				endpoints.fmdx,
				endpoints.kiwi,
				endpoints.receiverbook,
				endpoints.rx_tx,
				endpoints.airspy,
				endpoints.uber,
			]),
			frequencies: frequencies::Frequencies::new(endpoints.eibi),
			directory: directory::Directory::new(endpoints.directory),
			moondust: moondust::Moondust::new(endpoints.moondust, endpoints.moondust_archive),
			rstreams: rstreams::Rstreams::new(endpoints.rstreams),
			recommended: directory::Directory::recommended(endpoints.recommended),
			somafm_base: endpoints.somafm,
			disabled: RwLock::default(),
		}
	}

	pub fn roots() -> Vec<Node> {
		[("dir", patois::t("Directories")), ("net", patois::t("Networks")), (receivers::ROOT, patois::t("Radio Receivers"))]
			.map(|(id, name)| Node::Folder {
				id: id.into(),
				name,
			})
			.into()
	}

	/// Browse shortcuts follow the same source settings as their directory entries.
	pub fn enabled_roots(&self) -> Vec<Node> {
		self.enabled(Self::roots())
	}

	/// Where downloaded directory files are kept between runs, such as Polska's playlist.
	pub fn set_cache_dir(&self, dir: std::path::PathBuf) {
		self.rstreams.set_dir(dir.clone());
		self.frequencies.set_dir(dir.clone());
		self.moondust.set_dir(dir);
	}

	/// What broadcasts and other stations are where on shortwave, for a receiver that can be tuned.
	pub async fn broadcasts(&self) -> Result<Arc<Vec<frequencies::Broadcast>>> {
		self.frequencies.all(&self.client).await
	}

	/// Turns folders off by browse id, such as `tunein` or `net/bbc`. Off means gone from Browse
	/// and Search. Saved stations keep playing.
	pub fn set_disabled(&self, ids: BTreeSet<String>) {
		if let Ok(mut disabled) = self.disabled.write() {
			*disabled = ids;
		}
	}

	fn on(&self, id: &str) -> bool {
		self.disabled.read().is_ok_and(|d| !d.contains(id))
	}

	fn enabled(&self, nodes: Vec<Node>) -> Vec<Node> {
		nodes
			.into_iter()
			.filter(|n| !matches!(n, Node::Folder { id, .. } if !self.on(id)))
			.collect()
	}

	/// The station directories in name order. Radio Receivers is one, for Settings and Android, but
	/// Browse has it as a root and not under `dir` as well.
	pub fn directories() -> Vec<Node> {
		let mut dirs: Vec<Node> = [
			("rb", "Radio Browser"),
			("tunein", "TuneIn"),
			("iheart", "iHeartRadio"),
			("icecast", "Icecast"),
			("shoutcast", "SHOUTcast"),
			("internet-radio", "Internet-Radio"),
			("iprd", "IPRD"),
			("radionet", "Radio.net"),
			("live365", "Live365"),
			(locus::ROOT, "Locus Sonus"),
			(receivers::ROOT, crate::t("Radio Receivers")),
			("orb", "Online Radio Box"),
			("brdir", "BlindRadio Directory"),
			("recommended", "Recommended Radio Streams"),
			("moondust", "Moondust"),
		]
		.map(|(id, name)| Node::Folder {
			id: id.into(),
			name: patois::t(name),
		})
		.into();
		dirs.sort_by_key(|n| n.name().to_lowercase());
		dirs
	}

	/// Children of a browse folder. `sort` orders Radio Browser station lists; the
	/// other directories have no ordering and ignore it.
	pub async fn children(&self, id: &str, sort: Sort) -> Result<Vec<Node>> {
		let head = id.split(['/', '@']).next().unwrap_or("");
		if !self.on(head) || !self.on(id) {
			return Ok(vec![]);
		}
		match head {
			"dir" => {
				let mut dirs = self.enabled(Self::directories());
				dirs.retain(|n| !matches!(n, Node::Folder { id, .. } if id == receivers::ROOT));
				Ok(dirs)
			}
			"rb" => self.rb.children(&self.client, id, sort).await,
			"tunein" => self.tunein.children(&self.client, id).await,
			"iheart" => self.iheart.children(&self.client, id).await,
			"icecast" => self.icecast.children(&self.client, id, sort).await,
			"shoutcast" => self.shoutcast.children(&self.client, id, sort).await,
			"internet-radio" => self.internet_radio.children(&self.client, id).await,
			"iprd" => self.iprd.children(&self.client, id, sort).await,
			"radionet" => self.radionet.children(&self.client, id).await,
			"live365" => self.live365.children(&self.client, id, sort).await,
			locus::ROOT => self.locus.children(&self.client, id, sort).await,
			receivers::ROOT => self.receivers.children(&self.client, id).await,
			"orb" => self.orb.children(&self.client, id).await,
			"brdir" => self.directory.children(&self.client, id).await,
			"recommended" => self.recommended.children(&self.client, id).await,
			"moondust" => self.moondust.children(&self.client, id).await,
			rstreams::ROOT => self.rstreams.children(&self.client, id).await,
			"net" => Ok(self.enabled(networks::children(id))),
			_ => Ok(vec![]),
		}
	}

	/// The whole subtree under `id` as export material: the level's
	/// own stations, and its folders as library folders with their
	/// subtrees inside, so an export keeps the structure instead of
	/// flattening every station into one group named after the root.
	/// Load More rows are followed to the end of their list. A folder
	/// id already visited is not walked again, so a looping source
	/// cannot spin forever.
	pub async fn tree(&self, id: &str, sort: Sort) -> Result<(Vec<Station>, Vec<Folder>)> {
		self.tree_up_to(id, sort, usize::MAX).await
	}

	/// `tree` that stops asking the source once it holds `cap` stations.
	pub async fn tree_up_to(
		&self,
		id: &str,
		sort: Sort,
		cap: usize,
	) -> Result<(Vec<Station>, Vec<Folder>)> {
		let mut seen = HashSet::new();
		seen.insert(id.to_string());
		let mut left = cap;
		self.tree_walk(id, sort, &mut seen, &mut left).await
	}

	fn tree_walk<'a>(
		&'a self,
		id: &'a str,
		sort: Sort,
		seen: &'a mut HashSet<String>,
		left: &'a mut usize,
	) -> TreeFuture<'a> {
		Box::pin(async move {
			let mut stations = Vec::new();
			let mut folders = Vec::new();
			let mut level = vec![id.to_string()];
			// A directory's pages can overlap.
			let mut station_ids = HashSet::new();
			while let Some(next) = level.pop() {
				if *left == 0 {
					break;
				}
				for node in self.children(&next, sort).await? {
					match node {
						Node::Station(s) => {
							if *left > 0 && station_ids.insert(s.id.clone()) {
								stations.push(s);
								*left -= 1;
							}
						}
						Node::Folder { id, name } => {
							if *left > 0 && seen.insert(id.clone()) {
								let (inner_s, inner_f) =
									self.tree_walk(&id, sort, seen, left).await?;
								folders.push(Folder {
									name,
									stations: inner_s,
									folders: inner_f,
									origin: Some(id),
								});
							}
						}
						// A page that links back to itself must not spin forever.
						Node::LoadMore { id } => {
							if seen.insert(id.clone()) {
								level.push(id);
							}
						}
					}
				}
			}
			Ok((stations, folders))
		})
	}

	/// One directory's answer.
	async fn ask_one(&self, id: &str, q: &SearchQuery) -> Result<Vec<Station>> {
		let client = &self.client;
		match id {
			"rb" => self.rb.search(client, q).await,
			"tunein" => self.tunein.search(client, q).await,
			"iheart" => self.iheart.search(client, q).await,
			"icecast" => self.icecast.search(client, q).await,
			"shoutcast" => self.shoutcast.search(client, q).await,
			"internet-radio" => self.internet_radio.search(client, q).await,
			"iprd" => self.iprd.search(client, q).await,
			"radionet" => self.radionet.search(client, q).await,
			"live365" => self.live365.search(client, q).await,
			"orb" => self.orb.search(client, q).await,
			"moondust" => self.moondust.search(client, q).await,
			rstreams::ROOT => self.rstreams.search(client, &q.name).await,
			locus::ROOT => self.locus.search(client, q).await,
			receivers::ROOT => self.receivers.search(client, &q.name).await,
			_ => Ok(vec![]),
		}
	}

	/// Asks every directory at once, each in a task of its own. The answers come as they are
	/// ready, with the directory's place in `SEARCHED` from 1; one that fails or is slow answers
	/// empty.
	/// Without a name only Radio Browser can apply the filters; the others would return
	/// unrelated stations.
	fn ask(self: &Arc<Self>, q: &SearchQuery) -> JoinSet<(usize, Vec<Station>)> {
		let name_given = !q.name.trim().is_empty();
		let mut asked = JoinSet::new();
		for (rank, id) in SEARCHED.into_iter().enumerate() {
			let on = self.on(id) && (id != rstreams::ROOT || self.on("net/pl"));
			if !on || !(name_given || id == "rb") {
				continue;
			}
			let (sources, q) = (Arc::clone(self), q.clone());
			let work = tokio::spawn(async move {
				let plainer = relevance::plainer(&q.name).map(|name| SearchQuery { name, ..q.clone() });
				let (found, more) = tokio::join!(sources.ask_one(id, &q), async {
					match &plainer {
						Some(q) => sources.ask_one(id, q).await.unwrap_or_default(),
						None => Vec::new(),
					}
				});
				let mut found = found.unwrap_or_default();
				found.extend(more);
				found.retain(|s| answers(s, &q.name));
				found
			});
			asked.spawn(async move {
				// A late one is let go, not stopped: the catalogue it is downloading then
				// serves the next search.
				let found = tokio::time::timeout(SEARCH_TIMEOUT, work).await;
				(rank + 1, found.ok().and_then(|r| r.ok()).unwrap_or_default())
			});
		}
		asked
	}

	fn in_networks(&self, q: &SearchQuery) -> Vec<Station> {
		networks::search(q)
			.into_iter()
			.filter(|s| {
				s.id.split(':')
					.nth(1)
					.is_none_or(|slug| self.on(&format!("net/{slug}")))
			})
			.filter(|s| answers(s, &q.name))
			.collect()
	}

	/// Every answer together, best match first, once the last directory is done.
	pub async fn search(self: &Arc<Self>, q: &SearchQuery) -> Vec<Station> {
		let mut answers = self.ask(q).join_all().await;
		answers.push((0, self.in_networks(q)));
		let mut found: Vec<_> = answers.into_iter().flat_map(|(rank, stations)| ranked(stations, q, rank)).collect();
		found.sort_by_key(|(key, _)| *key);
		let mut seen = HashSet::new();
		found.into_iter().map(|(_, s)| s).filter(|s| seen.insert(s.url.clone())).collect()
	}

	/// Hands over the stations as directories answer, never one address twice, never an empty
	/// list. Each comes with the row it goes in, in the list so far, best match first. Stops when
	/// `found` returns false.
	///
	/// Somebody lands on the first row and hears it. So the first list waits for a directory that
	/// knows which stations are popular, though not for long.
	pub async fn search_each(
		self: &Arc<Self>,
		q: &SearchQuery,
		mut found: impl FnMut(Vec<(usize, Station)>) -> bool + Send,
	) {
		let mut asked = self.ask(q);
		let (rb, tunein) = (1, 2);
		let mut awaited: HashSet<usize> = [rb, tunein].into_iter().filter(|rank| self.on(SEARCHED[rank - 1])).collect();
		if q.name.trim().is_empty() {
			awaited.remove(&tunein);
		}
		let give_up = tokio::time::Instant::now() + LANDING_WAIT;
		let mut late = false;
		let mut seen = HashSet::new();
		let mut shown: Vec<relevance::Key> = Vec::new();
		let mut held = ranked(self.in_networks(q), q, 0);
		loop {
			held.sort_by_key(|(key, _)| *key);
			let land = !shown.is_empty()
				|| asked.is_empty()
				|| held.first().is_some_and(|((fit, ..), _)| {
					*fit < relevance::RECEIVER && (late || awaited.is_empty())
				})
				|| held.iter().take_while(|((fit, ..), _)| *fit == 0).any(|((.., rank), _)| *rank <= rb);
			if land {
				let mut rows = Vec::new();
				for (key, station) in held.drain(..) {
					if seen.insert(station.url.clone()) {
						let row = shown.partition_point(|k| *k <= key);
						shown.insert(row, key);
						rows.push((row, station));
					}
				}
				if !rows.is_empty() && !found(rows) {
					return;
				}
			}
			let answer = if late || !shown.is_empty() {
				asked.join_next().await
			} else {
				match tokio::time::timeout_at(give_up, asked.join_next()).await {
					Ok(answer) => answer,
					Err(_) => {
						late = true;
						continue;
					}
				}
			};
			match answer {
				Some(Ok((rank, stations))) => {
					awaited.remove(&rank);
					held.extend(ranked(stations, q, rank));
				}
				Some(Err(_)) => {}
				None => return,
			}
		}
	}

	/// Gets the lists Search looks through whole, so the first search need not wait for them.
	pub async fn warm(self: &Arc<Self>) {
		let client = &self.client;
		tokio::join!(
			async { if self.on("icecast") { self.icecast.warm(client).await } },
			async { if self.on("iprd") { self.iprd.warm(client).await } },
			async { if self.on("moondust") { self.moondust.warm(client).await } },
			async { if self.on(rstreams::ROOT) && self.on("net/pl") { self.rstreams.warm(client).await } },
			async { if self.on(locus::ROOT) { self.locus.warm(client).await } },
			async { if self.on(receivers::ROOT) { self.receivers.warm(client).await } },
		);
	}

	pub async fn filters(&self) -> Filters {
		if !self.on("rb") {
			return Filters::default();
		}
		let (genres, countries, languages) = tokio::join!(
			self.rb.genres(&self.client),
			self.rb.countries(&self.client),
			self.rb.languages(&self.client),
		);
		Filters {
			genres: genres.unwrap_or_default(),
			countries: countries.unwrap_or_default(),
			languages: languages.unwrap_or_default(),
		}
	}

	pub(crate) async fn radio_browser_station(&self, id: &str) -> Option<Station> {
		let uuid = id.strip_prefix("rb:").filter(|uuid| !uuid.is_empty() && self.on("rb"))?;
		self.rb.station(&self.client, uuid).await.ok().flatten()
	}

	/// The stations listed under a website's address. Only Moondust can be asked that.
	pub(crate) async fn of_site(&self, page: &reqwest::Url) -> Vec<Station> {
		if !self.on("moondust") {
			return Vec::new();
		}
		self.moondust.of_site(&self.client, page).await
	}

	/// Counts a play with the directory that wants it: only Radio Browser does.
	pub async fn report_play(&self, station_id: &str) -> Result<()> {
		match station_id.strip_prefix("rb:").filter(|_| self.on("rb")) {
			Some(uuid) => self.rb.report_play(&self.client, uuid).await,
			None => Ok(()),
		}
	}

	/// What Station Info can add from TuneIn, by guide id.
	pub async fn tunein_details(&self, guide_id: &str) -> Result<crate::station::Details> {
		self.tunein.describe(&self.client, guide_id).await
	}

	/// Published song history, newest first; `None` when the station has none or it failed.
	/// The station's own list is the most exact and covers hours. Online Radio Box carries on
	/// from there for the rest of the week.
	pub async fn history(&self, station: &Station) -> Option<Vec<HistoryItem>> {
		let (own, week) = tokio::join!(
			self.own_history(station),
			async {
				if self.on("orb") {
					tokio::time::timeout(SEARCH_TIMEOUT, self.orb.history(&self.client, station))
						.await
						.ok()
						.flatten()
				} else {
					None
				}
			},
		);
		older_rows_follow(own, week)
	}

	async fn own_history(&self, station: &Station) -> Option<Vec<HistoryItem>> {
		// Dedupe keeps the first copy of a stream, so look up by URL as well as by id.
		let ih = match &station.source {
			Source::IHeart => Some(station.id.clone()),
			_ => iheart::id_from_url(&station.url),
		};
		if let Some(id) = ih {
			return self.iheart.history(&self.client, &id).await.ok();
		}
		if let Some(items) = self.played.history(&self.client, &station.url).await {
			return Some(items);
		}
		let key = networks::networks()
			.iter()
			.flat_map(|n| n.stations.iter().map(move |s| (n, s)))
			.find(|(n, s)| {
				station.id == format!("net:{}:{}", n.slug, s.slug) || station.url == s.url
			})
			.and_then(|(_, s)| s.history.as_deref());
		// Other directories list its channels at other bitrates.
		let soma = match key {
			Some(key) => key.strip_prefix("somafm:")?,
			None => soma_channel(&station.url)?,
		};
		let url = format!(
			"{}/songs/{soma}.json",
			self.somafm_base.trim_end_matches('/')
		);
		let songs: SomaSongs = crate::net::get_json(&self.client, &url).await.ok()?;
		Some(
			songs
				.songs
				.into_iter()
				.filter(|s| !s.title.trim().is_empty())
				.map(|s| {
					let (title, artist) = (s.title.trim(), s.artist.trim());
					HistoryItem {
						title: if artist.is_empty() {
							title.to_owned()
						} else {
							format!("{artist} - {title}")
						},
						played_at: s
							.date
							.parse()
							.ok()
							.map(|t| UNIX_EPOCH + Duration::from_secs(t)),
					}
				})
				.collect(),
		)
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn holds_words_keeps_real_matches_and_drops_loose_ones() {
		for (text, query) in [
			("730 CKNW", "cknw"),
			("Global News Radio 980 CKNW", "CKNW"),
			("SerrebiRadio HD Opus", "serrebiradio"),
			("Serrebi Radio", "serrebiradio"),
			("KISSFM", "fm"),
			("KISS-FM", "kiss fm"),
			("Rádio Comercial", "radio"),
			("Radio Comercial", "rádio"),
			("R&B Soul", "r&b"),
			("93.9 WNYC", "wnyc"),
			("Z100 WHTZ-FM", "whtz"),
			("日本ラジオ局", "ラジオ"),
			("anything", ""),
			("anything", "!!"),
		] {
			assert!(holds_words(text, query), "{text} should hold {query}");
		}
		for (text, query) in [
			("CKNB 95", "cknw"),
			("KFI AM 640", "cknw"),
			("BlacknWhita", "cknw"),
			("Country Music Radio - Conway Twitty", "cknw"),
			("CerebroDigital", "serrebiradio"),
			("Radio Surprise The Live DJ Station", "serrebiradio"),
			("Paradise FM", "radio paradise"),
			("BBC Radio 2", "bbc radio 1"),
			("Z104.3", "z100"),
			("WNCI 97.9", "wnyc"),
		] {
			assert!(!holds_words(text, query), "{text} should not hold {query}");
		}
	}

	#[test]
	fn sort_query_fragments() {
		assert_eq!(Sort::default().query(), "order=clickcount&reverse=true");
		assert_eq!(
			Sort {
				field: SortField::Default,
				reverse: true
			}
			.query(),
			""
		);
		assert_eq!(
			Sort {
				field: SortField::Name,
				reverse: false
			}
			.query(),
			"order=name&reverse=false"
		);
		assert_eq!(
			Sort {
				field: SortField::Bitrate,
				reverse: true
			}
			.query(),
			"order=bitrate&reverse=true"
		);
	}

	#[test]
	fn sort_fields_have_labels_and_values() {
		assert_eq!(SortField::ALL.len(), 19);
		for f in SortField::ALL {
			assert!(!f.label().is_empty());
		}
		assert_eq!(SortField::ClickCount.value(), "clickcount");
		assert_eq!(SortField::Default.value(), "");
	}

	fn rows() -> Vec<(Sortable, Station)> {
		[
			("Charli", 64, "AAC", "Jazz", "https://x/c", 5),
			("alpha", 192, "MP3", "Rock", "https://x/a", 900),
			("Bravo", 128, "MP3", "Rock", "https://x/b", 50),
		]
		.into_iter()
		.map(|(name, bitrate, codec, tags, url, popularity)| {
			let station = Station {
				id: name.into(),
				name: name.into(),
				url: url.into(),
				source: Source::Custom,
				info: None,
				details: Default::default(),
			};
			let key = Sortable {
				name: name.into(),
				bitrate,
				codec: codec.into(),
				tags: tags.into(),
				url: url.into(),
				popularity,
			};
			(key, station)
		})
		.collect()
	}

	/// The names in the order the sort left them, comma-joined for a readable assert.
	fn sorted(field: SortField, reverse: bool) -> String {
		let mut r = rows();
		sort_rows(&mut r, Sort { field, reverse });
		r.iter()
			.map(|(_, s)| s.name.as_str())
			.collect::<Vec<_>>()
			.join(",")
	}

	#[test]
	fn sort_rows_orders_every_published_field() {
		assert_eq!(sorted(SortField::Name, false), "alpha,Bravo,Charli");
		assert_eq!(sorted(SortField::Name, true), "Charli,Bravo,alpha");
		assert_eq!(sorted(SortField::Bitrate, false), "Charli,Bravo,alpha");
		assert_eq!(sorted(SortField::Bitrate, true), "alpha,Bravo,Charli");
		assert_eq!(sorted(SortField::Codec, false), "Charli,alpha,Bravo");
		assert_eq!(sorted(SortField::Codec, true), "Bravo,alpha,Charli");
		assert_eq!(sorted(SortField::Tags, false), "Charli,alpha,Bravo");
		assert_eq!(sorted(SortField::Tags, true), "Bravo,alpha,Charli");
		assert_eq!(sorted(SortField::Url, false), "alpha,Bravo,Charli");
		assert_eq!(sorted(SortField::ClickTrend, true), "alpha,Bravo,Charli");
		assert_eq!(sorted(SortField::Votes, false), "Charli,Bravo,alpha");
		assert_eq!(sorted(SortField::ClickCount, true), "alpha,Bravo,Charli");
	}

	#[test]
	fn sort_rows_leaves_unpublished_fields_in_place() {
		for field in [
			SortField::Default,
			SortField::Country,
			SortField::State,
			SortField::Language,
			SortField::Homepage,
			SortField::Favicon,
			SortField::LastCheckOk,
			SortField::LastCheckTime,
			SortField::ClickTimestamp,
			SortField::ChangeTimestamp,
		] {
			assert_eq!(sorted(field, false), "Charli,alpha,Bravo", "{field:?}");
			assert_eq!(sorted(field, true), "Charli,alpha,Bravo", "{field:?}");
		}
	}

	#[test]
	fn random_keeps_every_row() {
		let mut r = rows();
		sort_rows(
			&mut r,
			Sort {
				field: SortField::Random,
				reverse: false,
			},
		);
		let mut names: Vec<_> = r.iter().map(|(_, s)| s.name.as_str()).collect();
		names.sort_unstable();
		assert_eq!(names, ["Bravo", "Charli", "alpha"]);
	}
}
