#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaylistEntry {
	pub url: String,
	pub title: Option<String>,
	/// M3U `group-title`; PLS has none.
	pub group: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaylistKind {
	Pls,
	M3u,
	Hls,
	Xspf,
	Asx,
}

fn lines(body: &str) -> impl Iterator<Item = &str> {
	body.trim_start_matches('\u{feff}')
		.lines()
		.map(str::trim)
		.filter(|l| !l.is_empty())
}

fn is_url(s: &str) -> bool {
	let prefix = |p: &str| s.get(..p.len()).is_some_and(|h| h.eq_ignore_ascii_case(p));
	prefix("http://") || prefix("https://") || prefix("sdr://")
}

/// Title and `group-title` of an EXTINF line. The title follows the first comma outside double
/// quotes: attributes like `tvg-name="a, b"` may hold commas.
fn extinf(rest: &str) -> (Option<String>, Option<String>) {
	let mut quoted = false;
	let comma = rest.char_indices().find_map(|(i, c)| match c {
		'"' => {
			quoted = !quoted;
			None
		}
		',' if !quoted => Some(i),
		_ => None,
	});
	let attrs = &rest[..comma.unwrap_or(rest.len())];
	let text = |s: &str| Some(s.trim().to_string()).filter(|t| !t.is_empty());
	let attr = |name: &str| {
		attrs
			.split_once(name)
			.and_then(|(_, v)| v.split_once('"'))
			.and_then(|(a, _)| text(a))
	};
	// m3u_plus lists can leave the title empty and name the channel in tvg-name.
	let title = comma
		.and_then(|c| text(&rest[c + 1..]))
		.or_else(|| attr("tvg-name=\""));
	(title, attr("group-title=\""))
}

pub fn sniff(body: &str) -> Option<PlaylistKind> {
	if body.trim_start_matches('\u{feff}').trim_start().starts_with('<') {
		let mut xml = quick_xml::Reader::from_str(body);
		loop {
			use quick_xml::events::Event;
			match xml.read_event() {
				Ok(Event::Start(e) | Event::Empty(e)) => {
					let name = e.local_name();
					return if name.as_ref() == "playlist" {
						Some(PlaylistKind::Xspf)
					} else {
						name.as_ref().eq_ignore_ascii_case("asx").then_some(PlaylistKind::Asx)
					};
				}
				Ok(Event::Decl(_) | Event::Comment(_) | Event::PI(_) | Event::Text(_)) => {}
				_ => return None,
			}
		}
	}
	let mut m3u = false;
	for l in lines(body) {
		if l.eq_ignore_ascii_case("[playlist]") {
			return Some(PlaylistKind::Pls);
		}
		if l.starts_with("#EXT-X-") {
			return Some(PlaylistKind::Hls);
		}
		if l.starts_with("#EXTM3U") || is_url(l) {
			m3u = true;
		}
	}
	m3u.then_some(PlaylistKind::M3u)
}

pub fn parse_pls(body: &str) -> Vec<PlaylistEntry> {
	use std::collections::BTreeMap;
	let mut files = BTreeMap::new();
	let mut titles = BTreeMap::new();
	for l in lines(body) {
		let Some((key, val)) = l.split_once('=') else {
			continue;
		};
		let key = key.trim().to_ascii_lowercase();
		let val = val.trim();
		if let Some(n) = key.strip_prefix("file").and_then(|n| n.parse::<u32>().ok()) {
			files.insert(n, val.to_string());
		} else if let Some(n) = key
			.strip_prefix("title")
			.and_then(|n| n.parse::<u32>().ok())
		{
			titles.insert(n, val.to_string());
		}
	}
	files
		.into_iter()
		.filter(|(_, url)| !url.is_empty())
		.map(|(n, url)| PlaylistEntry {
			url,
			title: titles.remove(&n).filter(|t| !t.is_empty()),
			group: None,
		})
		.collect()
}

