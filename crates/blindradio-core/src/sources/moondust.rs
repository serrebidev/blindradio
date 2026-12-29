//! Moondust: the 12moon commons open station dataset (CC0), published by a
//! bot as one NDJSON file per country in a GitHub repo, read live through
//! raw URLs. One record per station with stable ids; streams are
//! third-party addresses the dataset has not playback-checked, so records
//! arrive unchecked exactly as Radio Browser's do. Browse reads one country's
//! file; Search looks through a kept copy of the whole dataset.
//! Data model: github.com/12moon-open/moonbase, docs/data-model.md.

use super::{Node, SearchQuery, holds_words};
use crate::net::get_if_changed;
use crate::station::{Details, Source, Station, known};
use crate::{CoreError, Result};
use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use percent_encoding::percent_decode_str;
use serde::Deserialize;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::{Duration, SystemTime};
use tokio::sync::Mutex;

const PAGE: usize = 500;

/// The whole dataset, about 10 MB, more than the usual 8 s allows.
const FETCH_DEADLINE: Duration = Duration::from_secs(60);
/// The dataset is published about daily.
const CHECK_AGE: Duration = Duration::from_secs(24 * 60 * 60);
const FILE: &str = "moondust.tsv.gz";

fn folder(id: impl Into<String>, name: impl Into<String>) -> Node {
	Node::Folder {
		id: id.into(),
		name: name.into(),
	}
}

/// The country files the dataset publishes, as published. The bot adds
/// files as sources land; a file the dataset drops just answers 404 and
/// its folder stays empty until this list is refreshed.
// ponytail: a fixed list of the 227 published shards; listing them live
// through the contents API per Browse open is the upgrade path.
pub const COUNTRIES: &[&str] = &[
	"AD", "AE", "AF", "AG", "AI", "AL", "AM", "AO", "AQ", "AR", "AS", "AT", "AU", "AW", "AX",
	"AZ", "BA", "BB", "BD", "BE", "BF", "BG", "BH", "BI", "BJ", "BM", "BN", "BO", "BQ", "BR",
	"BS", "BT", "BW", "BY", "BZ", "CA", "CC", "CD", "CF", "CG", "CH", "CI", "CL", "CM", "CN",
	"CO", "CR", "CU", "CV", "CW", "CY", "CZ", "DE", "DJ", "DK", "DM", "DO", "DZ", "EC", "EE",
	"EG", "ER", "ES", "ET", "FI", "FJ", "FM", "FO", "FR", "GA", "GB", "GD", "GE", "GF", "GG",
	"GH", "GI", "GL", "GM", "GN", "GP", "GQ", "GR", "GT", "GU", "GW", "GY", "HK", "HN", "HR",
	"HT", "HU", "ID", "IE", "IL", "IM", "IN", "IQ", "IR", "IS", "IT", "JE", "JM", "JO", "JP",
	"KE", "KG", "KH", "KI", "KM", "KN", "KP", "KR", "KW", "KY", "KZ", "LA", "LB", "LC", "LI",
	"LK", "LR", "LS", "LT", "LU", "LV", "LY", "MA", "MC", "MD", "ME", "MF", "MG", "MH", "MK",
	"ML", "MM", "MN", "MO", "MQ", "MR", "MT", "MU", "MV", "MW", "MX", "MY", "MZ", "NA", "NC",
	"NE", "NG", "NI", "NL", "NO", "NP", "NZ", "OM", "PA", "PE", "PF", "PG", "PH", "PK", "PL",
	"PM", "PR", "PS", "PT", "PW", "PY", "QA", "RE", "RO", "RS", "RU", "RW", "SA", "SB", "SC",
	"SD", "SE", "SG", "SH", "SI", "SK", "SM", "SN", "SO", "SR", "SS", "ST", "SV", "SX", "SY",
	"SZ", "TC", "TD", "TG", "TH", "TJ", "TL", "TM", "TN", "TO", "TR", "TT", "TW", "TZ", "UA",
	"UG", "US", "UY", "UZ", "VC", "VE", "VG", "VI", "VN", "VU", "WS", "XK", "YE", "YT", "ZA",
	"ZM", "ZW",
];

