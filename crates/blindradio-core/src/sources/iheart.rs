//! iHeartRadio: live stations by genre, by city or all, search, and the station's track history.

use super::{HistoryItem, Node, SearchQuery};
use crate::Result;
use crate::net::get_json;
use crate::station::{Source, Station};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde::Deserialize;
use std::time::{Duration, UNIX_EPOCH};

const PAGE: usize = 100;

pub struct IHeart {
	base: String,
}

#[derive(Deserialize)]
struct Genres {
	#[serde(default)]
	hits: Vec<Genre>,
}

#[derive(Deserialize)]
struct Genre {
	id: u64,
	name: String,
	#[serde(default)]
	sort: i64,
}

#[derive(Deserialize)]
struct Markets {
	#[serde(default)]
	hits: Vec<MarketRow>,
}

#[derive(Deserialize)]
struct MarketRow {
	#[serde(rename = "marketId")]
	id: u64,
	#[serde(default)]
	city: String,
	#[serde(default, rename = "stateAbbreviation")]
	state: String,
}

#[derive(Deserialize)]
struct Live {
	#[serde(default)]
	total: usize,
	#[serde(default)]
	hits: Vec<Hit>,
}

#[derive(Deserialize)]
struct Hit {
	id: u64,
	#[serde(default)]
	name: String,
	#[serde(default)]
	freq: String,
	#[serde(default)]
	band: String,
	#[serde(default)]
	markets: Vec<Market>,
	#[serde(default)]
	streams: Streams,
	#[serde(default, rename = "callLetters")]
	call_letters: String,
	#[serde(default)]
	genres: Vec<HitGenre>,
}

#[derive(Deserialize)]
struct HitGenre {
	#[serde(default)]
	name: String,
}

#[derive(Deserialize)]
struct Market {
	#[serde(default)]
	city: String,
}

#[derive(Deserialize, Default)]
struct Streams {
	secure_shoutcast_stream: Option<String>,
	shoutcast_stream: Option<String>,
	secure_hls_stream: Option<String>,
	hls_stream: Option<String>,
}

#[derive(Deserialize)]
struct Found {
	results: FoundResults,
}

#[derive(Deserialize)]
struct FoundResults {
	#[serde(default)]
	stations: Vec<FoundStation>,
}

#[derive(Deserialize)]
struct FoundStation {
	id: u64,
}

#[derive(Deserialize)]
struct Tracks {
	#[serde(default)]
	data: Vec<Track>,
}

#[derive(Deserialize)]
struct Track {
	#[serde(default)]
	title: String,
	#[serde(default)]
	artist: String,
	#[serde(default, rename = "startTime")]
	start_time: Option<u64>,
}

fn to_station(h: Hit) -> Option<Station> {
	let s = h.streams;
	// ICY first: titles and the lowest start latency.
	let url = [
		s.secure_shoutcast_stream,
		s.shoutcast_stream,
		s.secure_hls_stream,
		s.hls_stream,
	]
	.into_iter()
	.flatten()
	.find(|u| !u.is_empty())?;
	let dial = format!("{} {}", h.freq.trim(), h.band.trim());
	let city = h.markets.first().map_or("", |m| m.city.trim());
	let info = [dial.trim(), city]
		.into_iter()
		.filter(|p| !p.is_empty())
		.collect::<Vec<_>>()
		.join(", ");
	let genres = h
		.genres
		.iter()
		.map(|g| g.name.trim())
		.collect::<Vec<_>>()
		.join(", ");
	Some(Station {
		id: format!("iheart:{}", h.id),
		name: h.name.trim().to_owned(),
		url,
		source: Source::IHeart,
		info: (!info.is_empty()).then_some(info),
		details: crate::station::Details {
			genre: crate::station::known(&genres),
			call_sign: crate::station::known(&h.call_letters),
			..Default::default()
		},
	})
}

fn folder(id: impl Into<String>, name: impl Into<String>) -> Node {
	Node::Folder {
		id: id.into(),
		name: name.into(),
	}
}

impl IHeart {
	pub fn new(base: impl Into<String>) -> IHeart {
		IHeart { base: base.into() }
	}

	fn url(&self, path: &str) -> String {
		format!("{}{path}", self.base.trim_end_matches('/'))
	}

