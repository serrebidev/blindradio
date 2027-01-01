//! Detect Audio Stream on Page: the streams a web page names, each opened to prove it plays.
//!
//! `detect` reads the source of the page, its frames and its own scripts; nothing runs. Where
//! that finds nothing, `find` runs the page in a hidden browser and asks the directories.

use std::collections::{HashSet, VecDeque};
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use reqwest::Url;
use scraper::{Html, Selector};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use tokio::time::timeout;

use crate::net::{http_err, open};
use crate::station::{Details, Source, Station, known};
use crate::{CoreError, Result};

#[cfg(not(target_os = "android"))]
mod browser;
mod probe;
mod server;

/// Frames, players and scripts read for one page, the page included.
const MAX_FETCHES: usize = 16;
const MAX_FRAMES: usize = 4;
/// Listen pages the typed page links to, read one level deep.
const MAX_PLAYERS: usize = 3;
const MAX_SCRIPTS: usize = 7;
const TRITON: &str = "https://playerservices.streamtheworld.com/api/";
const IHEART: &str = "https://api.iheart.com";
/// A page is read this far: player addresses sit in the source, not in megabytes of data.
const MAX_BYTES: usize = 2 * 1024 * 1024;
const FETCH_DEADLINE: Duration = Duration::from_secs(10);
/// Addresses opened to see whether they play, best guesses first. All of them: a stream server
/// can list hundreds.
const CHECKS_AT_ONCE: usize = 8;
const CHECK_DEADLINE: Duration = Duration::from_secs(8);
/// Checking stops when no stream turned up for this long: what is left is a page's dead links.
const CHECKS_QUIET: Duration = Duration::from_secs(30);
/// Reading the page. A YouTube lookup that fails waits on a yt-dlp update with a 10 minute
/// download limit; nobody waits that long on a silent dialog.
const DETECT_DEADLINE: Duration = Duration::from_secs(90);

const AUDIO_EXTENSIONS: [&str; 15] = [
	"mp3", "aac", "aacp", "m4a", "ogg", "oga", "opus", "flac", "m3u", "m3u8", "pls", "mp2", "ts", "xspf", "asx",
];
const PAGE_EXTENSIONS: [&str; 19] = [
	"html", "htm", "js", "mjs", "css", "png", "jpg", "jpeg", "gif", "svg", "webp", "ico", "woff",
	"woff2", "ttf", "json", "xml", "pdf", "txt",
];
/// Words a link to a page with the site's player tends to hold, in its address or text.
const PLAYER_WORDS: [&str; 6] = ["listen", "player", "stream", "webcast", "on-air", "tune in"];
/// The same as a whole word only: `live` is also in `delivery`.
const PLAYER_NAMES: [&str; 11] = [
	"live", "watch", "direct", "en direct", "direkt", "en vivo", "ao vivo", "ascolta", "lyssna", "écouter", "escuchar",
];
/// Words a stream's path tends to hold when no file extension says what it is.
const STREAM_PATH_WORDS: [&str; 5] = ["stream", "icecast", "shoutcast", "listen", "/live"];
/// The same for its host. Not `radio` or `live`: every link on a radio station's site has those.
const STREAM_HOST_WORDS: [&str; 3] = ["stream", "icecast", "shoutcast"];

/// How sure the address is, best first. The stream host's own player data named it, an audio
/// element named it, its extension says audio, or it only holds a telling word.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Rank {
	Provider,
	Element,
	Extension,
	Word,
}

#[derive(Debug, PartialEq, Eq)]
struct Candidate {
	url: Url,
	rank: Rank,
	/// The link's own text, when a link named it.
	label: Option<String>,
	bitrate_kbps: Option<u32>,
	/// How many listen, where its server says.
	listeners: Option<u32>,
}

impl Candidate {
	fn new(url: Url, rank: Rank, label: Option<String>) -> Candidate {
		Candidate { url, rank, label, bitrate_kbps: None, listeners: None }
	}
}

#[derive(Debug, Default)]
struct Scan {
	title: Option<String>,
	candidates: Vec<Candidate>,
	/// Followed wherever found: frames, and stream hosts' player pages and station lists.
	frames: Vec<Url>,
	/// Listen pages; followed from the typed page only, or the search would crawl the site.
	players: Vec<Url>,
	scripts: Vec<Url>,
}

fn is_web(url: &Url) -> bool {
	matches!(url.scheme(), "http" | "https")
}

/// A typed address may leave out its scheme.
fn page_url(text: &str) -> Result<Url> {
	let text = text.trim();
	let with_scheme = if text.contains("://") {
		text.to_owned()
	} else {
		format!("https://{text}")
	};
	Url::parse(&with_scheme)
		.ok()
		.filter(|u| is_web(u) && u.host_str().is_some())
		.ok_or_else(|| CoreError::Http(patois::t("Not a web address")))
}

/// Loopback and private literals. Public-only fetches also check names when they resolve.
pub(crate) fn is_local(url: &Url) -> bool {
	let Some(host) = url.host_str() else {
		return true;
	};
	if host.eq_ignore_ascii_case("localhost") || host.ends_with(".local") {
		return true;
	}
	host.trim_matches(['[', ']']).parse::<IpAddr>().is_ok_and(is_local_ip)
}

pub(crate) fn is_local_ip(ip: IpAddr) -> bool {
	match ip {
		IpAddr::V4(ip) => {
			let [a, b, ..] = ip.octets();
			ip.is_loopback() || ip.is_private() || ip.is_link_local()
				|| a == 0 || a >= 224 || a == 100 && (64..=127).contains(&b)
		}
		IpAddr::V6(ip) => {
			if let Some(ip) = ip.to_ipv4_mapped() {
				return is_local_ip(IpAddr::V4(ip));
			}
			let first = ip.segments()[0];
			ip.is_loopback()
				|| ip.is_unspecified()
				|| ip.is_multicast()
				|| first & 0xfe00 == 0xfc00
				|| first & 0xffc0 == 0xfe80
		}
	}
}