/// An English name for a country code, for folder names. Codes the table
/// does not know show as the code itself.
pub(super) fn country_name(code: &str) -> &str {
	match code {
		"AD" => "Andorra",
		"AE" => "United Arab Emirates",
		"AF" => "Afghanistan",
		"AG" => "Antigua and Barbuda",
		"AI" => "Anguilla",
		"AL" => "Albania",
		"AM" => "Armenia",
		"AO" => "Angola",
		"AQ" => "Antarctica",
		"AR" => "Argentina",
		"AS" => "American Samoa",
		"AT" => "Austria",
		"AU" => "Australia",
		"AW" => "Aruba",
		"AX" => "Åland",
		"AZ" => "Azerbaijan",
		"BA" => "Bosnia and Herzegovina",
		"BB" => "Barbados",
		"BD" => "Bangladesh",
		"BE" => "Belgium",
		"BF" => "Burkina Faso",
		"BG" => "Bulgaria",
		"BH" => "Bahrain",
		"BI" => "Burundi",
		"BJ" => "Benin",
		"BM" => "Bermuda",
		"BN" => "Brunei",
		"BO" => "Bolivia",
		"BQ" => "Bonaire",
		"BR" => "Brazil",
		"BS" => "Bahamas",
		"BT" => "Bhutan",
		"BW" => "Botswana",
		"BY" => "Belarus",
		"BZ" => "Belize",
		"CA" => "Canada",
		"CC" => "Cocos Islands",
		"CD" => "Congo (DRC)",
		"CF" => "Central African Republic",
		"CG" => "Congo",
		"CH" => "Switzerland",
		"CI" => "Côte d'Ivoire",
		"CL" => "Chile",
		"CM" => "Cameroon",
		"CN" => "China",
		"CO" => "Colombia",
		"CR" => "Costa Rica",
		"CU" => "Cuba",
		"CV" => "Cabo Verde",
		"CW" => "Curaçao",
		"CY" => "Cyprus",
		"CZ" => "Czechia",
		"DE" => "Germany",
		"DJ" => "Djibouti",
		"DK" => "Denmark",
		"DM" => "Dominica",
		"DO" => "Dominican Republic",
		"DZ" => "Algeria",
		"EC" => "Ecuador",
		"EE" => "Estonia",
		"EG" => "Egypt",
		"ER" => "Eritrea",
		"ES" => "Spain",
		"ET" => "Ethiopia",
		"FI" => "Finland",
		"FJ" => "Fiji",
		"FM" => "Micronesia",
		"FO" => "Faroe Islands",
		"FR" => "France",
		"GA" => "Gabon",
		"GB" => "United Kingdom",
		"GD" => "Grenada",
		"GE" => "Georgia",
		"GF" => "French Guiana",
		"GG" => "Guernsey",
		"GH" => "Ghana",
		"GI" => "Gibraltar",
		"GL" => "Greenland",
		"GM" => "Gambia",
		"GN" => "Guinea",
		"GP" => "Guadeloupe",
		"GQ" => "Equatorial Guinea",
		"GR" => "Greece",
		"GT" => "Guatemala",
		"GU" => "Guam",
		"GW" => "Guinea-Bissau",
		"GY" => "Guyana",
		"HK" => "Hong Kong",
		"HN" => "Honduras",
		"HR" => "Croatia",
		"HT" => "Haiti",
		"HU" => "Hungary",
		"ID" => "Indonesia",
		"IE" => "Ireland",
		"IL" => "Israel",
		"IM" => "Isle of Man",
		"IN" => "India",
		"IQ" => "Iraq",
		"IR" => "Iran",
		"IS" => "Iceland",
		"IT" => "Italy",
		"JE" => "Jersey",
		"JM" => "Jamaica",
		"JO" => "Jordan",
		"JP" => "Japan",
		"KE" => "Kenya",
		"KG" => "Kyrgyzstan",
		"KH" => "Cambodia",
		"KI" => "Kiribati",
		"KM" => "Comoros",
		"KN" => "Saint Kitts and Nevis",
		"KP" => "North Korea",
		"KR" => "South Korea",
		"KW" => "Kuwait",
		"KY" => "Cayman Islands",
		"KZ" => "Kazakhstan",
		"LA" => "Laos",
		"LB" => "Lebanon",
		"LC" => "Saint Lucia",
		"LI" => "Liechtenstein",
		"LK" => "Sri Lanka",
		"LR" => "Liberia",
		"LS" => "Lesotho",
		"LT" => "Lithuania",
		"LU" => "Luxembourg",
		"LV" => "Latvia",
		"LY" => "Libya",
		"MA" => "Morocco",
		"MC" => "Monaco",
		"MD" => "Moldova",
		"ME" => "Montenegro",
		"MF" => "Saint Martin",
		"MG" => "Madagascar",
		"MH" => "Marshall Islands",
		"MK" => "North Macedonia",
		"ML" => "Mali",
		"MM" => "Myanmar",
		"MN" => "Mongolia",
		"MO" => "Macao",
		"MQ" => "Martinique",
		"MR" => "Mauritania",
		"MT" => "Malta",
		"MU" => "Mauritius",
		"MV" => "Maldives",
		"MW" => "Malawi",
		"MX" => "Mexico",
		"MY" => "Malaysia",
		"MZ" => "Mozambique",
		"NA" => "Namibia",
		"NC" => "New Caledonia",
		"NE" => "Niger",
		"NG" => "Nigeria",
		"NI" => "Nicaragua",
		"NL" => "Netherlands",
		"NO" => "Norway",
		"NP" => "Nepal",
		"NZ" => "New Zealand",
		"OM" => "Oman",
		"PA" => "Panama",
		"PE" => "Peru",
		"PF" => "French Polynesia",
		"PG" => "Papua New Guinea",
		"PH" => "Philippines",
		"PK" => "Pakistan",
		"PL" => "Poland",
		"PM" => "Saint Pierre and Miquelon",
		"PR" => "Puerto Rico",
		"PS" => "Palestine",
		"PT" => "Portugal",
		"PW" => "Palau",
		"PY" => "Paraguay",
		"QA" => "Qatar",
		"RE" => "Réunion",
		"RO" => "Romania",
		"RS" => "Serbia",
		"RU" => "Russia",
		"RW" => "Rwanda",
		"SA" => "Saudi Arabia",
		"SB" => "Solomon Islands",
		"SC" => "Seychelles",
		"SD" => "Sudan",
		"SE" => "Sweden",
		"SG" => "Singapore",
		"SH" => "Saint Helena",
		"SI" => "Slovenia",
		"SK" => "Slovakia",
		"SM" => "San Marino",
		"SN" => "Senegal",
		"SO" => "Somalia",
		"SR" => "Suriname",
		"SS" => "South Sudan",
		"ST" => "São Tomé and Príncipe",
		"SV" => "El Salvador",
		"SX" => "Sint Maarten",
		"SY" => "Syria",
		"SZ" => "Eswatini",
		"TC" => "Turks and Caicos",
		"TD" => "Chad",
		"TG" => "Togo",
		"TH" => "Thailand",
		"TJ" => "Tajikistan",
		"TL" => "Timor-Leste",
		"TM" => "Turkmenistan",
		"TN" => "Tunisia",
		"TO" => "Tonga",
		"TR" => "Türkiye",
		"TT" => "Trinidad and Tobago",
		"TW" => "Taiwan",
		"TZ" => "Tanzania",
		"UA" => "Ukraine",
		"UG" => "Uganda",
		"US" => "United States",
		"UY" => "Uruguay",
		"UZ" => "Uzbekistan",
		"VC" => "Saint Vincent and the Grenadines",
		"VE" => "Venezuela",
		"VG" => "British Virgin Islands",
		"VI" => "U.S. Virgin Islands",
		"VN" => "Vietnam",
		"VU" => "Vanuatu",
		"WS" => "Samoa",
		"XK" => "Kosovo",
		"YE" => "Yemen",
		"YT" => "Mayotte",
		"ZA" => "South Africa",
		"ZM" => "Zambia",
		"ZW" => "Zimbabwe",
		other => other,
	}
}

