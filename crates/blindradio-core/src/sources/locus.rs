//! Live microphones from the Locus Sonus sound map.

use super::{Node, SearchQuery, Sort, Sortable, holds_words, sort_rows};
use crate::{CoreError, Result};
use crate::net::get_bytes_within;
use crate::station::{Details, Source, Station};
use reqwest::{Client, Url};
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

pub(super) const ROOT: &str = "locus";
const HOMEPAGE: &str = "https://locusonus.org/soundmap/";
const CREDIT: &str = "Locus Sonus Vitae";
const CACHE_AGE: Duration = Duration::from_secs(5 * 60);
/// The site alone takes over 5 s to answer.
const FETCH_DEADLINE: Duration = Duration::from_secs(30);

pub(super) struct Locus {
	base: String,
	cache: Mutex<Option<(Instant, Arc<Vec<Station>>)>>,
}

#[derive(Deserialize)]
struct Microphone {
	/// The site has sent this as text and as a number.
	id: Option<Value>,
	name: Option<String>,
	url: Option<String>,
	ext: Option<String>,
	city: Option<String>,
	country: Option<String>,
}

fn text(value: Option<String>) -> Option<String> {
	value.as_deref().and_then(crate::station::known)
}

fn station(row: Microphone) -> Option<Station> {
	let id = match row.id? {
		Value::Number(id) => id.to_string(),
		id => crate::station::known(id.as_str()?)?,
	};
	let name = text(row.name)?;
	let mut url = Url::parse(&text(row.url)?).ok()?;
	if !matches!(url.scheme(), "http" | "https")
		|| crate::page::is_local(&url)
		|| !url.username().is_empty()
		|| url.password().is_some()
	{
		return None;
	}
	url.set_fragment(None);
	let codec = match row.ext.as_deref()? {
		"mp3" => "MP3",
		"ogg" => "Ogg",
		_ => return None,
	};
	Some(Station {
		id: format!("locus:{id}"),
		name,
		url: url.to_string(),
		source: Source::Network(CREDIT.into()),
		info: Some(format!("{CREDIT}, {codec}")),
		details: Details {
			genre: Some("Soundscape".into()),
			country: text(row.country),
			location: text(row.city),
			codec: Some(codec.into()),
			homepage: Some(HOMEPAGE.into()),
			..Details::default()
		},
	})
}

impl Locus {
	pub(super) fn new(base: String) -> Self {
		Self {
			base,
			cache: Mutex::new(None),
		}
	}

	/// Ready before the first search asks.
	pub(super) async fn warm(&self, client: &Client) {
		let _ = self.catalogue(client).await;
	}

	async fn catalogue(&self, client: &Client) -> Result<Arc<Vec<Station>>> {
		let mut cache = self.cache.lock().await;
		if let Some((at, rows)) = &*cache
			&& at.elapsed() < CACHE_AGE
		{
			return Ok(rows.clone());
		}
		let address = format!(
			"{}/soundmap/list/active/json/name",
			self.base.trim_end_matches('/')
		);
		let body = get_bytes_within(client, &address, FETCH_DEADLINE).await?;
		let raw: Vec<Microphone> =
			serde_json::from_slice(&body).map_err(|_| CoreError::Http(patois::t("Bad reply")))?;
		let mut ids = HashSet::new();
		let mut urls = HashSet::new();
		let rows = Arc::new(
			raw.into_iter()
				.filter_map(station)
				.filter(|row| ids.insert(row.id.clone()) && urls.insert(row.url.clone()))
				.collect(),
		);
		*cache = Some((Instant::now(), Arc::clone(&rows)));
		Ok(rows)
	}

	pub(super) async fn children(
		&self,
		client: &Client,
		id: &str,
		sort: Sort,
	) -> Result<Vec<Node>> {
		if id != ROOT {
			return Ok(vec![]);
		}
		let mut rows = self
			.catalogue(client)
			.await?
			.iter()
			.cloned()
			.map(|station| {
				let key = Sortable {
					name: station.name.clone(),
					url: station.url.clone(),
					codec: station.details.codec.clone().unwrap_or_default(),
					tags: station.details.genre.clone().unwrap_or_default(),
					..Sortable::default()
				};
				(key, station)
			})
			.collect::<Vec<_>>();
		sort_rows(&mut rows, sort);
		Ok(rows
			.into_iter()
			.map(|(_, row)| Node::Station(row))
			.collect())
	}

	pub(super) async fn search(
		&self,
		client: &Client,
		query: &SearchQuery,
	) -> Result<Vec<Station>> {
		Ok(self
			.catalogue(client)
			.await?
			.iter()
			.filter(|row| {
				super::answers(row, &query.name)
					&& query.country.as_deref().is_none_or(|country| {
						holds_words(row.details.country.as_deref().unwrap_or_default(), country)
					})
					&& query
						.genre
						.as_deref()
						.is_none_or(|genre| holds_words("Soundscape", genre))
					&& query.language.as_deref().is_none_or(str::is_empty)
			})
			.cloned()
			.collect())
	}
}