fn rank_of(url: &Url) -> Option<Rank> {
	if !is_web(url) {
		return None;
	}
	let path = url.path().to_ascii_lowercase();
	// SHOUTcast's own forms: `/;`, `/;stream.mp3`, `/stream;`.
	if path.ends_with("/;") || path.contains(";stream") {
		return Some(Rank::Extension);
	}
	let last = path.rsplit('/').next().unwrap_or_default();
	if let Some((_, extension)) = last.rsplit_once('.') {
		if AUDIO_EXTENSIONS.contains(&extension) {
			return Some(Rank::Extension);
		}
		if PAGE_EXTENSIONS.contains(&extension) {
			return None;
		}
	}
	let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
	let telling = STREAM_PATH_WORDS.iter().any(|word| path.contains(word))
		|| STREAM_HOST_WORDS.iter().any(|word| host.contains(word));
	telling.then_some(Rank::Word)
}

pub(crate) fn selector(css: &str) -> Selector {
	Selector::parse(css).expect("valid selector")
}

/// Text as scripts and attributes escape it, so its addresses read plainly.
fn unescape(text: &str) -> String {
	text.replace("\\/", "/")
		.replace("\\u002F", "/")
		.replace("\\u002f", "/")
		.replace("&amp;", "&")
		.replace("\\u0026", "&")
}

/// Absolute web addresses and quoted relative URLs in source text.
fn addresses(text: &str, base: &Url) -> Vec<Url> {
	let text = unescape(text);
	let ends = |c: char| {
		c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '<' | '>' | '\\' | ')' | ']' | '}' | ',')
	};
	let mut out = Vec::new();
	for (at, quote) in text.match_indices(['"', '\'', '`']) {
		let tail = &text[at + 1..];
		if (tail.starts_with('/') || tail.starts_with("./") || tail.starts_with("../"))
			&& let Some(end) = tail.find(ends)
			&& tail[end..].starts_with(quote)
		{
			out.extend(base.join(&tail[..end]));
		}
	}
	let mut rest = text.as_str();
	while let Some(at) = rest.find("http") {
		rest = &rest[at..];
		let end = rest.find(ends).unwrap_or(rest.len());
		if rest.starts_with("http://") || rest.starts_with("https://") {
			out.extend(Url::parse(&rest[..end]));
		}
		// Past the word `http` at least: the address may be junk with another inside it.
		rest = &rest[4..];
	}
	out
}