#[derive(Deserialize)]
struct Record {
	id: String,
	name: String,
	#[serde(default)]
	status: String,
	#[serde(default)]
	tags: Vec<String>,
	#[serde(default)]
	languages: Vec<String>,
	#[serde(default)]
	homepage: Option<String>,
	#[serde(default)]
	streams: Vec<StreamRec>,
}

#[derive(Deserialize)]
struct StreamRec {
	url: String,
	#[serde(default)]
	codec: Option<String>,
	#[serde(default)]
	bitrate_kbps: Option<u32>,
	#[serde(default)]
	role: Option<String>,
}

/// The stream a record plays: its primary, else the first. One station
/// row per record; alternates are the dataset's mirrors, not channels.
fn stream_of(r: &Record) -> Option<&StreamRec> {
	r.streams
		.iter()
		.find(|s| s.role.as_deref() == Some("primary"))
		.or_else(|| r.streams.first())
}

fn station_of(country: &str, r: Record) -> Option<Station> {
	// Unknown status values count as retired, per the data model.
	if r.status != "active" {
		return None;
	}
	let stream = stream_of(&r)?;
	let codec = stream.codec.as_deref().map(str::to_uppercase);
	let bitrate_kbps = stream.bitrate_kbps;
	let url = stream.url.clone();
	let facts: Vec<String> = [
		r.tags.first().map(|t| capitalized(t)),
		country_name(country).to_owned().into(),
		match (codec.as_deref(), bitrate_kbps) {
			(Some(c), Some(b)) => Some(format!("{c} {b}k")),
			(Some(c), None) => Some(c.to_owned()),
			_ => None,
		},
	]
	.into_iter()
	.flatten()
	.collect();
	Some(Station {
		id: format!("moondust:{}", r.id),
		name: r.name,
		url,
		source: Source::Moondust,
		info: (!facts.is_empty()).then(|| facts.join(", ")),
		details: Details {
			genre: r.tags.first().map(|t| capitalized(t)),
			country: Some(country_name(country).to_owned()),
			language: r.languages.into_iter().next(),
			codec,
			bitrate_kbps,
			homepage: r.homepage,
			..Default::default()
		},
	})
}