	pub async fn children(&self, client: &reqwest::Client, id: &str) -> Result<Vec<Node>> {
		let (head, offset) = match id.rsplit_once('@') {
			Some((h, o)) => (h, o.parse().unwrap_or(0)),
			None => (id, 0),
		};
		let parts: Vec<&str> = head.split('/').collect();
		let genre = match parts.as_slice() {
			["iheart"] => {
				return Ok(vec![
					folder("iheart/all", patois::t("All Stations")),
					folder("iheart/genres", patois::t("Genres")),
					folder("iheart/markets", patois::t("By City")),
				]);
			}
			["iheart", "markets"] => {
				let m: Markets =
					get_json(client, &self.url("/api/v2/content/markets?limit=1000")).await?;
				let mut nodes: Vec<Node> = m
					.hits
					.into_iter()
					.filter(|m| !m.city.trim().is_empty())
					.map(|m| {
						let name = format!("{}, {}", m.city.trim(), m.state.trim());
						folder(format!("iheart/market/{}", m.id), name)
					})
					.collect();
				nodes.sort_by_key(|n| n.name().to_lowercase());
				return Ok(nodes);
			}
			["iheart", "genres"] => {
				let mut g: Genres =
					get_json(client, &self.url("/api/v2/content/genre?limit=100")).await?;
				g.hits.sort_by_key(|g| g.sort);
				return Ok(g
					.hits
					.into_iter()
					.map(|g| folder(format!("iheart/genre/{}", g.id), g.name))
					.collect());
			}
			["iheart", "all"] => String::new(),
			["iheart", "genre", g] => {
				format!("&genreId={}", utf8_percent_encode(g, NON_ALPHANUMERIC))
			}
			["iheart", "market", m] => {
				format!("&marketId={}", utf8_percent_encode(m, NON_ALPHANUMERIC))
			}
			_ => return Ok(vec![]),
		};
		let live: Live = get_json(
			client,
			&self.url(&format!(
				"/api/v2/content/liveStations?limit={PAGE}&offset={offset}{genre}"
			)),
		)
		.await?;
		let mut nodes: Vec<Node> = live
			.hits
			.into_iter()
			.filter_map(to_station)
			.map(Node::Station)
			.collect();
		if offset + PAGE < live.total {
			nodes.push(Node::LoadMore {
				id: format!("{head}@{}", offset + PAGE),
			});
		}
		Ok(nodes)
	}

	/// Search has no streams, so the hits are looked up by id. Genre, country and language are ignored.
	pub async fn search(&self, client: &reqwest::Client, q: &SearchQuery) -> Result<Vec<Station>> {
		let name = utf8_percent_encode(q.name.trim(), NON_ALPHANUMERIC);
		let found: Found = get_json(
			client,
			&self.url(&format!(
				"/api/v3/search/all?keywords={name}&maxRows=50&station=true&artist=false\
				&album=false&track=false&playlist=false&podcast=false"
			)),
		)
		.await?;
		let ids: Vec<u64> = found.results.stations.iter().map(|s| s.id).collect();
		if ids.is_empty() {
			return Ok(vec![]);
		}
		// Repeated id= params keep only one id; the comma form returns them all.
		let list = ids.iter().map(u64::to_string).collect::<Vec<_>>().join(",");
		let live: Live = get_json(
			client,
			&self.url(&format!(
				"/api/v2/content/liveStations?id={list}&limit={}",
				ids.len()
			)),
		)
		.await?;
		let mut hits = live.hits;
		hits.sort_by_key(|h| ids.iter().position(|i| *i == h.id).unwrap_or(usize::MAX));
		Ok(hits.into_iter().filter_map(to_station).collect())
	}

	/// One live station by its id, as browse lists it.
	pub async fn station(&self, client: &reqwest::Client, id: &str) -> Result<Option<Station>> {
		let id = utf8_percent_encode(id, NON_ALPHANUMERIC);
		let live: Live = get_json(
			client,
			&self.url(&format!("/api/v2/content/liveStations?id={id}&limit=1")),
		)
		.await?;
		Ok(live.hits.into_iter().find_map(to_station))
	}

	/// Recent tracks, newest first. `id` is `iheart:<n>` or the bare number.
	pub async fn history(&self, client: &reqwest::Client, id: &str) -> Result<Vec<HistoryItem>> {
		let id = id.strip_prefix("iheart:").unwrap_or(id);
		let id = utf8_percent_encode(id, NON_ALPHANUMERIC);
		let tracks: Tracks = get_json(
			client,
			&self.url(&format!(
				"/api/v3/live-meta/stream/{id}/trackHistory?limit=20"
			)),
		)
		.await?;
		Ok(tracks
			.data
			.into_iter()
			.filter(|t| !t.title.trim().is_empty())
			.map(|t| {
				let (title, artist) = (t.title.trim(), t.artist.trim());
				HistoryItem {
					title: if artist.is_empty() {
						title.to_owned()
					} else {
						format!("{artist} - {title}")
					},
					played_at: t.start_time.map(|s| UNIX_EPOCH + Duration::from_secs(s)),
				}
			})
			.collect())
	}
}

