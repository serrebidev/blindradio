//! TuneIn (OPML API in JSON): browse by category and location, search.

use super::{Node, SearchQuery};
use crate::Result;
use crate::net::get_json;
use crate::station::{Details, Source, Station, known};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde::Deserialize;

/// What the app can play. Without it TuneIn marks stations "No compatible stream" and
/// tunes them to a spoken refusal.
const FORMATS: &str = "formats=mp3,aac,ogg,hls";
const NOT_SUPPORTED: &str = " - Not Supported";

pub struct TuneIn {
	base: String,
}

#[derive(Deserialize)]
struct Reply {
	#[serde(default)]
	body: Vec<Outline>,
}

#[derive(Deserialize, Default)]
struct Outline {
	#[serde(default, rename = "type")]
	kind: String,
	#[serde(default)]
	item: String,
	#[serde(default)]
	text: String,
	#[serde(default)]
	subtext: String,
	#[serde(default)]
	guide_id: String,
	#[serde(default)]
	key: String,
	#[serde(default, rename = "URL")]
	url: String,
	#[serde(default)]
	children: Vec<Outline>,
}

#[derive(Deserialize)]
struct Described {
	#[serde(default)]
	body: Vec<Description>,
}

/// Any of these can be JSON null.
#[derive(Deserialize, Default)]
struct Description {
	genre_name: Option<String>,
	location: Option<String>,
	slogan: Option<String>,
	language: Option<String>,
	/// The station's own site. A blank one is common.
	url: Option<String>,
}

/// The Browse query of a link worth following. Shows and podcasts are not stations.
fn browse_query(o: &Outline) -> Option<String> {
	if o.kind != "link" || matches!(o.key.as_str(), "nextShows" | "podcast") {
		return None;
	}
	let url = reqwest::Url::parse(&o.url).ok()?;
	let query = url.query()?;
	let shows = query
		.split('&')
		.any(|p| p == "c=podcast" || p.starts_with("filter=p"));
	(url.path().ends_with("/Browse.ashx") && !shows).then(|| query.to_owned())
}

impl TuneIn {
	pub fn new(base: impl Into<String>) -> TuneIn {
		TuneIn { base: base.into() }
	}

	fn url(&self, page: &str, query: &str) -> String {
		format!("{}/{page}.ashx?{query}", self.base.trim_end_matches('/'))
	}

	/// Folders and stations; groups such as "Stations" are flattened. "More Stations" is the
	/// rest of the list.
	fn nodes(&self, outlines: Vec<Outline>, out: &mut Vec<Node>) {
		for o in outlines {
			if o.kind == "link" && o.guide_id.starts_with('r') {
				out.push(Node::Folder {
					id: format!("tunein/{}", o.guide_id),
					name: o.text.trim().to_owned(),
				});
			} else if let Some(query) = browse_query(&o) {
				let id = format!("tunein/{query}");
				out.push(if o.key == "nextStations" {
					Node::LoadMore { id }
				} else {
					Node::Folder {
						id,
						name: o.text.trim().to_owned(),
					}
				});
			} else if let Some(s) = self.station(&o) {
				out.push(Node::Station(s));
			}
			self.nodes(o.children, out);
		}
	}

	fn station(&self, o: &Outline) -> Option<Station> {
		if o.kind != "audio" || o.item != "station" || !o.guide_id.starts_with('s') {
			return None;
		}
		let info = o.subtext.trim();
		let guide = utf8_percent_encode(&o.guide_id, NON_ALPHANUMERIC);
		let text = o.text.trim();
		// "MS NOW - Not Supported": TuneIn's word for today and this place, so the row stays
		// and playing it finds out. Its reason is only spoken if that fails.
		let unavailable = o.key == "unavailable";
		Some(Station {
			id: format!("tunein:{}", o.guide_id),
			name: text
				.strip_suffix(NOT_SUPPORTED)
				.filter(|_| unavailable)
				.unwrap_or(text)
				.to_owned(),
			url: self.url("Tune", &format!("id={guide}&{FORMATS}")),
			source: Source::TuneIn,
			info: (!info.is_empty()).then(|| info.to_owned()),
			details: Details {
				unavailable: unavailable.then(|| known(info).unwrap_or_else(|| patois::t("Not Supported"))),
				..Details::default()
			},
		})
	}

	pub async fn children(&self, client: &reqwest::Client, id: &str) -> Result<Vec<Node>> {
		let query = match id.strip_prefix("tunein/") {
			// TuneIn's own query, as its link gave it.
			Some(query) if query.contains('=') => query.to_owned(),
			Some(guide) => format!("id={}", utf8_percent_encode(guide, NON_ALPHANUMERIC)),
			None if id == "tunein" => {
				return Ok([
					("tunein/c=local", patois::t("Local Radio")),
					("tunein/c=music", patois::t("Music")),
					("tunein/c=talk", patois::t("Talk")),
					("tunein/c=sports", patois::t("Sports")),
					("tunein/r0", patois::t("By Location")),
				]
				.map(|(id, name)| Node::Folder {
					id: id.into(),
					name,
				})
				.into());
			}
			None => return Ok(vec![]),
		};
		// TuneIn's next-page links already carry it.
		let query = if query.contains("formats=") {
			query
		} else {
			format!("{query}&{FORMATS}")
		};
		let reply: Reply =
			get_json(client, &self.url("Browse", &format!("{query}&render=json"))).await?;
		let mut out = Vec::new();
		self.nodes(reply.body, &mut out);
		// A station can sit in both "Local Stations" and "Stations".
		let mut seen = std::collections::HashSet::new();
		out.retain(|n| !matches!(n, Node::Station(s) if !seen.insert(s.id.clone())));
		Ok(out)
	}

	/// What TuneIn's lists leave out, for Station Info. It answers for stations it will not
	/// play as well, and with nothing for one it does not know.
	pub async fn describe(&self, client: &reqwest::Client, guide_id: &str) -> Result<Details> {
		let guide = utf8_percent_encode(guide_id, NON_ALPHANUMERIC);
		let reply: Described =
			get_json(client, &self.url("Describe", &format!("id={guide}&render=json"))).await?;
		let d = reply.body.into_iter().next().unwrap_or_default();
		let text = |field: Option<String>| field.as_deref().and_then(known);
		Ok(Details {
			genre: text(d.genre_name),
			location: text(d.location),
			slogan: text(d.slogan),
			language: text(d.language),
			homepage: text(d.url),
			..Details::default()
		})
	}

	/// TuneIn has no genre, country or language filters; they are ignored.
	pub async fn search(&self, client: &reqwest::Client, q: &SearchQuery) -> Result<Vec<Station>> {
		let name = utf8_percent_encode(q.name.trim(), NON_ALPHANUMERIC);
		let reply: Reply = get_json(
			client,
			&self.url("Search", &format!("query={name}&types=station&{FORMATS}&render=json")),
		)
		.await?;
		let mut out = Vec::new();
		self.nodes(reply.body, &mut out);
		Ok(out
			.into_iter()
			.filter_map(|n| match n {
				Node::Station(s) => Some(s),
				_ => None,
			})
			.collect())
	}
}