fn capitalized(tag: &str) -> String {
	let mut chars = tag.chars();
	chars
		.next()
		.map_or_else(String::new, |c| c.to_uppercase().chain(chars).collect())
}

/// One country's records as stations, in file order (the dataset sorts
/// by id; names follow as they come).
fn stations_of(country: &str, body: &str) -> Vec<Station> {
	records(body).filter_map(|r| station_of(country, r)).collect()
}

fn records(body: &str) -> impl Iterator<Item = Record> {
	body.lines().filter_map(|line| serde_json::from_str(line).ok())
}

/// One page of a country's stations, with a Load More row while more
/// of the file is left.
fn page(country: &str, stations: &[Station], offset: usize) -> Vec<Node> {
	let mut nodes: Vec<Node> = stations
		.iter()
		.skip(offset)
		.take(PAGE)
		.cloned()
		.map(Node::Station)
		.collect();
	if offset + PAGE < stations.len() {
		nodes.push(Node::LoadMore {
			id: format!("moondust/{country}@{}", offset + PAGE),
		});
	}
	nodes
}

pub struct Moondust {
	/// The dataset root, no trailing slash: `<base>/v1/stations/CA.ndjson`.
	base: String,
	/// The dataset in one file.
	archive: String,
	copy: Mutex<Option<Held>>,
	checking: Mutex<()>,
	/// Where the copy is kept between runs; None keeps it in memory only.
	dir: RwLock<Option<PathBuf>>,
}

impl Moondust {
	pub fn new(base: String, archive: String) -> Moondust {
		Moondust {
			base: base.trim_end_matches('/').to_owned(),
			archive,
			copy: Mutex::new(None),
			checking: Mutex::new(()),
			dir: RwLock::new(None),
		}
	}

	fn countries() -> Vec<Node> {
		let mut rows: Vec<(&str, &str)> = COUNTRIES
			.iter()
			.map(|c| (*c, country_name(c)))
			.collect();
		rows.sort_by_key(|(_, name)| name.to_lowercase());
		rows.into_iter()
			.map(|(code, name)| folder(format!("moondust/{code}"), name))
			.collect()
	}

