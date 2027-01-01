use std::borrow::Cow;

use serde::{Deserialize, Serialize};

/// Where a station came from. Ids follow the source: `rb:<uuid>`, `tunein:<guide_id>`,
/// `iheart:<id>`, `icecast:<url>`, `shoutcast:<id>`, `internet-radio:<slug>`,
/// `iprd:<id>`, `live365:<mount>`, `orb:<country>.<alias>`, `recommended:<file>:<address>`,
/// `net:<network-slug>:<slug>`, `custom:<uuid-v4>`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Source {
	RadioBrowser,
	TuneIn,
	IHeart,
	Icecast,
	Shoutcast,
	InternetRadio,
	/// A directory no longer offered. Stays so saved stations from it still load.
	LautFm,
	Iprd,
	RadioNet,
	Live365,
	OnlineRadioBox,
	/// The BlindRadio Directory of submitted stations.
	Directory,
	Recommended,
	/// The Moondust open station dataset (12moon commons, CC0).
	Moondust,
	/// A curated network; the string is its display name.
	Network(String),
	#[default]
	Custom,
}

impl Source {
	pub fn label(&self) -> Cow<'_, str> {
		let name = match self {
			Source::RadioBrowser => "Radio Browser",
			Source::TuneIn => "TuneIn",
			Source::IHeart => "iHeartRadio",
			Source::Icecast => "Icecast",
			Source::Shoutcast => "SHOUTcast",
			Source::InternetRadio => "Internet-Radio",
			Source::LautFm => "laut.fm",
			Source::Iprd => "IPRD",
			Source::RadioNet => "radio.net",
			Source::Live365 => "Live365",
			Source::OnlineRadioBox => "Online Radio Box",
			Source::Directory => "BlindRadio Directory",
			Source::Recommended => "Recommended Radio Streams",
			Source::Moondust => "Moondust",
			Source::Network(name) => name,
			Source::Custom => return patois::t("Custom").into(),
		};
		name.into()
	}
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Station {
	pub id: String,
	pub name: String,
	pub url: String,
	#[serde(default)]
	pub source: Source,
	/// Short second column, e.g. `Jazz, France, AAC 128k`.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub info: Option<String>,
	/// What the directory says about it, for Station Info.
	#[serde(default, skip_serializing_if = "Details::is_empty")]
	pub details: Details,
}

/// A directory's facts about a station, each only where the directory gives it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Details {
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub genre: Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub country: Option<String>,
	/// Finer than a country, in the directory's own words: `London, UK`.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub location: Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub slogan: Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub language: Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub codec: Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub bitrate_kbps: Option<u32>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub homepage: Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub call_sign: Option<String>,
	/// A web receiver's antenna, its hardware, and what its owner says about it.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub antenna: Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub equipment: Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub about: Option<String>,
	/// Why the directory says it will not play. Said only when playing it fails.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub unavailable: Option<String>,
}

impl Details {
	pub fn is_empty(&self) -> bool {
		*self == Details::default()
	}
}

/// A station picked by chance, never the one at `playing` while there is another.
pub fn random(stations: &[Station], playing: Option<&str>) -> Option<usize> {
	let others: Vec<usize> =
		(0..stations.len()).filter(|&i| Some(stations[i].id.as_str()) != playing).collect();
	let roll = uuid::Uuid::new_v4().as_u128() as usize;
	others.get(roll.checked_rem(others.len())?).copied()
}

/// `None` for blank directory text.
pub fn known(text: &str) -> Option<String> {
	Some(text.trim().to_owned()).filter(|t| !t.is_empty())
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn plan1_json_still_loads() {
		let s: Station = serde_json::from_str(r#"{"id":"a","name":"A","url":"http://x"}"#).unwrap();
		assert_eq!(s.source, Source::Custom);
		assert_eq!(s.info, None);
	}

	#[test]
	fn random_leaves_out_the_playing_station() {
		let rows = ["a", "b"].map(|id| Station {
			id: id.into(),
			name: id.into(),
			url: id.into(),
			source: Source::Custom,
			info: None,
			details: Details::default(),
		});
		assert_eq!(random(&rows, Some("a")), Some(1));
		assert_eq!(random(&rows[..1], Some("a")), None);
		assert_eq!(random(&[], None), None);
	}

	#[test]
	fn source_labels() {
		assert_eq!(Source::RadioBrowser.label(), "Radio Browser");
		assert_eq!(Source::TuneIn.label(), "TuneIn");
		assert_eq!(Source::IHeart.label(), "iHeartRadio");
		assert_eq!(Source::LautFm.label(), "laut.fm");
		assert_eq!(Source::Network("BBC".into()).label(), "BBC");
		assert_eq!(Source::Custom.label(), "Custom");
	}
}

#[cfg(test)]
mod json_form_tests {
	use super::*;

	#[test]
	fn source_json_form_is_pinned() {
		for (source, json) in [
			(Source::RadioBrowser, r#""RadioBrowser""#),
			(Source::TuneIn, r#""TuneIn""#),
			(Source::IHeart, r#""IHeart""#),
			(Source::Icecast, r#""Icecast""#),
			(Source::Shoutcast, r#""Shoutcast""#),
			(Source::InternetRadio, r#""InternetRadio""#),
			(Source::LautFm, r#""LautFm""#),
			(Source::Iprd, r#""Iprd""#),
			(Source::Live365, r#""Live365""#),
			(Source::OnlineRadioBox, r#""OnlineRadioBox""#),
			(Source::Recommended, r#""Recommended""#),
			(Source::Moondust, r#""Moondust""#),
			(Source::Network("BBC".into()), r#"{"Network":"BBC"}"#),
			(Source::Custom, r#""Custom""#),
		] {
			assert_eq!(serde_json::to_string(&source).unwrap(), json);
			assert_eq!(serde_json::from_str::<Source>(json).unwrap(), source);
		}
	}
}