/// iHeart station id in a stream URL such as `https://stream.revma.ihrhls.com/zc1469/hls.m3u8`.
pub fn id_from_url(url: &str) -> Option<String> {
	let u = reqwest::Url::parse(url).ok()?;
	let host = u.host_str()?;
	if host != "ihrhls.com" && !host.ends_with(".ihrhls.com") {
		return None;
	}
	let digits = u.path_segments()?.next()?.strip_prefix("zc")?;
	(!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())).then(|| digits.to_owned())
}

/// Station id of a live page, `https://www.iheart.com/live/z100-1469/`.
pub fn live_page_id(url: &reqwest::Url) -> Option<String> {
	if !matches!(url.host_str(), Some("www.iheart.com" | "iheart.com")) {
		return None;
	}
	let mut parts = url.path_segments()?.filter(|p| !p.is_empty());
	let (Some("live"), Some(slug), None) = (parts.next(), parts.next(), parts.next()) else {
		return None;
	};
	let id = slug.rsplit('-').next()?;
	(!id.is_empty() && id.len() <= 9 && id.bytes().all(|b| b.is_ascii_digit())).then(|| id.to_owned())
}

/// A station's own site, `https://kube933.iheart.com/`. Its pages promote other stations too.
pub fn is_station_site(url: &reqwest::Url) -> bool {
	url.host_str().is_some_and(|host| {
		host.strip_suffix(".iheart.com")
			.is_some_and(|name| !name.is_empty() && !name.contains('.') && !matches!(name, "www" | "api" | "news"))
	})
}

/// The stream a station site is set up for: `"stream":{"id":9346,"primaryPronouncement"`.
pub fn site_stream_id(body: &str) -> Option<String> {
	body.match_indices(r#""stream":{"id":"#).find_map(|(at, key)| {
		let tail = &body[at + key.len()..];
		let id = &tail[..tail.bytes().take_while(u8::is_ascii_digit).count()];
		(!id.is_empty() && id.len() <= 9 && tail[id.len()..].starts_with(r#","primaryPronouncement""#))
			.then(|| id.to_owned())
	})
}

#[cfg(test)]
mod page_tests {
	use super::*;
	use reqwest::Url;

	#[test]
	fn station_pages() {
		let url = |u| Url::parse(u).unwrap();
		assert_eq!(live_page_id(&url("https://www.iheart.com/live/kube-933-hd2-9346/")), Some("9346".into()));
		assert_eq!(live_page_id(&url("https://iheart.com/live/z100-1469")), Some("1469".into()));
		assert_eq!(live_page_id(&url("https://www.iheart.com/live/country/CA/")), None);
		assert_eq!(live_page_id(&url("https://www.iheart.com.evil.example/live/z100-1469/")), None);
		assert!(is_station_site(&url("https://kube933.iheart.com/")));
		assert!(!is_station_site(&url("https://www.iheart.com/")));
		assert!(!is_station_site(&url("https://a.b.iheart.com/")));
		assert!(!is_station_site(&url("https://kube933.iheart.com.evil.example/")));
	}

	#[test]
	fn site_stream_skips_stations_in_articles() {
		let body = r#"{"id":"11340","kind":"station"} "stream":{"id":12,"name":"x"} "stream":{"id":9346,"primaryPronouncement":"KUBE"}"#;
		assert_eq!(site_stream_id(body), Some("9346".into()));
		assert_eq!(site_stream_id(r#""stream":{"id":9346}"#), None);
	}
}

#[cfg(test)]
mod url_tests {
	use super::id_from_url;

	#[test]
	fn id_from_ihrhls_url() {
		let id = |u| id_from_url(u);
		assert_eq!(
			id("https://stream.revma.ihrhls.com/zc1469"),
			Some("1469".into())
		);
		assert_eq!(
			id("https://stream.revma.ihrhls.com/zc1469/hls.m3u8"),
			Some("1469".into())
		);
		assert_eq!(id("https://example.com/zc1469"), None);
		assert_eq!(id("https://stream.revma.ihrhls.com/other"), None);
		assert_eq!(id("https://stream.revma.ihrhls.com/zcx"), None);
		assert_eq!(id("not a url"), None);
	}
}