	async fn file(&self, client: &reqwest::Client, code: &str) -> Result<String> {
		let url = format!("{}/v1/stations/{code}.ndjson", self.base);
		let bytes = crate::net::get_bytes(client, &url).await?;
		Ok(String::from_utf8_lossy(&bytes).into_owned())
	}

	pub async fn children(&self, client: &reqwest::Client, id: &str) -> Result<Vec<Node>> {
		let (head, tail) = id.split_once('@').unwrap_or((id, ""));
		let offset: usize = tail.parse().unwrap_or(0);
		match head {
			"moondust" => Ok(Self::countries()),
			_ => {
				let Some(code) = head.strip_prefix("moondust/") else {
					return Ok(vec![]);
				};
				let code = percent_decode_str(code).decode_utf8_lossy().into_owned();
				let body = self.file(client, &code).await?;
				Ok(page(&code, &stations_of(&code, &body), offset))
			}
		}
	}

	pub fn set_dir(&self, dir: PathBuf) {
		if let Ok(mut d) = self.dir.write() {
			*d = Some(dir);
		}
	}

	fn file_path(&self) -> Option<PathBuf> {
		self.dir.read().ok()?.as_ref().map(|d| d.join(FILE))
	}

	/// The whole dataset: the copy in memory, the one an earlier run kept, or a download.
	async fn all(&self, client: &reqwest::Client) -> Result<Arc<str>> {
		// Keep the lock through fetching so concurrent searches share one download.
		let mut copy = self.copy.lock().await;
		if let Some(held) = &*copy {
			return Ok(held.rows.clone());
		}
		let path = self.file_path();
		let saved = blocking(move || Held::read(&path?)).await;
		let held = match saved {
			Some(held) => held,
			None => self
				.download(client, None)
				.await?
				.ok_or_else(|| CoreError::Http("Bad reply".into()))?,
		};
		let rows = held.rows.clone();
		*copy = Some(held);
		Ok(rows)
	}

	/// The dataset when it changed since `tag`, saved for the next run.
	async fn download(&self, client: &reqwest::Client, tag: Option<&str>) -> Result<Option<Held>> {
		let Some((archive, tag)) = get_if_changed(client, &self.archive, tag, FETCH_DEADLINE).await?
		else {
			return Ok(None);
		};
		let path = self.file_path();
		blocking(move || {
			let held = Held { checked: SystemTime::now(), tag, rows: rows_of(&archive)?.into() };
			if let Some(path) = path {
				held.write(&path);
			}
			Some(held)
		})
		.await
		.map(Some)
		.ok_or_else(|| CoreError::Decode("Invalid directory".into()))
	}

	/// Ready before the first search asks. A copy older than `CHECK_AGE` keeps answering while
	/// a newer one downloads, and stays when that fails.
	pub(super) async fn warm(&self, client: &reqwest::Client) {
		if self.all(client).await.is_err() {
			return;
		}
		// One check at a time.
		let Ok(_checking) = self.checking.try_lock() else {
			return;
		};
		let tag = match &*self.copy.lock().await {
			Some(held) if held.checked.elapsed().is_ok_and(|age| age > CHECK_AGE) => held.tag.clone(),
			_ => return,
		};
		let Ok(newer) = self.download(client, tag.as_deref()).await else {
			return;
		};
		let mut copy = self.copy.lock().await;
		match (newer, &mut *copy) {
			(Some(newer), copy) => *copy = Some(newer),
			(None, Some(held)) => {
				held.checked = SystemTime::now();
				if let Some(path) = self.file_path() {
					let _ = std::fs::File::options()
						.write(true)
						.open(path)
						.and_then(|f| f.set_modified(held.checked));
				}
			}
			(None, None) => {}
		}
	}

	/// By name over the whole dataset, or the part of the country asked for.
	pub async fn search(&self, client: &reqwest::Client, q: &SearchQuery) -> Result<Vec<Station>> {
		let rows = self.all(client).await?;
		let q = q.clone();
		// 65,000 names to look at: not on a thread the streams need.
		Ok(blocking(move || Some(matching(&rows, &q))).await.unwrap_or_default())
	}