/// What one page or script names.
fn scan(body: &str, base: &Url, is_html: bool) -> Scan {
	let mut found = Scan::default();
	if !is_html {
		if crate::playlist::sniff(body) == Some(crate::playlist::PlaylistKind::Xspf) {
			found.candidates = crate::playlist::parse_xspf(body).into_iter()
				.filter_map(|entry| {
					Some(Candidate::new(crate::playlist::xspf_location(base, &entry.url)?, Rank::Provider, entry.title))
				})
				.collect();
			return found;
		}
		if let Some(mounts) = server::json(body, base) {
			found.candidates = mounts;
			return found;
		}
		// Triton's list names nothing else worth opening, only its schema address.
		let streams = triton_streams(body, base);
		if !streams.is_empty() {
			found.candidates = streams.into_iter()
				.map(|url| Candidate::new(url, Rank::Provider, None))
				.collect();
			return found;
		}
	}
	let mut playlists = Vec::new();
	let mut add = |url: Url, rank: Rank, label: Option<String>| {
		if xspf_address(&url) {
			playlists.push(url);
		} else {
			found.candidates.push(Candidate::new(url, rank, label));
		}
	};
	let mut document_base = None;
	if is_html {
		let html = Html::parse_document(body);
		let mounts = server::html(&html, base);
		if !mounts.is_empty() {
			found.candidates = mounts;
			return found;
		}
		let streams = player_data(&html, base);
		if !streams.is_empty() {
			found.candidates = streams;
			return found;
		}
		document_base = html.select(&selector("base[href]"))
			.next()
			.and_then(|element| element.attr("href"))
			.and_then(|href| base.join(href.trim()).ok())
			.filter(is_web);
		let join = |value: &str| {
			document_base.as_ref().unwrap_or(base)
				.join(&unescape(value.trim())).ok().filter(is_web)
		};
		for element in html.select(&selector("audio[src], audio source[src], video[src], video source[src]")) {
			if let Some(url) = element.attr("src").and_then(join) {
				add(url, Rank::Element, None);
			}
		}
		for element in html.select(&selector(r#"meta[property="og:audio"], meta[property="og:audio:url"]"#)) {
			if let Some(url) = element.attr("content").and_then(join) {
				add(url, Rank::Element, None);
			}
		}
		for element in html.select(&selector("a[href]")) {
			if let Some(url) = element.attr("href").and_then(join)
				&& let Some(rank) = rank_of(&url)
			{
				let text = element.text().collect::<String>();
				let label = known(&text.split_whitespace().collect::<Vec<_>>().join(" "));
				add(url, rank, label);
			}
		}
		// Players keep their address in an attribute of their own: data-src, data-stream.
		for element in html.select(&selector("*")) {
			for (name, value) in element.value().attrs() {
				if (name == "src" || name == "data" || name == "value" || name.starts_with("data-"))
					&& element.value().name() != "script"
					&& element.value().name() != "iframe"
					&& let Some(url) = join(value)
					&& let Some(rank) = rank_of(&url)
				{
					add(url, rank, None);
				}
			}
		}
		found.title = html
			.select(&selector("title"))
			.next()
			.and_then(|t| known(&t.text().collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ")));
		found.frames = html
			.select(&selector("iframe[src], frame[src]"))
			.filter_map(|e| e.attr("src").and_then(join))
			.take(MAX_FRAMES)
			.collect();
		found.scripts = html
			.select(&selector("script[src]"))
			.filter_map(|e| e.attr("src").and_then(join))
			.filter(|u| u.host_str() == base.host_str())
			.take(MAX_SCRIPTS)
			.collect();
		for element in html.select(&selector("a[href]")) {
			let Some(url) = element.attr("href").and_then(join) else {
				continue;
			};
			if is_provider_page(&url) {
				found.frames.push(url);
			} else if rank_of(&url).is_none_or(|r| r == Rank::Word) && same_site(&url, base) {
				let text = element.text().collect::<String>().to_lowercase();
				if is_player_link(&url, &text) {
					found.players.push(url);
				}
			}
		}
		if let Some(stream) = securenet_stream(body, base) {
			add(stream, Rank::Provider, found.title.clone());
		}
		found.frames.extend(triton_mounts_named(body, base));
	}
	for url in popups(body, document_base.as_ref().unwrap_or(base)) {
		if is_provider_page(&url) {
			found.frames.push(url);
		} else if same_site(&url, base) && is_player_link(&url, "") {
			found.players.push(url);
		}
	}
	let mut seen = HashSet::new();
	found.players.retain(|u| u != base && seen.insert(u.clone()));
	// `Listen` before `Watch`.
	found.players.sort_by_key(|u| !holds_player_word(u, ""));
	found.players.truncate(MAX_PLAYERS);
	for url in addresses(body, document_base.as_ref().unwrap_or(base)) {
		if let Some(stream) = radio_co_stream(&url) {
			add(stream, Rank::Provider, None);
		} else if let Some(rank) = rank_of(&url) {
			add(url, rank, None);
		}
	}
	found.frames.extend(playlists);
	found
}

fn xspf_address(url: &Url) -> bool {
	url.path().to_ascii_lowercase().ends_with(".xspf")
}

/// One site: the same host, or one is the other's subdomain (`www.` and `listen.` of one name).
fn same_site(url: &Url, base: &Url) -> bool {
	let (Some(a), Some(b)) = (url.host_str(), base.host_str()) else {
		return false;
	};
	let bare = |h: &str| h.strip_prefix("www.").unwrap_or(h).to_ascii_lowercase();
	let (a, b) = (bare(a), bare(b));
	a == b || a.ends_with(&format!(".{b}")) || b.ends_with(&format!(".{a}"))
}

fn is_player_link(url: &Url, text: &str) -> bool {
	let path = url.path().to_ascii_lowercase();
	let last = path.rsplit('/').next().unwrap_or_default();
	if last.rsplit_once('.').is_some_and(|(_, e)| PAGE_EXTENSIONS.contains(&e) && e != "html" && e != "htm") {
		return false;
	}
	let words = |s: &str| format!(" {} ", s.split(|c: char| !c.is_alphanumeric()).collect::<Vec<_>>().join(" "));
	let (path, said) = (words(&path), words(text));
	holds_player_word(url, text)
		|| PLAYER_NAMES.iter().map(|w| format!(" {w} ")).any(|w| path.contains(&w) || said.contains(&w))
}

fn holds_player_word(url: &Url, text: &str) -> bool {
	let path = url.path().to_ascii_lowercase();
	let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
	PLAYER_WORDS.iter().any(|w| path.contains(w) || text.contains(w) || host.starts_with(&format!("{w}.")))
}

/// The station a Global Player or RadioPlay page is for. Their pages also hold the streams of
/// every other station they carry.
fn player_data(html: &Html, page: &Url) -> Vec<Candidate> {
	let (at, name, streams, address) = if host_is(page, "globalplayer.com") {
		("/props/pageProps/playable", "title", "playback", "url")
	} else if host_is(page, "radioplay.se") {
		("/props/initialState/station/data", "stationName", "stationStreams", "streamUrl")
	} else {
		return Vec::new();
	};
	let data = html.select(&selector("script#__NEXT_DATA__")).next()
		.and_then(|e| serde_json::from_str::<serde_json::Value>(&e.text().collect::<String>()).ok())
		.unwrap_or_default();
	let Some(station) = data.pointer(at) else {
		return Vec::new();
	};
	station[streams].as_array().into_iter().flatten()
		// The others are for people who signed in or pay.
		.filter(|s| s["canUse"].as_str().is_none_or(|rule| rule == "true"))
		.filter(|s| s["streamPremium"] != true && s["streamUsersOnly"] != true)
		.filter_map(|s| Url::parse(s[address].as_str()?).ok().filter(is_web))
		.map(|url| Candidate::new(url, Rank::Provider, station[name].as_str().and_then(known)))
		.collect()
}

/// `player.radio.co/ID/...` plays `streaming.radio.co/ID/listen`.
fn radio_co_stream(url: &Url) -> Option<Url> {
	let mut parts = url.path_segments()?;
	let id = match url.host_str()? {
		"player.radio.co" => parts.next()?,
		"embed.radio.co" => parts.nth(1)?.strip_suffix(".html")?,
		_ => return None,
	};
	(id.starts_with('s') && is_provider_id(id))
		.then(|| Url::parse(&format!("https://streaming.radio.co/{id}/listen")).ok())
		.flatten()
}

/// `window.open('/player.html')`: a Listen button's pop-up player.
fn popups(text: &str, base: &Url) -> Vec<Url> {
	text.match_indices("window.open(")
		.filter_map(|(at, call)| {
			let tail = text[at + call.len()..].trim_start();
			let quote = tail.chars().next().filter(|q| matches!(q, '"' | '\''))?;
			let value = &tail[1..tail[1..].find(quote)? + 1];
			base.join(value.trim()).ok().filter(is_web)
		})
		.collect()
}

/// A stream host's own name for a station or mount: letters, digits, `_` and `-`.
fn is_provider_id(id: &str) -> bool {
	(1..=40).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn host_is(url: &Url, host: &str) -> bool {
	url.host_str()
		.is_some_and(|h| h.eq_ignore_ascii_case(host) || h.to_ascii_lowercase().ends_with(&format!(".{host}")))
}

/// SecureNet Cirrus players (`…securenetsystems.net/cirruscontent/CALL`) and Triton's
/// (`player.listenlive.co/12345`): their data names the stream, not their links.
fn is_provider_page(url: &Url) -> bool {
	securenet_call(url).is_some() || is_listenlive(url)
}

fn securenet_call(url: &Url) -> Option<&str> {
	if url.scheme() != "https" || url.port().is_some() || !host_is(url, "securenetsystems.net") {
		return None;
	}
	let mut parts = url.path().trim_matches('/').split('/');
	let (Some("cirruscontent" | "v5"), Some(call), None) = (parts.next(), parts.next(), parts.next()) else {
		return None;
	};
	is_provider_id(call).then_some(call)
}

fn is_listenlive(url: &Url) -> bool {
	let id = url.path().trim_matches('/');
	url.scheme() == "https"
		&& url.port().is_none()
		&& url.host_str() == Some("player.listenlive.co")
		&& (1..=12).contains(&id.len())
		&& id.bytes().all(|b| b.is_ascii_digit())
}

/// The lasting address a SecureNet player keeps in `streamSrcDB`. Its other addresses carry a
/// play session that expires.
fn securenet_stream(body: &str, page: &Url) -> Option<Url> {
	let call = securenet_call(page)?;
	let at = body.find("streamSrcDB")?;
	let tail = body[at + "streamSrcDB".len()..].trim_start().strip_prefix('=')?.trim_start();
	let quote = tail.chars().next().filter(|q| matches!(q, '"' | '\''))?;
	let url = Url::parse(&tail[1..tail[1..].find(quote)? + 1]).ok()?;
	(url.scheme() == "https"
		&& url.port().is_none()
		&& url.query().is_none()
		&& host_is(&url, "securenetsystems.net")
		&& url.path().trim_matches('/').eq_ignore_ascii_case(call))
	.then_some(url)
}

/// A Triton player page names its mounts in its config; Triton's list for each says which play.
fn triton_mounts_named(body: &str, page: &Url) -> Vec<Url> {
	if !is_listenlive(page) {
		return Vec::new();
	}
	let mut out: Vec<Url> = Vec::new();
	for (at, key) in body.match_indices(r#""mount":""#) {
		let tail = &body[at + key.len()..];
		if let Some(mount) = tail.split('"').next().filter(|m| is_provider_id(m))
			&& let Ok(url) = Url::parse(&format!("{TRITON}livestream?version=1.9&mount={mount}"))
			&& !out.contains(&url)
		{
			out.push(url);
		}
	}
	out
}

#[derive(serde::Deserialize)]
struct TritonConfig {
	mountpoints: TritonMounts,
}

#[derive(serde::Deserialize)]
struct TritonMounts {
	#[serde(default)]
	mountpoint: Vec<TritonMount>,
}

#[derive(serde::Deserialize)]
struct TritonMount {
	mount: String,
	status: TritonStatus,
	#[serde(rename = "media-format")]
	format: TritonFormat,
	#[serde(default)]
	authentication: String,
}

#[derive(serde::Deserialize)]
struct TritonStatus {
	#[serde(rename = "status-code")]
	code: String,
}

#[derive(serde::Deserialize)]
struct TritonFormat {
	#[serde(default)]
	audio: Vec<TritonAudio>,
}

#[derive(serde::Deserialize)]
struct TritonAudio {
	#[serde(rename = "@codec")]
	codec: String,
}

/// Triton's station list: each open mount, through Triton's redirector rather than the edge
/// server it picked today. Monitor mounts are for the station's staff.
fn triton_streams(body: &str, page: &Url) -> Vec<Url> {
	if !page.as_str().starts_with(&format!("{TRITON}livestream?")) {
		return Vec::new();
	}
	let Ok(config) = quick_xml::de::from_str::<TritonConfig>(body) else {
		return Vec::new();
	};
	config.mountpoints.mountpoint.iter()
		.filter(|m| m.status.code.trim() == "200" && m.authentication.trim() == "0")
		.filter(|m| is_provider_id(m.mount.trim()) && !m.mount.to_ascii_uppercase().contains("MONITOR"))
		.filter_map(|m| {
			let extension = match m.format.audio.first()?.codec.to_ascii_lowercase().as_str() {
				"mp3" => "mp3",
				"aaclc" | "heaacv1" | "heaacv2" => "aac",
				_ => return None,
			};
			Url::parse(&format!("{TRITON}livestream-redirect/{}.{extension}", m.mount.trim())).ok()
		})
		.collect()
}

struct TextPage {
	body: String,
	is_html: bool,
	base: Url,
	listing: Option<Url>,
}

/// The body when it is text a page or script is made of.
async fn fetch_text(client: &reqwest::Client, url: &Url, parent: Option<&Url>) -> Result<Option<TextPage>> {
	let agent = concat!("Mozilla/5.0 (compatible; BlindRadio/", env!("CARGO_PKG_VERSION"), ")");
	let mut get = client.get(url.clone()).header("User-Agent", agent);
	if let Some(parent) = parent.filter(|parent| parent.origin() == url.origin()) {
		let mut referer = parent.clone();
		let _ = referer.set_username("");
		let _ = referer.set_password(None);
		referer.set_fragment(None);
		referer.set_query(None);
		get = get.header(reqwest::header::REFERER, referer.as_str());
	}
	let mut response = timeout(FETCH_DEADLINE, get.send())
		.await
		.map_err(|_| CoreError::Http(patois::t("Unreachable")))?
		.map_err(http_err)?;
	let status = response.status().as_u16();
	if status >= 400 {
		return Err(CoreError::Http(format!("HTTP {status}")));
	}
	let kind = response
		.headers()
		.get("content-type")
		.and_then(|v| v.to_str().ok())
		.unwrap_or_default()
		.to_ascii_lowercase();
	let is_html = kind.contains("html");
	if !(kind.is_empty() || is_html || kind.starts_with("text/") || kind.contains("script") || kind.contains("json") || kind.contains("xml") || xspf_address(response.url())) {
		return Ok(None);
	}
	let base = response.url().clone();
	let listing = server::advertised(&base, response.headers());
	let mut body = Vec::new();
	let deadline = tokio::time::Instant::now() + FETCH_DEADLINE;
	while body.len() < MAX_BYTES {
		match tokio::time::timeout_at(deadline, response.chunk()).await {
			Ok(Ok(Some(chunk))) => body.extend_from_slice(&chunk),
			_ => break,
		}
	}
	let body = String::from_utf8_lossy(&body).into_owned();
	let listing = listing.or_else(|| is_html.then(|| server::linked(&body, &base)).flatten());
	Ok(Some(TextPage { body, is_html, base, listing }))
}

/// What a checked address turned out to be.
#[derive(Debug, Default, PartialEq, Eq)]
struct Sound {
	name: Option<String>,
	codec: Option<String>,
	bitrate_kbps: Option<u32>,
}

async fn check(client: &reqwest::Client, url: &Url, public_only: bool) -> Option<Sound> {
	timeout(CHECK_DEADLINE, async {
		let opened = if public_only {
			crate::net::open_discovered(url.as_str()).await
		} else {
			open(client, url.as_str()).await
		}.ok()?;
		probe::opened(client, opened, is_local(url)).await
	}).await.ok()?
}

pub(crate) async fn verifies(client: &reqwest::Client, url: &str) -> bool {
	match Url::parse(url).ok().filter(is_web) {
		Some(url) => check(client, &url, true).await.is_some(),
		None => false,
	}
}

fn station_of(found: &Candidate, sound: Sound, title: Option<&str>, page: &Url) -> Station {
	// A stream host's own player names its station better than the server's generic icy-name.
	let provider = (found.rank == Rank::Provider)
		.then(|| found.label.clone().or_else(|| title.map(str::to_owned)))
		.flatten();
	let name = provider
		.or(sound.name)
		.or_else(|| found.label.clone())
		.or_else(|| title.map(str::to_owned))
		.or_else(|| page.host_str().map(str::to_owned))
		.unwrap_or_else(|| found.url.to_string());
	let bitrate_kbps = sound.bitrate_kbps.or(found.bitrate_kbps);
	let rate = bitrate_kbps.map(|k| format!("{k} kbps"));
	let listeners = found.listeners.map(|n| format!("{n} {}", if n == 1 { "listener" } else { "listeners" }));
	let info = [sound.codec.clone(), rate, listeners]
		.into_iter()
		.flatten()
		.collect::<Vec<_>>()
		.join(", ");
	Station {
		id: format!("url:{}", found.url),
		name,
		url: found.url.to_string(),
		source: Source::Custom,
		info: known(&info),
		details: Details {
			codec: sound.codec,
			bitrate_kbps,
			homepage: Some(page.to_string()),
			..Details::default()
		},
	}
}

/// Rows that would read the same get their address's last part, to tell them apart.
fn tell_apart(stations: &mut [Station]) {
	let names: Vec<String> = stations.iter().map(|s| s.name.clone()).collect();
	for station in stations.iter_mut() {
		if names.iter().filter(|n| **n == station.name).count() > 1
			&& let Some(last) = station.url.rsplit('/').find(|p| !p.is_empty())
		{
			station.name = format!("{} - {last}", station.name);
		}
	}
}

/// Best guesses first, each address once; `http` and `https` of one address count once.
fn shortlist(mut found: Vec<Candidate>, page: &Url) -> Vec<Candidate> {
	found.sort_by_key(|c| (c.rank, c.bitrate_kbps.is_none()));
	let mut seen = HashSet::new();
	found.retain(|c| {
		let plain = c.url.as_str().split_once("://").map_or("", |(_, rest)| rest);
		seen.insert(plain.to_owned()) && (is_local(page) || !is_local(&c.url))
	});
	found
}

/// An iHeart live page or station site: its player is built by script, and the site's news
/// embeds other stations. The station's own listing names its stream. None = scan as usual.
async fn iheart_station(client: &reqwest::Client, page: &Url) -> Option<Station> {
	use crate::sources::iheart;
	let id = match iheart::live_page_id(page) {
		Some(id) => id,
		None if iheart::is_station_site(page) => {
			let TextPage { body, base, .. } = fetch_text(client, page, None).await.ok()??;
			iheart::site_stream_id(&body)
				.or_else(|| addresses(&body, &base).iter().find_map(iheart::live_page_id))?
		}
		None => return None,
	};
	let mut station = iheart::IHeart::new(IHEART).station(client, &id).await.ok()??;
	station.details.homepage = Some(page.to_string());
	Some(station)
}

/// The streams `page` names; an address that is itself a stream is its own answer. Fails when
/// the page cannot be read, the search breaks, or it runs past its deadline: it always answers.
pub async fn detect(client: &reqwest::Client, page: &str) -> Result<Vec<Station>> {
	let (client, page) = (client.clone(), crate::net::clean_url(page));
	let reader = client.clone();
	match guarded(DETECT_DEADLINE, async move { read(&reader, &page).await }).await? {
		Read::Answer(stations) => Ok(stations),
		Read::Named { found, title, page } => Ok(check_all(&client, found, title.as_deref(), &page).await),
	}
}

/// `detect`; where that finds nothing, what the page plays in a hidden browser, and what the
/// directories list for its site.
pub async fn find(
	sources: &crate::sources::Sources,
	client: &reqwest::Client,
	page: &str,
) -> Result<Vec<Station>> {
	let found = detect(client, page).await;
	let Ok(url) = page_url(&crate::net::clean_url(page)) else {
		return found;
	};
	if found.as_ref().is_ok_and(|s| !s.is_empty()) || crate::live::is_page(url.as_str()) {
		return found;
	}
	let played = async {
		#[cfg(not(target_os = "android"))]
		let candidates = browser::played(&url).await;
		#[cfg(target_os = "android")]
		let candidates = Vec::new();
		check_all(client, candidates, None, &url).await
	};
	let listed = async {
		let stations = sources.of_site(&url).await;
		let plays = futures_util::future::join_all(stations.iter().map(|s| verifies(client, &s.url))).await;
		stations.into_iter().zip(plays).filter_map(|(s, plays)| plays.then_some(s)).collect::<Vec<_>>()
	};
	let (mut stations, listed) = tokio::join!(played, listed);
	stations.extend(listed);
	let mut seen = HashSet::new();
	stations.retain(|s| seen.insert(s.url.clone()));
	// With nothing anywhere, the page's own error says more than an empty list.
	if stations.is_empty() { found } else { Ok(stations) }
}

/// What reading a page gave: the answer itself, or addresses to open.
enum Read {
	Answer(Vec<Station>),
	Named { found: Vec<Candidate>, title: Option<String>, page: Url },
}

/// Runs `search` as its own task: a panic answers "Detection failed" instead of nothing, and a
/// stall answers "Timed out" at `deadline`, cancelling the task.
async fn guarded<T: Send + 'static>(
	deadline: Duration,
	search: impl Future<Output = Result<T>> + Send + 'static,
) -> Result<T> {
	let mut task = JoinSet::new();
	task.spawn(search);
	match timeout(deadline, task.join_next()).await {
		Ok(Some(Ok(result))) => result,
		Ok(_) => Err(CoreError::Http(patois::t("Detection failed"))),
		Err(_) => Err(CoreError::Http(patois::t("Timed out"))),
	}
}

async fn read(client: &reqwest::Client, page: &str) -> Result<Read> {
	let typed_bare = !page.contains("://");
	let page = page_url(page)?;
	if crate::live::is_page(page.as_str()) {
		let live = crate::live::lookup(client, page.as_str()).await?;
		return Ok(Read::Answer(vec![Station {
			id: format!("url:{page}"),
			name: live.name,
			url: page.to_string(),
			source: Source::Custom,
			info: None,
			details: Details::default(),
		}]));
	}
	let direct = Candidate::new(page.clone(), Rank::Extension, None);
	if crate::station_page::is_football360(page.as_str()) {
		let sound = check(client, &page, false).await
			.filter(|sound| sound.codec.as_deref() == Some("HLS"))
			.ok_or_else(crate::net::not_a_stream)?;
		return Ok(Read::Answer(vec![station_of(&direct, sound, None, &page)]));
	}
	if let Some(station) = iheart_station(client, &page).await {
		return Ok(Read::Answer(if verifies(client, &station.url).await { vec![station] } else { Vec::new() }));
	}
	if !xspf_address(&page) && let Some(sound) = check(client, &page, false).await {
		return Ok(Read::Answer(vec![station_of(&direct, sound, None, &page)]));
	}
	let mut title = None;
	let mut found = Vec::new();
	let mut queue = VecDeque::from([(page.clone(), None)]);
	let mut fetched = HashSet::new();
	let public_only = !is_local(&page);
	let nested_client = if public_only { crate::net::public_client() } else { client.clone() };
	while let Some((url, parent)) = queue.pop_front() {
		let first = parent.is_none();
		if fetched.len() >= MAX_FETCHES || !fetched.insert(url.clone()) {
			continue;
		}
		if !first && public_only && is_local(&url) {
			continue;
		}
		let text_client = if first { client } else { &nested_client };
		let text = match fetch_text(text_client, &url, parent.as_ref()).await {
			Ok(text) => text,
			// A typed `host:8000` with no scheme is often a stream server that speaks only http.
			Err(e) if first && typed_bare => {
				let mut http = url.clone();
				let _ = http.set_scheme("http");
				fetch_text(client, &http, None).await.map_err(|_| e)?
			}
			Err(e) if first => return Err(e),
			Err(_) => continue,
		};
		let Some(TextPage { body, is_html, base, listing }) = text else {
			continue;
		};
		let scanned = scan(&body, &base, is_html);
		if first {
			title = scanned.title;
		}
		found.extend(scanned.candidates);
		// Frames first: a player's frame is more telling than the site's scripts. Listen pages
		// next, ahead of scripts too.
		let players = if first { scanned.players } else { Vec::new() };
		for frame in scanned.frames.into_iter().chain(players).rev() {
			queue.push_front((frame, Some(base.clone())));
		}
		queue.extend(scanned.scripts.into_iter().map(|s| (s, Some(base.clone()))));
		if let Some(listing) = listing {
			queue.push_front((listing, Some(base)));
		}
	}
	Ok(Read::Named { found, title, page })
}

/// The addresses that play, best guesses first.
async fn check_all(client: &reqwest::Client, found: Vec<Candidate>, title: Option<&str>, page: &Url) -> Vec<Station> {
	let public_only = !is_local(page);
	let candidates = Arc::new(shortlist(found, page));
	let permits = Arc::new(Semaphore::new(CHECKS_AT_ONCE));
	let mut checks = JoinSet::new();
	for i in 0..candidates.len() {
		let (client, candidates, permits) = (client.clone(), candidates.clone(), permits.clone());
		checks.spawn(async move {
			let _permit = permits.acquire().await.ok()?;
			let found = &candidates[i];
			let sound = check(&client, &found.url, public_only).await?;
			Some((i, sound))
		});
	}
	let mut last = tokio::time::Instant::now();
	let mut sounds = Vec::new();
	// Dropping the set cancels the rest.
	while let Ok(Some(done)) = tokio::time::timeout_at(last + CHECKS_QUIET, checks.join_next()).await {
		if let Ok(Some(sound)) = done {
			sounds.push(sound);
			last = tokio::time::Instant::now();
		}
	}
	sounds.sort_by_key(|(i, _)| *i);
	let mut stations: Vec<Station> = sounds
		.into_iter()
		.map(|(i, sound)| station_of(&candidates[i], sound, title, page))
		.collect();
	tell_apart(&mut stations);
	stations
}

#[cfg(test)]
mod tests {
	use super::*;

	/// A search that panicked or stalled never answered: the dialog sat silent, with no
	/// result and no error. It must always end with one or the other.
	#[tokio::test]
	async fn a_panicking_search_answers_with_an_error() {
		let error = guarded(Duration::from_secs(5), async {
			panic!("boom") as Result<()>
		})
		.await
		.unwrap_err();
		assert_eq!(error.to_string(), "Detection failed");
	}

	#[tokio::test]
	async fn a_stalled_search_answers_at_its_deadline() {
		let started = std::time::Instant::now();
		let error = guarded(Duration::from_millis(100), async {
			tokio::time::sleep(Duration::from_secs(30)).await;
			Ok(())
		})
		.await
		.unwrap_err();
		assert_eq!(error.to_string(), "Timed out");
		assert!(started.elapsed() < Duration::from_secs(5));
	}

	#[tokio::test]
	async fn a_finished_search_answers_with_its_result() {
		assert_eq!(
			guarded(Duration::from_secs(5), async { Ok(7) })
				.await
				.unwrap(),
			7
		);
	}

	#[tokio::test]
	async fn cancelling_a_search_drops_its_worker() {
		let (start, started) = tokio::sync::oneshot::channel();
		let (on_drop, dropped) = tokio::sync::oneshot::channel::<()>();
		let task = tokio::spawn(guarded(Duration::from_secs(10), async {
			let _on_drop = on_drop;
			let _ = start.send(());
			std::future::pending::<Result<()>>().await
		}));
		started.await.unwrap();
		task.abort();
		assert!(timeout(Duration::from_secs(1), dropped).await.unwrap().is_err());
	}

	fn urls(scan: &Scan) -> Vec<(String, Rank)> {
		scan.candidates
			.iter()
			.map(|c| (c.url.to_string(), c.rank))
			.collect()
	}

	#[test]
	fn a_typed_address_may_leave_out_its_scheme() {
		assert_eq!(page_url(" radio.example/live ").unwrap().as_str(), "https://radio.example/live");
		assert_eq!(page_url("http://a.example/").unwrap().as_str(), "http://a.example/");
		assert!(page_url("ftp://a.example/").is_err());
		assert!(page_url("").is_err());
	}

	#[test]
	fn elements_links_attributes_and_scripts_all_name_streams() {
		let base = Url::parse("https://radio.example/player/").unwrap();
		let html = r#"<html><head><title> Jazz
			Radio </title>
			<meta property="og:audio" content="https://cdn.example/og.mp3"></head><body>
			<audio src="live.aac"></audio>
			<video src="live.ts"></video>
			<a href="/hi.pls">High quality</a>
			<a href="/about.html">About the stream</a>
			<div data-stream="//cast.example:8000/;"></div>
			<img src="/stream/logo.png">
			<iframe src="https://embed.example/player"></iframe>
			<script src="/app.js"></script>
			<script src="https://other.example/x.js"></script>
			<script>var config = {"hls":"https:\/\/cdn.example\/a\/chunklist.m3u8?x=1&amp;y=2","site":"https://radio.example/"};</script>
			</body></html>"#;
		let found = scan(html, &base, true);
		assert_eq!(found.title.as_deref(), Some("Jazz Radio"));
		let got = urls(&found);
		for (url, rank) in [
			("https://radio.example/player/live.aac", Rank::Element),
			("https://radio.example/player/live.ts", Rank::Element),
			("https://cdn.example/og.mp3", Rank::Element),
			("https://radio.example/hi.pls", Rank::Extension),
			("https://cast.example:8000/;", Rank::Extension),
			("https://cdn.example/a/chunklist.m3u8?x=1&y=2", Rank::Extension),
		] {
			assert!(got.contains(&(url.into(), rank)), "{url} in {got:?}");
		}
		assert!(
			!got.iter().any(|(u, _)| u.contains("about") || u.contains("logo")),
			"pages and pictures are not streams: {got:?}"
		);
		let label = found
			.candidates
			.iter()
			.find(|c| c.url.path() == "/hi.pls")
			.and_then(|c| c.label.as_deref());
		assert_eq!(label, Some("High quality"));
		assert_eq!(found.frames, [Url::parse("https://embed.example/player").unwrap()]);
		assert_eq!(found.scripts, [Url::parse("https://radio.example/app.js").unwrap()]);
	}

	#[test]
	fn listen_links_and_popups_lead_to_player_pages() {
		let base = Url::parse("https://www.radio.example/").unwrap();
		let html = r#"<a href="/listen-live">Listen Live</a>
			<a href="https://listen.radio.example/">On air</a>
			<a href="/news">News</a>
			<a href="https://other.example/player">Their player</a>
			<a href="/hi.pls">Listen in high quality</a>
			<a href="https://player.listenlive.co/49771">Listen</a>
			<a href="https://streamdb9web.securenetsystems.net/cirruscontent/TESTFM">Listen</a>
			<a href="https://streamdb9web.securenetsystems.net.evil.example/cirruscontent/TESTFM">Listen</a>
			<button onclick="window.open('/popup/player.html', 'p')">Play</button>"#;
		let found = scan(html, &base, true);
		let players: Vec<_> = found.players.iter().map(Url::as_str).collect();
		assert_eq!(
			players,
			["https://www.radio.example/listen-live", "https://listen.radio.example/", "https://www.radio.example/popup/player.html"]
		);
		let frames: Vec<_> = found.frames.iter().map(Url::as_str).collect();
		assert_eq!(
			frames,
			["https://player.listenlive.co/49771", "https://streamdb9web.securenetsystems.net/cirruscontent/TESTFM"]
		);
	}

	#[test]
	fn a_securenet_player_names_its_lasting_stream() {
		let page = Url::parse("https://streamdb3web.securenetsystems.net/cirruscontent/KCCR").unwrap();
		let html = r#"<title>1240 KCCR</title><script>
			var streamSRC = "https://ice7.securenetsystems.net/KCCR?playSessionID=46F9";
			var streamSrcDB = 'https://ice7.securenetsystems.net/KCCR';
			</script>"#;
		let found = scan(html, &page, true);
		let stream = found.candidates.iter().find(|c| c.rank == Rank::Provider).unwrap();
		assert_eq!(stream.url.as_str(), "https://ice7.securenetsystems.net/KCCR");
		assert_eq!(stream.label.as_deref(), Some("1240 KCCR"));
		assert!(!urls(&found).iter().any(|(u, _)| u.contains("playSessionID")), "session addresses expire");
		let elsewhere = Url::parse("https://radio.example/").unwrap();
		assert!(scan(html, &elsewhere, true).candidates.iter().all(|c| c.rank != Rank::Provider));
	}

	#[test]
	fn a_triton_player_leads_to_its_open_mounts() {
		let page = Url::parse("https://player.listenlive.co/49771").unwrap();
		let html = r#"<script>var c = {"stream":{"mount":"KLPXH2FM","streamid":"14991"},"x":{"mount":"KLPXH2FM"},"y":{"mount":"bad mount"}};</script>"#;
		let found = scan(html, &page, true);
		let frames: Vec<_> = found.frames.iter().map(Url::as_str).collect();
		assert_eq!(frames, [format!("{TRITON}livestream?version=1.9&mount=KLPXH2FM")]);

		let list = Url::parse(&format!("{TRITON}livestream?version=1.9&mount=KLPXH2FM")).unwrap();
		let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
			<live_stream_config version="1.9" xmlns="http://provisioning.streamtheworld.com/player/livestream-1.9">
			<mountpoints>
			<mountpoint><status><status-code>200</status-code></status><mount>CHMPFM</mount>
				<media-format container="flv"><audio index="0" codec="mp3" bitrate="96000"/></media-format>
				<authentication>0</authentication></mountpoint>
			<mountpoint><status><status-code>200</status-code></status><mount>CHMPFMAAC</mount>
				<media-format container="flv"><audio index="0" codec="heaacv2"/></media-format>
				<authentication>0</authentication></mountpoint>
			<mountpoint><status><status-code>200</status-code></status><mount>CHMPFMAAC_MONITOR</mount>
				<media-format container="flv"><audio index="0" codec="heaacv2"/></media-format>
				<authentication>0</authentication></mountpoint>
			<mountpoint><status><status-code>200</status-code></status><mount>CHMPFMPAID</mount>
				<media-format container="flv"><audio index="0" codec="mp3"/></media-format>
				<authentication>1</authentication></mountpoint>
			<mountpoint><status><status-code>404</status-code></status><mount>CHMPFMOFF</mount>
				<media-format container="flv"><audio index="0" codec="mp3"/></media-format>
				<authentication>0</authentication></mountpoint>
			</mountpoints></live_stream_config>"#;
		assert_eq!(
			urls(&scan(xml, &list, false)),
			[
				(format!("{TRITON}livestream-redirect/CHMPFM.mp3"), Rank::Provider),
				(format!("{TRITON}livestream-redirect/CHMPFMAAC.aac"), Rank::Provider),
			]
		);
		let elsewhere = Url::parse("https://radio.example/list.xml").unwrap();
		assert!(scan(xml, &elsewhere, false).candidates.iter().all(|c| c.rank != Rank::Provider));
	}

	#[test]
	fn a_telling_word_is_the_weakest_guess() {
		let rank = |u: &str| rank_of(&Url::parse(u).unwrap());
		assert_eq!(rank("https://a.example/stream"), Some(Rank::Word));
		assert_eq!(rank("https://icecast.a.example:8000/x"), Some(Rank::Word));
		assert_eq!(rank("https://a.example/x.MP3"), Some(Rank::Extension));
		assert_eq!(rank("https://a.example/x.ts"), Some(Rank::Extension));
		assert_eq!(rank("http://a.example:8000/;stream.nsv"), Some(Rank::Extension));
		assert_eq!(rank("https://a.example/stream.css"), None);
		assert_eq!(rank("https://a.example/news"), None);
		assert_eq!(rank("https://liveradio.example/about"), None, "only the site's name");
		assert_eq!(rank("ftp://a.example/x.mp3"), None);
	}

	#[test]
	fn resolves_player_paths_and_honors_the_document_base() {
		let base = Url::parse("https://radio.example/site/page").unwrap();
		let html = r#"<base href="/player/">
			<audio src="live"></audio>
			<script src="app.js"></script>
			<script>const hi = "./high.m3u8"; const low = '/audio/low.aac';</script>"#;
		let found = scan(html, &base, true);
		assert!(urls(&found).contains(&("https://radio.example/player/live".into(), Rank::Element)));
		assert!(urls(&found).contains(&("https://radio.example/player/high.m3u8".into(), Rank::Extension)));
		assert!(urls(&found).contains(&("https://radio.example/audio/low.aac".into(), Rank::Extension)));
		assert_eq!(found.scripts, [base.join("/player/app.js").unwrap()]);
		let script = scan(r#"const stream = "../live.mp3";"#, &found.scripts[0], false);
		assert_eq!(urls(&script), [("https://radio.example/live.mp3".into(), Rank::Extension)]);
	}

	#[test]
	fn a_public_page_cannot_send_checks_to_this_network() {
		let candidate = |u: &str| Candidate {
			url: Url::parse(u).unwrap(),
			rank: Rank::Extension,
			label: None,
			bitrate_kbps: None,
			listeners: None,
		};
		let list = || {
			vec![
				candidate("http://192.168.1.1/x.mp3"),
				candidate("http://localhost/x.mp3"),
				candidate("http://[::1]/x.mp3"),
				candidate("http://a.example/x.mp3"),
				candidate("https://a.example/x.mp3"),
			]
		};
		let public = Url::parse("https://radio.example/").unwrap();
		let kept = shortlist(list(), &public);
		assert_eq!(kept.len(), 1, "{kept:?}");
		assert_eq!(kept[0].url.as_str(), "http://a.example/x.mp3");
		let local = Url::parse("http://192.168.1.9/").unwrap();
		assert_eq!(shortlist(list(), &local).len(), 4, "a local page may name local streams");
	}

	#[test]
	fn rows_that_read_the_same_are_told_apart() {
		let station = |url: &str, name: &str| Station {
			id: url.into(),
			name: name.into(),
			url: url.into(),
			source: Source::Custom,
			info: None,
			details: Details::default(),
		};
		let mut rows = [
			station("http://a/hi.mp3", "Jazz"),
			station("http://a/lo.mp3", "Jazz"),
			station("http://a/x.mp3", "Blues"),
		];
		tell_apart(&mut rows);
		assert_eq!(rows[0].name, "Jazz - hi.mp3");
		assert_eq!(rows[1].name, "Jazz - lo.mp3");
		assert_eq!(rows[2].name, "Blues");
	}

	#[test]
	fn players_name_their_own_station() {
		let page = |url: &str, data: &str| {
			let html = format!(r#"<title>x</title><a href="/other.mp3">x</a><script id="__NEXT_DATA__" type="application/json">{data}</script>"#);
			scan(&html, &Url::parse(url).unwrap(), true).candidates.into_iter()
				.map(|c| (c.url.to_string(), c.label.unwrap_or_default()))
				.collect::<Vec<_>>()
		};
		let global = r#"{"props":{"pageProps":{"playable":{"title":"Capital UK","playback":[
			{"url":"https://m.example/HD","canUse":"user.logged_in & setting.hd_enabled"},{"url":"https://m.example/UK","canUse":"true"}]}}}}"#;
		assert_eq!(page("https://www.globalplayer.com/live/capital/uk/", global), [("https://m.example/UK".into(), "Capital UK".into())]);
		let bauer = r#"{"props":{"initialState":{"station":{"data":{"stationName":"NRJ","stationStreams":[
			{"streamUrl":"https://b.example/nrj","streamPremium":false},{"streamUrl":"https://b.example/plus","streamPremium":true}]}},
			"stationList":{"stationsById":{"x":{"stationStreams":[{"streamUrl":"https://b.example/x"}]}}}}}}"#;
		assert_eq!(page("https://radioplay.se/nrj", bauer), [("https://b.example/nrj".into(), "NRJ".into())]);
		assert_eq!(page("https://elsewhere.example/", global)[0].0, "https://elsewhere.example/other.mp3", "an ordinary page");
		let radio_co = |u: &str| radio_co_stream(&Url::parse(u).unwrap()).map(String::from);
		let stream = Some("https://streaming.radio.co/s338fb47f3/listen".to_owned());
		assert_eq!(radio_co("https://player.radio.co/s338fb47f3/mini"), stream);
		assert_eq!(radio_co("https://embed.radio.co/player/s338fb47f3.html"), stream);
		assert_eq!(radio_co("https://player.radio.co/assets/x.js"), None);
	}

	#[test]
	fn listen_links_read_in_other_words() {
		let link = |path: &str, text: &str| is_player_link(&Url::parse("https://r.example/").unwrap().join(path).unwrap(), text);
		assert!(link("/en-direct", "") && link("/live/", "") && link("/x", "en vivo") && link("/how-to-listen", ""));
		assert!(!link("/delivery", "") && !link("/liverpool", "news") && !link("/live.js", ""));
	}
}
