//! Find alternative stream addresses for a saved station. The caller chooses what to replace.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use reqwest::Url;
use tokio::task::JoinSet;

use crate::page::verifies;
use crate::sources::{SearchQuery, Sources};
use crate::station::Station;

const MAX_RESULTS: usize = 8;

/// Look up the saved station, rescan its page, and offer alternatives for confirmation.
pub async fn find(sources: &Arc<Sources>, station: &Station) -> Vec<Station> {
	let client = crate::net::client();
	let mut seen = HashSet::from([crate::net::clean_url(&station.url)]);
	if let Some(candidate) = sources.radio_browser_station(&station.id).await
		&& candidate.details.unavailable.is_none()
		&& public_stream(&candidate)
		&& seen.insert(candidate.url.clone())
		&& verifies(&client, &candidate.url).await
	{
		return vec![preview(candidate)];
	}
	let mut page_alternatives = Vec::new();
	if let Some(homepage) = station_homepage(station)
		&& let Ok(Ok(mut found)) = tokio::time::timeout(
			Duration::from_secs(25), crate::page::detect(&client, homepage),
		).await
	{
		found.retain(|s| s.details.unavailable.is_none() && seen.insert(s.url.clone()));
		found.sort_by_key(|s| !same_station(station, s, false));
		found.truncate(MAX_RESULTS);
		if found.first().is_some_and(|s| same_station(station, s, false)) {
			return found.into_iter().map(preview).collect();
		}
		page_alternatives = found;
	}
	let name = station.details.call_sign.as_deref().unwrap_or(&station.name).trim();
	if name.is_empty() {
		return page_alternatives.into_iter().map(preview).collect();
	}
	let found = sources.search(&SearchQuery { name: name.into(), ..SearchQuery::default() }).await;
	let mut probes = JoinSet::new();
	for (rank, candidate) in found.into_iter()
		.filter(|s| s.details.unavailable.is_none() && same_station(station, s, true))
		.filter(public_stream)
		.filter(|s| seen.insert(s.url.clone()))
		.take(MAX_RESULTS)
		.enumerate()
	{
		let client = client.clone();
		probes.spawn(async move {
			verifies(&client, &candidate.url).await.then_some((rank, candidate))
		});
	}
	let mut verified = Vec::new();
	while let Some(result) = probes.join_next().await {
		verified.extend(result.ok().flatten());
	}
	if verified.is_empty() {
		return page_alternatives.into_iter().map(preview).collect();
	}
	verified.sort_by_key(|(rank, _)| *rank);
	verified.into_iter().map(|(_, station)| preview(station)).collect()
}

fn preview(mut station: Station) -> Station {
	// Playing an alternative must not replace a saved same-ID row in Recently Played.
	station.id = format!("url:{}", station.url);
	station
}

fn public_stream(station: &Station) -> bool {
	Url::parse(&station.url).is_ok_and(|url| {
		matches!(url.scheme(), "http" | "https") && !crate::page::is_local(&url)
	})
}

fn key(value: &str) -> String {
	value.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

fn same_station(old: &Station, candidate: &Station, match_homepage: bool) -> bool {
	if old.id == candidate.id {
		return true;
	}
	let same = |a: &str, b: &str| {
		let a = key(a);
		!a.is_empty() && a == key(b)
	};
	let compare = |a: Option<&str>, b: Option<&str>| a.zip(b).map(|(a, b)| same(a, b));
	let call_sign = compare(old.details.call_sign.as_deref(), candidate.details.call_sign.as_deref());
	let country = compare(old.details.country.as_deref(), candidate.details.country.as_deref());
	if call_sign == Some(false) || country == Some(false) {
		return false;
	}
	call_sign == Some(true) || same(&old.name, &candidate.name)
		|| match_homepage && station_homepage(old).zip(station_homepage(candidate))
			.is_some_and(|(a, b)| same_station_page(a, b))
}

fn station_homepage(station: &Station) -> Option<&str> {
	// Every microphone links to the same map, which cannot identify a single station.
	station.details.homepage.as_deref().filter(|_| !station.id.starts_with("locus:"))
}

fn same_station_page(a: &str, b: &str) -> bool {
	fn station_page(url: &str) -> Option<(String, String, Option<String>, Option<u16>)> {
		let url = Url::parse(url).ok()?;
		if !matches!(url.scheme(), "http" | "https") {
			return None;
		}
		let host = url.host_str()?.trim_start_matches("www.");
		let path = url.path().trim_end_matches('/');
		// A network's landing page can represent several stations.
		if path.is_empty() && url.query().is_none() {
			return None;
		}
		Some((host.into(), path.into(), url.query().map(str::to_owned), url.port()))
	}
	station_page(a).zip(station_page(b)).is_some_and(|(a, b)| a == b)
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::station::{Details, Source};

	fn station(name: &str, country: &str, homepage: &str) -> Station {
		Station {
			id: name.into(),
			name: name.into(),
			url: "https://stream.example/live".into(),
			source: Source::Custom,
			info: None,
			details: Details {
				country: Some(country.into()),
				homepage: Some(homepage.into()),
				..Details::default()
			},
		}
	}

	#[test]
	fn matches_station_homepage_even_after_a_rename() {
		let old = station("City FM", "Canada", "http://www.example.com/radio/city/");
		let new = station("City Radio", "Canada", "https://example.com/radio/city#listen");
		assert!(same_station(&old, &new, true));
		assert!(!same_station(&old, &new, false), "a scanned page alone does not rank its rows");
		let other = station("City Radio", "Canada", "https://example.com/radio/country");
		assert!(!same_station(&old, &other, true));
	}

	#[test]
	fn rejects_ambiguous_names_with_conflicting_station_details() {
		let mut old = station("City FM", "Canada", "https://one.example/");
		let mut new = station("City-FM", "Australia", "https://two.example/");
		assert!(!same_station(&old, &new, true));
		new.details.country.clone_from(&old.details.country);
		assert!(same_station(&old, &new, true));
		old.details.call_sign = Some("CABC".into());
		new.details.call_sign = Some("CBCD".into());
		assert!(!same_station(&old, &new, true));
	}
}