	/// The stations that give `page`'s site as their home.
	pub(super) async fn of_site(&self, client: &reqwest::Client, page: &reqwest::Url) -> Vec<Station> {
		let Ok(rows) = self.all(client).await else {
			return Vec::new();
		};
		let page = page.clone();
		blocking(move || Some(at_home(&rows, &page))).await.unwrap_or_default()
	}
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> Option<T> + Send + 'static) -> Option<T> {
	tokio::task::spawn_blocking(work).await.ok().flatten()
}

/// The dataset as kept: one line per playable station, tabs between the fields.
struct Held {
	/// When the server was last asked: the saved file's time.
	checked: SystemTime,
	tag: Option<String>,
	rows: Arc<str>,
}

impl Held {
	/// The file is gzip: the ETag on the first line, then the rows.
	fn read(path: &Path) -> Option<Held> {
		let file = std::fs::File::open(path).ok()?;
		let checked = file.metadata().ok()?.modified().ok()?;
		let mut text = String::new();
		GzDecoder::new(file).read_to_string(&mut text).ok()?;
		let (tag, rows) = text.split_once('\n')?;
		(!rows.is_empty()).then(|| Held {
			checked,
			tag: known(tag),
			rows: rows.into(),
		})
	}

	fn write(&self, path: &Path) {
		let write = || -> std::io::Result<()> {
			if let Some(dir) = path.parent() {
				std::fs::create_dir_all(dir)?;
			}
			// Renamed when whole: a run that ends halfway leaves the old copy.
			let part = path.with_extension("part");
			let mut out = GzEncoder::new(std::fs::File::create(&part)?, Compression::fast());
			writeln!(out, "{}", self.tag.as_deref().unwrap_or_default())?;
			out.write_all(self.rows.as_bytes())?;
			out.finish()?;
			std::fs::rename(&part, path)
		};
		// Not saved means downloaded again next run.
		let _ = write();
	}
}

/// Every playable station in the published archive, a `.tar.gz` of `stations/<CC>.ndjson.gz`.
/// None when it is damaged or holds no station.
fn rows_of(archive: &[u8]) -> Option<String> {
	const BLOCK: usize = 512;
	let mut tar = GzDecoder::new(archive);
	let mut rows = String::new();
	let mut header = [0; BLOCK];
	loop {
		tar.read_exact(&mut header).ok()?;
		// The archive ends with empty blocks.
		if header[0] == 0 {
			break;
		}
		let field = |at: std::ops::Range<usize>| {
			let text = header[at].split(|b| *b == 0).next().unwrap_or_default();
			std::str::from_utf8(text).ok().map(str::trim)
		};
		let name = field(0..100)?;
		let size = u64::from_str_radix(field(124..136)?, 8).ok()?;
		let mut body = Vec::new();
		let padded = size.next_multiple_of(BLOCK as u64);
		if (&mut tar).take(padded).read_to_end(&mut body).ok()? as u64 != padded {
			return None;
		}
		body.truncate(size as usize);
		let country = name
			.rsplit_once("stations/")
			.and_then(|(_, file)| file.strip_suffix(".ndjson.gz"));
		if let Some(country) = country {
			let mut lines = String::new();
			GzDecoder::new(body.as_slice()).read_to_string(&mut lines).ok()?;
			for record in records(&lines) {
				if let Some(row) = row_of(country, &record) {
					rows.push_str(&row);
					rows.push('\n');
				}
			}
		}
	}
	(!rows.is_empty()).then_some(rows)
}

/// What a result row and the match need: country, genre, name, id, address, codec, bitrate,
/// language, homepage.
fn row_of(country: &str, r: &Record) -> Option<String> {
	let stream = stream_of(r).filter(|_| r.status == "active")?;
	let bitrate = stream.bitrate_kbps.map(|b| b.to_string()).unwrap_or_default();
	let fields = [
		country,
		r.tags.first().map_or("", String::as_str),
		&r.name,
		&r.id,
		&stream.url,
		stream.codec.as_deref().unwrap_or_default(),
		&bitrate,
		r.languages.first().map_or("", String::as_str),
		r.homepage.as_deref().unwrap_or_default(),
	];
	Some(fields.map(|f| f.replace(['\t', '\n', '\r'], " ")).join("\t"))
}

