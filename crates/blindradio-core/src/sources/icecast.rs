//! Icecast's public XML directory, shared by browse and search.

use super::{Node, SearchQuery, Sort, Sortable, sort_rows};
use crate::station::{Source, Station};
use crate::{CoreError, Result};
use percent_encoding::{NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use serde::Deserialize;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

const PAGE: usize = 100;
const MAX_BODY: usize = 16 * 1024 * 1024;
const CACHE_AGE: Duration = Duration::from_secs(15 * 60);

/// The list is about 9 MB, more than the usual 8 s allows on a slow line.
const FETCH_DEADLINE: Duration = Duration::from_secs(30);

pub struct Icecast {
	base: String,
	cache: Mutex<Option<(Instant, Arc<Vec<Entry>>)>>,
}

struct Entry {
	station: Station,
	genre: String,
	bitrate: u32,
	codec: String,
}

#[derive(Deserialize)]
struct Directory {
	#[serde(default)]
	entry: Vec<RawEntry>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawEntry {
	server_name: String,
	listen_url: String,
	server_type: String,
	genre: String,
	bitrate: String,
}

fn enc(s: &str) -> String {
	utf8_percent_encode(s, NON_ALPHANUMERIC).to_string()
}

fn folder(id: impl Into<String>, name: impl Into<String>) -> Node {
	Node::Folder {
		id: id.into(),
		name: name.into(),
	}
}

fn to_entry(raw: RawEntry) -> Option<Entry> {
	let name = raw.server_name.trim();
	let kind = raw
		.server_type
		.split(';')
		.next()?
		.trim()
		.to_ascii_lowercase();
	if name.is_empty()
		|| !matches!(
			kind.as_str(),
			"audio/mpeg"
				| "audio/mp3"
				| "audio/x-mpeg"
				| "audio/aac"
				| "audio/aacp"
				| "audio/ogg"
				| "application/ogg"
		) {
		return None;
	}
	let url = reqwest::Url::parse(raw.listen_url.trim()).ok()?;
	if !matches!(url.scheme(), "http" | "https")
		|| url.host_str().is_none()
		|| !url.username().is_empty()
		|| url.password().is_some()
	{
		return None;
	}
	let genre = raw.genre.trim().to_owned();
	let bitrate = raw.bitrate.trim().parse::<u32>().unwrap_or(0);
	let rate = if bitrate > 0 {
		format!("{bitrate}k")
	} else {
		String::new()
	};
	let info = [genre.as_str(), rate.as_str()]
		.into_iter()
		.filter(|s| !s.is_empty())
		.collect::<Vec<_>>()
		.join(", ");
	Some(Entry {
		station: Station {
			id: format!("icecast:{}", enc(url.as_str())),
			name: name.into(),
			url: url.into(),
			source: Source::Icecast,
			info: (!info.is_empty()).then_some(info),
			details: crate::station::Details {
				genre: crate::station::known(&genre),
				codec: crate::station::known(&kind),
				bitrate_kbps: Some(bitrate).filter(|&b| b > 0),
				..Default::default()
			},
		},
		genre,
		bitrate,
		codec: kind,
	})
}

impl Icecast {
	pub fn new(base: impl Into<String>) -> Self {
		Self {
			base: base.into(),
			cache: Mutex::new(None),
		}
	}

	/// Ready before the first search asks.
	pub(super) async fn warm(&self, client: &reqwest::Client) {
		let _ = self.entries(client).await;
	}

	async fn entries(&self, client: &reqwest::Client) -> Result<Arc<Vec<Entry>>> {
		// Keep the lock through fetching so concurrent browse/search calls share one download.
		let mut cache = self.cache.lock().await;
		if let Some((_, entries)) = cache
			.as_ref()
			.filter(|(fetched, _)| fetched.elapsed() < CACHE_AGE)
		{
			return Ok(entries.clone());
		}
		let mut response = client
			.get(format!("{}/yp.xml", self.base.trim_end_matches('/')))
			.timeout(FETCH_DEADLINE)
			.send()
			.await
			.map_err(crate::net::http_err)?;
		if !response.status().is_success() {
			return Err(CoreError::Http(format!(
				"HTTP {}",
				response.status().as_u16()
			)));
		}
		if response
			.content_length()
			.is_some_and(|n| n > MAX_BODY as u64)
		{
			return Err(CoreError::Http(patois::t("Directory too large")));
		}
		let mut body = Vec::new();
		while let Some(chunk) = response.chunk().await.map_err(crate::net::http_err)? {
			if chunk.len() > MAX_BODY - body.len() {
				return Err(CoreError::Http(patois::t("Directory too large")));
			}
			body.extend_from_slice(&chunk);
		}
		// Megabytes of XML: not on a thread the streams need.
		let entries = tokio::task::spawn_blocking(move || {
			let directory: Directory = quick_xml::de::from_reader(body.as_slice()).ok()?;
			let mut seen = HashSet::new();
			Some(
				directory
					.entry
					.into_iter()
					.filter_map(to_entry)
					.filter(|e| seen.insert(e.station.url.clone()))
					.collect::<Vec<_>>(),
			)
		})
		.await
		.ok()
		.flatten()
		.ok_or_else(|| CoreError::Decode(patois::t("Invalid directory")))?;
		let entries = Arc::new(entries);
		*cache = Some((Instant::now(), entries.clone()));
		Ok(entries)
	}

	/// Rows in name order first, so a sort's ties are alphabetical and `Default` keeps
	/// the alphabetical order this directory has always had.
	fn rows(entries: &[&Entry]) -> Vec<(Sortable, Station)> {
		let mut rows: Vec<_> = entries
			.iter()
			.map(|e| {
				(
					Sortable {
						name: e.station.name.clone(),
						bitrate: e.bitrate,
						codec: e.codec.clone(),
						tags: e.genre.clone(),
						url: e.station.url.clone(),
						popularity: 0,
					},
					e.station.clone(),
				)
			})
			.collect();
		rows.sort_by_cached_key(|(k, _)| k.name.to_lowercase());
		rows
	}

	pub async fn children(
		&self,
		client: &reqwest::Client,
		id: &str,
		sort: Sort,
	) -> Result<Vec<Node>> {
		if id == "icecast" {
			return Ok(vec![
				folder("icecast/all", patois::t("All Stations")),
				folder("icecast/genres", patois::t("By Genre")),
			]);
		}
		let (head, offset) = match id.rsplit_once('@') {
			Some((head, off)) => (head, off.parse::<usize>().unwrap_or(0)),
			None => (id, 0),
		};
		if head != "icecast/all" && head != "icecast/genres" && !head.starts_with("icecast/genre/")
		{
			return Ok(vec![]);
		}
		let entries = self.entries(client).await?;
		if head == "icecast/genres" {
			let mut genres: Vec<_> = entries
				.iter()
				.map(|e| e.genre.as_str())
				.filter(|g| !g.is_empty())
				.collect::<HashSet<_>>()
				.into_iter()
				.collect();
			genres.sort_by_key(|g| (g.to_lowercase(), *g));
			return Ok(genres
				.into_iter()
				.map(|g| folder(format!("icecast/genre/{}", enc(g)), g))
				.collect());
		}
		let genre = head
			.strip_prefix("icecast/genre/")
			.map(|g| percent_decode_str(g).decode_utf8_lossy());
		let matching: Vec<&Entry> = entries
			.iter()
			.filter(|e| genre.as_ref().is_none_or(|g| e.genre == *g))
			.collect();
		let mut rows = Self::rows(&matching);
		sort_rows(&mut rows, sort);
		let mut nodes: Vec<_> = rows
			.into_iter()
			.skip(offset)
			.take(PAGE)
			.map(|(_, station)| Node::Station(station))
			.collect();
		if matching.len() > offset + PAGE {
			nodes.push(Node::LoadMore {
				id: format!("{head}@{}", offset + PAGE),
			});
		}
		Ok(nodes)
	}

	pub async fn search(
		&self,
		client: &reqwest::Client,
		query: &SearchQuery,
	) -> Result<Vec<Station>> {
		let name = query.name.trim().to_lowercase();
		let genre = query.genre.as_deref().unwrap_or("").trim().to_lowercase();
		let entries = self.entries(client).await?;
		let matching: Vec<&Entry> = entries
			.iter()
			.filter(|e| {
				e.station.name.to_lowercase().contains(&name)
					&& e.genre.to_lowercase().contains(&genre)
			})
			.collect();
		let mut rows = Self::rows(&matching);
		sort_rows(&mut rows, query.sort);
		Ok(rows.into_iter().map(|(_, station)| station).collect())
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[tokio::test]
	async fn cache_expires_after_fifteen_minutes() {
		let ice = Icecast::new("http://127.0.0.1:0");
		*ice.cache.lock().await = Some((Instant::now(), Arc::new(vec![])));
		assert!(ice.entries(&crate::net::client()).await.unwrap().is_empty());
		*ice.cache.lock().await = Some((Instant::now() - CACHE_AGE, Arc::new(vec![])));
		assert!(ice.entries(&crate::net::client()).await.is_err());
	}
}