pub fn parse_m3u(body: &str) -> Vec<PlaylistEntry> {
	parse_m3u_counted(body).0
}

/// XSPF track locations can be relative when the playlist arrived over HTTP.
pub fn parse_xspf(body: &str) -> Vec<PlaylistEntry> {
	use serde::Deserialize;
	#[derive(Deserialize)]
	struct Playlist {
		#[serde(rename = "trackList")]
		track_list: TrackList,
	}
	#[derive(Deserialize)]
	struct TrackList {
		#[serde(default, rename = "track")]
		tracks: Vec<Track>,
	}
	#[derive(Deserialize)]
	struct Track {
		#[serde(default, rename = "location")]
		locations: Vec<String>,
		title: Option<String>,
	}
	if sniff(body) != Some(PlaylistKind::Xspf) {
		return Vec::new();
	}
	let Ok(playlist) = quick_xml::de::from_str::<Playlist>(body) else {
		return Vec::new();
	};
	playlist.track_list.tracks.into_iter().flat_map(|track| {
		let title = track.title.as_deref().and_then(crate::station::known);
		track.locations.into_iter()
			.filter_map(move |location| Some(PlaylistEntry {
				url: crate::station::known(&location)?,
				title: title.clone(),
				group: None,
			}))
	}).collect()
}

/// Windows Media's playlist. Read as HTML: tags come in any case, and addresses in it rarely
/// escape their `&`.
pub fn parse_asx(body: &str) -> Vec<PlaylistEntry> {
	let selector = |css| scraper::Selector::parse(css).expect("valid selector");
	let (entry, refs, title) = (selector("entry"), selector("ref"), selector("title"));
	let page = scraper::Html::parse_document(body);
	page.select(&entry).flat_map(|e| {
		let title = e.select(&title).next()
			.and_then(|t| crate::station::known(&t.text().collect::<String>()));
		e.select(&refs)
			.filter_map(|r| crate::station::known(r.value().attr("href")?))
			.map(|url| PlaylistEntry { url, title: title.clone(), group: None })
			.collect::<Vec<_>>()
	}).collect()
}

pub fn parse_asx_counted(body: &str) -> (Vec<PlaylistEntry>, usize) {
	let mut all = parse_asx(body);
	let total = all.len();
	all.retain(|entry| is_url(&entry.url));
	let skipped = total - all.len();
	(all, skipped)
}

pub fn parse_xspf_counted(body: &str) -> (Vec<PlaylistEntry>, usize) {
	let mut all = parse_xspf(body);
	let total = all.len();
	all.retain(|entry| is_url(&entry.url));
	let skipped = total - all.len();
	(all, skipped)
}

pub(crate) fn xspf_location(base: &reqwest::Url, location: &str) -> Option<reqwest::Url> {
	let url = base.join(location).ok()?;
	(matches!(url.scheme(), "http" | "https")
		&& url.username().is_empty()
		&& url.password().is_none()
		&& (!crate::page::is_local(&url) || crate::page::is_local(base)))
		.then_some(url)
}

/// Entries plus how many non-URL entries (local files) were skipped.
pub fn parse_pls_counted(body: &str) -> (Vec<PlaylistEntry>, usize) {
	let all = parse_pls(body);
	let total = all.len();
	let kept: Vec<_> = all.into_iter().filter(|e| is_url(&e.url)).collect();
	let skipped = total - kept.len();
	(kept, skipped)
}