fn station_of_row(row: &str) -> Option<Station> {
	let mut fields = row.split('\t');
	let mut next = || fields.next();
	let country = next()?;
	let some = |f: &str| (!f.is_empty()).then(|| f.to_owned());
	let tags = some(next()?).into_iter().collect();
	let (name, id, url) = (next()?.to_owned(), next()?.to_owned(), next()?.to_owned());
	let (codec, bitrate_kbps) = (some(next()?), next()?.parse().ok());
	let languages = some(next()?).into_iter().collect();
	let homepage = some(next()?);
	station_of(
		country,
		Record {
			id,
			name,
			status: "active".into(),
			tags,
			languages,
			homepage,
			streams: vec![StreamRec { url, codec, bitrate_kbps, role: None }],
		},
	)
}

/// The stations whose name and genre hold every word asked for.
fn matching(rows: &str, q: &SearchQuery) -> Vec<Station> {
	rows.lines()
		.filter(|row| {
			let mut fields = row.splitn(4, '\t');
			let (Some(country), Some(genre), Some(name)) = (fields.next(), fields.next(), fields.next())
			else {
				return false;
			};
			q.country.as_deref().is_none_or(|want| country_name(country).eq_ignore_ascii_case(want))
				&& holds_words(&format!("{name} {genre}"), &q.name)
		})
		.filter_map(station_of_row)
		.collect()
}

/// Stations whose homepage is this page; with none, those on the same host.
fn at_home(rows: &str, page: &reqwest::Url) -> Vec<Station> {
	let key = |url: &reqwest::Url| {
		let host = url.host_str()?.trim_start_matches("www.").to_ascii_lowercase();
		Some((host, url.path().trim_end_matches('/').to_ascii_lowercase()))
	};
	let Some(wanted) = key(page) else {
		return Vec::new();
	};
	let host: Vec<_> = rows.lines()
		.filter_map(|row| {
			let home = row.rsplit('\t').next().filter(|h| h.contains(wanted.0.as_str()))?;
			let home = key(&reqwest::Url::parse(home).ok()?)?;
			(home.0 == wanted.0).then_some((home.1 == wanted.1, row))
		})
		.collect();
	let exact = host.iter().any(|(same, _)| *same);
	host.into_iter()
		.filter(|(same, _)| *same || !exact)
		.filter_map(|(_, row)| station_of_row(row))
		.collect()
}

#[cfg(test)]
mod tests {
	use super::*;

	const CA: &str = concat!(
		r#"{"country":"CA","id":"st_aaa","name":"Alpha FM","status":"active","tags":["jazz"],"languages":["en"],"homepage":"https://alpha.example","streams":[{"codec":"mp3","bitrate_kbps":128,"role":"primary","url":"https://a.example/live.mp3"},{"codec":"mp3","role":"alternate","url":"https://a.example/alt.mp3"}]}"#,
		"\n",
		r#"{"country":"CA","id":"st_bbb","name":"Beta Radio","status":"retired","streams":[{"role":"primary","url":"https://b.example/live"}]}"#,
		"\n",
		r#"{"country":"CA","id":"st_ccc","name":"Gamma","status":"active","streams":[]}"#,
		"\n",
		"not json\n",
	);

	#[test]
	fn records_read_as_published() {
		let got = stations_of("CA", CA);
		assert_eq!(got.len(), 1, "retired, streamless and broken rows are out");
		let s = &got[0];
		assert_eq!(s.id, "moondust:st_aaa");
		assert_eq!(s.name, "Alpha FM");
		assert_eq!(s.url, "https://a.example/live.mp3", "the primary stream plays");
		assert_eq!(s.source, Source::Moondust);
		assert_eq!(s.info.as_deref(), Some("Jazz, Canada, MP3 128k"));
		assert_eq!(s.details.homepage.as_deref(), Some("https://alpha.example"));
	}

