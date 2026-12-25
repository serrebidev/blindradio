//! Published listener mounts on Icecast and SHOUTcast servers.

use reqwest::{Url, header::HeaderMap};
use scraper::Html;
use serde_json::Value;

use super::{Candidate, Rank, is_web, selector};
use crate::station::known;

const ICECAST: &str = "/status-json.xsl";
const SHOUTCAST: &str = "/statistics";

fn is_status(page: &Url) -> bool {
	matches!(page.path(), "/" | "/status.xsl") && page.query().is_none()
}

pub(super) fn advertised(page: &Url, headers: &HeaderMap) -> Option<Url> {
	if !is_status(page) {
		return None;
	}
	let header = |key: &str| {
		headers
			.get(key)
			.and_then(|v| v.to_str().ok())
			.unwrap_or("")
			.to_ascii_lowercase()
	};
	let server = header("server");
	if server.starts_with("icecast") || server.starts_with("rocketstreamingserver") {
		page.join(ICECAST).ok()
	} else if server.starts_with("shoutcast") || header("icy-notice1").starts_with("shoutcast dnas")
	{
		page.join("/statistics?json=1").ok()
	} else {
		None
	}
}

pub(super) fn linked(body: &str, page: &Url) -> Option<Url> {
	if !is_status(page) || !body.contains(ICECAST) {
		return None;
	}
	let status = page.join(ICECAST).ok()?;
	Html::parse_document(body)
		.select(&selector("a[href]"))
		.any(|a| a.attr("href").and_then(|s| page.join(s).ok()).as_ref() == Some(&status))
		.then_some(status)
}

fn mount(page: &Url, path: &str, allow_root: bool) -> Option<Url> {
	if !path.starts_with('/')
		|| path.len() > 2048
		|| path.contains(['?', '#'])
		|| (!allow_root && path == "/")
	{
		return None;
	}
	let decoded = percent_encoding::percent_decode_str(path)
		.decode_utf8()
		.ok()?;
	if decoded.starts_with("//")
		|| decoded.contains(['\\', '?', '#'])
		|| decoded.chars().any(char::is_control)
		|| decoded
			.split('/')
			.any(|part| matches!(part, "." | "..") || part.eq_ignore_ascii_case("admin"))
		|| [ICECAST, SHOUTCAST, "/status.xsl"]
			.iter()
			.any(|p| decoded.eq_ignore_ascii_case(p))
	{
		return None;
	}
	let url = page.join(path).ok()?;
	(url.origin() == page.origin()).then_some(url)
}

fn row(url: Url, label: Option<&str>, bitrate_kbps: Option<u32>, listeners: Option<u32>) -> Candidate {
	Candidate {
		bitrate_kbps: bitrate_kbps.filter(|kbps| (1..=10_000).contains(kbps)),
		listeners,
		..Candidate::new(url, Rank::Provider, label.and_then(known))
	}
}

fn number(v: &Value) -> Option<u32> {
	v.as_u64()
		.and_then(|n| u32::try_from(n).ok())
		.or_else(|| v.as_str()?.trim().parse().ok())
}

pub(super) fn json(body: &str, page: &Url) -> Option<Vec<Candidate>> {
	let icecast = match (page.path(), page.query()) {
		(ICECAST, None) => true,
		(SHOUTCAST, Some("json=1")) => false,
		_ => return None,
	};
	let value: Value = serde_json::from_str(body).unwrap_or_default();
	let rows = if icecast {
		&value["icestats"]["source"]
	} else {
		&value["streams"]
	};
	let entries = match rows {
		Value::Array(rows) => rows.as_slice(),
		Value::Object(_) if icecast => std::slice::from_ref(rows),
		_ => &[],
	};
	let found = entries
		.iter()
		.filter_map(|item| {
			if icecast {
				let advertised = Url::parse(item["listenurl"].as_str()?).ok()?;
				if !is_web(&advertised)
					|| advertised.query().is_some()
					|| advertised.fragment().is_some()
					|| !advertised.username().is_empty()
					|| advertised.password().is_some()
				{
					return None;
				}
				// The status may show a private backend hostname. The mount belongs on the public origin.
				let url = mount(page, advertised.path(), false)?;
				Some(row(
					url,
					item["server_name"].as_str(),
					number(&item["bitrate"]),
					number(&item["listeners"]),
				))
			} else {
				if number(&item["streamstatus"]) != Some(1) {
					return None;
				}
				let url = mount(page, item["streampath"].as_str()?, true)?;
				Some(row(
					url,
					item["servertitle"].as_str(),
					number(&item["bitrate"]),
					number(&item["currentlisteners"]),
				))
			}
		})
		.collect();
	Some(found)
}

pub(super) fn html(document: &Html, page: &Url) -> Vec<Candidate> {
	if !is_status(page) {
		return Vec::new();
	}
	document
		.select(&selector(".stream-container, .roundcont"))
		.filter_map(|card| {
			let heading = card
				.select(&selector(".stream-name, .streamheader h3"))
				.next()?
				.text()
				.collect::<String>();
			let path = heading.trim().strip_prefix("Mount Point ")?;
			let path = path.split_once(": ").map_or(path, |(path, _)| path);
			let url = mount(page, path, false)?;
			let advertised = page.join(&format!("{}.m3u", url.path())).ok()?;
			if !card.select(&selector("a[href]")).any(|a| {
				a.attr("href").and_then(|s| page.join(s).ok()).as_ref() == Some(&advertised)
			}) {
				return None;
			}
			let mut name = None;
			let (mut bitrate, mut listeners) = (None, None);
			for entry in card.select(&selector("tr")) {
				let cells = selector("td");
				let mut cells = entry.select(&cells);
				let Some(field) = cells.next() else { continue };
				let Some(value) = cells.next() else { continue };
				let field = field.text().collect::<String>();
				let value = value.text().collect::<String>();
				match field.trim() {
					"Stream Title:" => name = known(&value),
					"Bitrate:" => {
						bitrate = value.split_whitespace().next().and_then(|v| v.parse().ok())
					}
					"Listeners (current):" | "Current Listeners:" => listeners = value.trim().parse().ok(),
					_ => {}
				}
			}
			Some(row(url, name.as_deref(), bitrate, listeners))
		})
		.collect()
}