/// Entries plus how many non-URL entries (local files) were skipped.
pub fn parse_m3u_counted(body: &str) -> (Vec<PlaylistEntry>, usize) {
	let mut out = Vec::new();
	let mut skipped = 0;
	let mut pending = None;
	let mut extgrp = None;
	for l in lines(body) {
		if let Some(rest) = l.strip_prefix("#EXTINF:") {
			pending = Some(extinf(rest));
		} else if let Some(rest) = l.strip_prefix("#EXTGRP:") {
			extgrp = Some(rest.trim().to_string()).filter(|g| !g.is_empty());
		} else if l.starts_with('#') {
			// other directives do not consume the pending title
		} else {
			// Any non-directive line consumes the pending title, even a skipped local file.
			let (title, group) = pending.take().unwrap_or_default();
			let group = group.or(extgrp.take());
			if is_url(l) {
				// Kodi's `url|User-Agent=x` suffix is not part of the address.
				// ponytail: per-channel headers are dropped; a station has only a URL to keep them in.
				let url = l.split('|').next().unwrap_or(l).trim_end();
				out.push(PlaylistEntry {
					url: url.to_string(),
					title,
					group,
				});
			} else {
				skipped += 1;
			}
		}
	}
	(out, skipped)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn asx_reads_loose_markup() {
		let body = r#"<ASX version="3.0"><Title>All</Title>
			<Entry><Title>One & Two</Title><Ref HREF="http://a.example/x?a=1&b=2" /></Entry>
			<entry><ref href="mms://old.example/b"/><ref href="http://b.example/c"/></entry></ASX>"#;
		assert_eq!(sniff(body), Some(PlaylistKind::Asx));
		let (rows, skipped) = parse_asx_counted(body);
		assert_eq!(skipped, 1);
		assert_eq!(rows[0].title.as_deref(), Some("One & Two"));
		assert_eq!(rows.iter().map(|r| r.url.as_str()).collect::<Vec<_>>(),
			["http://a.example/x?a=1&b=2", "http://b.example/c"]);
	}

	#[test]
	fn sniff_detects_each_kind() {
		assert_eq!(sniff("[playlist]\nFile1=http://a"), Some(PlaylistKind::Pls));
		assert_eq!(sniff("[PlayList]\n"), Some(PlaylistKind::Pls));
		assert_eq!(
			sniff("#EXTM3U\n#EXT-X-TARGETDURATION:10\n"),
			Some(PlaylistKind::Hls)
		);
		assert_eq!(
			sniff("#EXTM3U\n#EXTINF:-1,A\nhttp://a"),
			Some(PlaylistKind::M3u)
		);
		assert_eq!(sniff("https://a.example/stream"), Some(PlaylistKind::M3u));
		assert_eq!(sniff("<html></html>"), None);
	}

	#[test]
	fn xspf_import_counts_non_web_locations() {
		let body = r#"<playlist xmlns="http://xspf.org/ns/0/"><trackList>
			<track><title>A &amp; B</title><location>file:///home/me/sound.mp3</location>
			<location>https://a.example/live?one=1&amp;two=2</location></track>
			</trackList></playlist>"#;
		let (entries, skipped) = parse_xspf_counted(body);
		assert_eq!(skipped, 1);
		assert_eq!(entries.len(), 1);
		assert_eq!(entries[0].url, "https://a.example/live?one=1&two=2");
		assert_eq!(entries[0].title.as_deref(), Some("A & B"));
	}

	#[test]
	fn pls_pairs_titles_by_number() {
		let body = "[playlist]\nFile2=http://b\nTitle2=Two\nFile1=http://a\nTitle1=One\nNumberOfEntries=2\n";
		let e = parse_pls(body);
		assert_eq!(e.len(), 2);
		assert_eq!(
			(e[0].url.as_str(), e[0].title.as_deref()),
			("http://a", Some("One"))
		);
		assert_eq!(
			(e[1].url.as_str(), e[1].title.as_deref()),
			("http://b", Some("Two"))
		);
		let e = parse_pls("[playlist]\nfile1 = http://c\n");
		assert_eq!(e[0].url, "http://c");
		assert_eq!(e[0].title, None);
	}

	#[test]
	fn m3u_takes_extinf_titles_and_skips_local_files() {
		let body = "#EXTM3U\n#EXTINF:-1,Jazz\nhttp://a\nC:\\music\\a.mp3\n#EXTINF:-1,Lost\nsong.mp3\nhttps://b\n";
		let e = parse_m3u(body);
		assert_eq!(e.len(), 2);
		assert_eq!(
			(e[0].url.as_str(), e[0].title.as_deref()),
			("http://a", Some("Jazz"))
		);
		assert_eq!(
			(e[1].url.as_str(), e[1].title.as_deref()),
			("https://b", None)
		);
	}

	#[test]
	fn m3u_title_after_quoted_comma_and_uppercase_scheme() {
		let body =
			"#EXTINF:-1 tvg-name=\"Jazz, Blues\" tvg-logo=\"x\",Jazz FM\nHTTP://A.example/s\n";
		let e = parse_m3u(body);
		assert_eq!(e.len(), 1);
		assert_eq!(e[0].url, "HTTP://A.example/s");
		assert_eq!(e[0].title.as_deref(), Some("Jazz FM"));
	}

	#[test]
	fn m3u_group_title_is_kept() {
		let body = "#EXTINF:-1 group-title=\" news, talk \" tvg-name=\"x\",CBC\nhttp://a\n#EXTINF:-1,Plain\nhttp://b\n";
		let e = parse_m3u(body);
		assert_eq!(e[0].title.as_deref(), Some("CBC"));
		assert_eq!(e[0].group.as_deref(), Some("news, talk"));
		assert_eq!(e[1].group, None);
		assert_eq!(parse_pls("[playlist]\nFile1=http://c\n")[0].group, None);
	}

	#[test]
	fn m3u_plus_entries_are_read_whole() {
		let body = "#EXTM3U x-tvg-url=\"http://epg/guide.xml\" url-tvg=\"http://epg/guide.xml\"\n\
			#EXTINF:-1 tvg-id=\"rtp.pt\" tvg-name=\"RTP, Antena 1\" tvg-logo=\"http://l/a.png\" group-title=\"Portugal, Radio\",Antena 1\n\
			#EXTVLCOPT:http-user-agent=Mozilla\n\
			http://panel.example/live/u/p/1.ts\n\
			#EXTINF:-1 tvg-name=\"Named Only\" group-title=\"News\",\n\
			http://panel.example/live/u/p/2.m3u8|User-Agent=Mozilla&Referer=http://x\n\
			#EXTINF:-1,Grouped Apart\n\
			#EXTGRP:Music\n\
			http://panel.example/live/u/p/3.ts\n\
			#EXTINF:-1,After The Group\n\
			rtmp://panel.example/live/4\n\
			http://panel.example/live/u/p/5.ts\n";
		assert_eq!(sniff(body), Some(PlaylistKind::M3u));
		let (e, skipped) = parse_m3u_counted(body);
		assert_eq!(skipped, 1, "rtmp cannot be played");
		assert_eq!(e[0].url, "http://panel.example/live/u/p/1.ts");
		assert_eq!(e[0].title.as_deref(), Some("Antena 1"));
		assert_eq!(e[0].group.as_deref(), Some("Portugal, Radio"));
		assert_eq!(e[1].url, "http://panel.example/live/u/p/2.m3u8");
		assert_eq!(e[1].title.as_deref(), Some("Named Only"));
		assert_eq!(e[2].title.as_deref(), Some("Grouped Apart"));
		assert_eq!(e[2].group.as_deref(), Some("Music"));
		assert_eq!(e[3].group, None, "#EXTGRP covers one entry");
	}

	#[test]
	fn pls_skips_empty_file() {
		let e = parse_pls("[playlist]\nFile1=\nFile2=http://b\n");
		assert_eq!(e.len(), 1);
		assert_eq!(e[0].url, "http://b");
	}

	#[test]
	fn m3u_handles_bom_and_crlf() {
		let e = parse_m3u("\u{feff}#EXTM3U\r\n\r\n#EXTINF:-1,T\r\nhttp://a\r\n");
		assert_eq!(e.len(), 1);
		assert_eq!(e[0].title.as_deref(), Some("T"));
		assert_eq!(sniff("\u{feff}#EXTM3U\r\n"), Some(PlaylistKind::M3u));
	}
}