	/// A `.tar.gz` of these files, as the dataset is published.
	fn archive(files: &[(&str, &str)]) -> Vec<u8> {
		let gz = |bytes: &[u8]| {
			let mut out = GzEncoder::new(Vec::new(), Compression::fast());
			out.write_all(bytes).unwrap();
			out.finish().unwrap()
		};
		let mut tar = Vec::new();
		for (name, text) in files {
			let body = gz(text.as_bytes());
			let mut header = [0u8; 512];
			header[..name.len()].copy_from_slice(name.as_bytes());
			header[124..135].copy_from_slice(format!("{:011o}", body.len()).as_bytes());
			tar.extend(header);
			tar.extend(&body);
			tar.resize(tar.len().next_multiple_of(512), 0);
		}
		tar.resize(tar.len() + 1024, 0);
		gz(&tar)
	}

	#[test]
	fn the_whole_dataset_is_searched() {
		let zm = r#"{"id":"st_z","name":"Jazz\tLusaka","status":"active","streams":[{"url":"https://z.example/"}]}"#;
		let whole = archive(&[
			("v1/redirects.ndjson.gz", CA),
			("v1/stations/CA.ndjson.gz", CA),
			("v1/stations/ZM.ndjson.gz", zm),
		]);
		let rows = rows_of(&whole).unwrap();
		let find = |name: &str, country: Option<&str>| {
			let q = SearchQuery { name: name.into(), country: country.map(Into::into), ..Default::default() };
			matching(&rows, &q)
		};
		assert_eq!(find("alpha", None), stations_of("CA", CA), "a row keeps all a station shows");
		let ids = |found: Vec<Station>| found.into_iter().map(|s| s.id).collect::<Vec<_>>();
		let home = |url: &str| ids(at_home(&rows, &reqwest::Url::parse(url).unwrap()));
		assert_eq!(home("https://www.alpha.example/listen"), ["moondust:st_aaa"]);
		assert!(home("https://pha.example/").is_empty());
		assert_eq!(ids(find("jazz", None)), ["moondust:st_aaa", "moondust:st_z"], "genre and name, small countries too");
		assert_eq!(ids(find("jazz", Some("zambia"))), ["moondust:st_z"]);
		assert!(rows_of(&whole[..whole.len() / 2]).is_none(), "cut short");
		assert!(rows_of(&archive(&[])).is_none(), "an empty dataset never replaces a copy");
	}

	#[test]
	fn a_copy_is_kept_between_runs() {
		let dir = tempfile::tempdir().unwrap();
		let path = dir.path().join("new").join(FILE);
		let held = Held { checked: SystemTime::now(), tag: Some("\"v1\"".into()), rows: "a\tb\n".into() };
		held.write(&path);
		let read = Held::read(&path).unwrap();
		assert_eq!((read.tag, read.rows), (held.tag, held.rows));
		std::fs::write(&path, b"damaged").unwrap();
		assert!(Held::read(&path).is_none());
	}

	#[test]
	fn countries_list_by_name_with_codes() {
		let nodes = Moondust::countries();
		assert_eq!(nodes.len(), COUNTRIES.len());
		assert!(matches!(&nodes[0], Node::Folder { name, .. } if name == "Afghanistan"));
		let ca = nodes
			.iter()
			.find(|n| matches!(n, Node::Folder { id, .. } if id == "moondust/CA"));
		assert!(matches!(ca, Some(Node::Folder { name, .. }) if name == "Canada"));
	}

	#[test]
	fn pages_carry_a_load_more_row() {
		let stations: Vec<Station> = (0..PAGE + 1)
			.map(|i| Station {
				id: format!("moondust:st_{i}"),
				name: format!("S{i}"),
				url: "http://x".into(),
				source: Source::Moondust,
				info: None,
				details: Default::default(),
			})
			.collect();
		let first = page("US", &stations, 0);
		assert_eq!(first.len(), PAGE + 1);
		assert!(matches!(first.last(), Some(Node::LoadMore { id }) if id == "moondust/US@500"));
		let rest = page("US", &stations, PAGE);
		assert_eq!(rest.len(), 1);
	}
}
