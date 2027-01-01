//! Radios other people share on the web, tuned from here: FM-DX Webserver (FM), KiwiSDR (shortwave),
//! UberSDR (shortwave too), OpenWebRX (whatever bands its owner set up) and SpyServer (FM). A station's address is the
//! receiver's own page, so a pasted link works and an exported playlist stays readable. `net::open` spots the page; `run` holds the
//! session and hands its audio to the decoder like any other stream.
//!
//! An FM-DX receiver is one radio for everyone on it: tuning moves all its listeners. KiwiSDR and
//! UberSDR tune per listener. OpenWebRX does too, inside the band its radio is on; choosing another band moves
//! everyone on that radio. SpyServer lets one listener move the radio. Protocol details learned from
//! StreamSift (MIT, Andre Louis).

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use bytes::Bytes;
use crossbeam_channel::Sender;
use futures_util::{SinkExt, StreamExt};
use parking_lot::Mutex;
use reqwest::{Client, Url};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio::time::{sleep, timeout};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::{Role, WebSocketConfig};

use crate::station::Station;
use crate::stream::send;
use crate::{CoreError, Result};

pub mod chat;
mod spy;
mod uber;
pub(crate) use spy::answers as spy_answers;

/// A receiver that sends no audio for this long is lost.
const STALL: Duration = Duration::from_secs(15);
const CONNECT: Duration = Duration::from_secs(10);
/// KiwiSDR's configuration is one large message.
const MAX_MESSAGE: usize = 4 * 1024 * 1024;
/// How often an FM-DX receiver is asked what it is tuned to, and right after tuning it.
const FM_POLL: Duration = Duration::from_secs(3);
const FM_CONFIRM: Duration = Duration::from_millis(400);
const FM_CONFIRMS: u32 = 8;
/// Changes this close together are sent as one: FM-DX servers ban an address for a burst.
const FM_GATHER: Duration = Duration::from_millis(100);
/// What an FM-DX tuner can cover. Many receive only FM, and do not say so.
const FM_AM_LOW: u64 = 144_000;
const FM_AM_HIGH: u64 = 30_000_000;
const FM_LOW: u64 = 64_000_000;
const FM_HIGH: u64 = 108_000_000;
const KIWI_KEEPALIVE: Duration = Duration::from_secs(4);
/// OpenWebRX sends broadcast FM and DAB at one rate and everything else at half of it.
const WEBRX_RATE: u32 = 48_000;
/// OpenWebRX+ bans a listener whose band changes add up: each counts for what is missing to ten
/// seconds since the one before, and 30 is the end.
const BAND_REST: f64 = 10.0;
const BAND_LIMIT: f64 = 20.0;
/// After a SpyServer's address: FM there has American channels and treble.
pub(crate) const AMERICAN: &str = "region=2";
/// Steps one seek takes at most. Servers ban listeners that sweep the band.
const SEEK_STEPS: u32 = 20;
/// The same below FM, where each listener tunes alone and channels are close together.
const SEEK_STEPS_ALONE: u32 = 60;
/// How much stronger than the emptiest frequency met a station is.
const SEEK_RISE: i32 = 10;
/// How much weaker the next frequency is when a station was the top. Beside a strong one, several
/// are about the same.
const SEEK_FALL: i32 = 6;
/// The same two below FM: a channel there does not hear its neighbours, and a full band leaves no
/// empty one to compare with.
const SEEK_RISE_AM: i32 = 7;
const SEEK_FALL_AM: i32 = 4;
/// Below this many dBf an FM-DX receiver plays mostly hiss, whatever it makes of the RDS.
const FM_CLEAR: i32 = 20;
/// Where a KiwiSDR starts when nothing was tuned before: a time signal, heard almost everywhere.
const KIWI_START_HZ: u64 = 5_000_000;
/// The owner's time limit or a full receiver: connecting again would only push in.
pub(crate) fn over() -> String {
	patois::t("Receiver ended the session")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
	FmDx,
	Kiwi,
	OpenWebRx,
	SpyServer,
	Uber,
}

/// A way to demodulate: what the server calls it, its name here, and its filter in Hz.
#[derive(Debug, PartialEq, Eq)]
pub struct Mode {
	pub id: &'static str,
	label: &'static str,
	low: i64,
	high: i64,
}

const fn mode(id: &'static str, label: &'static str, low: i64, high: i64) -> Mode {
	Mode { id, label, low, high }
}

static KIWI_MODES: [Mode; 16] = [
	mode("am", "AM", -4900, 4900),
	mode("amn", crate::t("AM narrow"), -2500, 2500),
	mode("amw", crate::t("AM wide"), -6000, 6000),
	mode("sam", crate::t("Synchronous AM"), -4900, 4900),
	mode("sal", crate::t("Synchronous AM, lower sideband"), -4900, 0),
	mode("sau", crate::t("Synchronous AM, upper sideband"), 0, 4900),
	mode("sas", crate::t("Synchronous AM, sidebands in stereo"), -4900, 4900),
	mode("qam", crate::t("C-QUAM AM stereo"), -4900, 4900),
	mode("lsb", "LSB", -2700, -300),
	mode("lsn", crate::t("LSB narrow"), -2400, -300),
	mode("usb", "USB", 300, 2700),
	mode("usn", crate::t("USB narrow"), 300, 2400),
	mode("cw", "CW", 300, 700),
	mode("cwn", crate::t("CW narrow"), 470, 530),
	mode("nbfm", crate::t("Narrowband FM"), -6000, 6000),
	mode("nnfm", crate::t("Narrowband FM, narrow"), -3000, 3000),
];

/// The first six are on every server.
static WEBRX_MODES: [Mode; 9] = [
	mode("am", "AM", -4000, 4000),
	mode("lsb", "LSB", -2700, -300),
	mode("usb", "USB", 300, 2700),
	mode("cw", "CW", 350, 950),
	mode("nfm", crate::t("Narrowband FM"), -4000, 4000),
	mode("wfm", crate::t("Wide FM"), -75_000, 75_000),
	mode("sam", crate::t("Synchronous AM"), -4000, 4000),
	mode("bcfm", crate::t("Wide FM, stereo"), -90_000, 90_000),
	mode("dab", crate::t("Digital radio (DAB)"), -1_024_000, 1_024_000),
];

static UBER_MODES: [Mode; 8] = [
	mode("am", "AM", -5000, 5000),
	mode("sam", crate::t("Synchronous AM"), -5000, 5000),
	mode("lsb", "LSB", -2700, -50),
	mode("usb", "USB", 50, 2700),
	mode("cwu", "CW", -200, 200),
	mode("cwl", crate::t("CW, lower sideband"), -200, 200),
	mode("nfm", crate::t("Narrowband FM"), -5000, 5000),
	mode("fm", "FM", -8000, 8000),
];

impl Mode {
	pub fn label(&self) -> String {
		patois::t(self.label)
	}

	/// It takes its whole channel: there is no filter to set.
	fn whole(&self) -> bool {
		matches!(self.id, "bcfm" | "dab")
	}

	fn is_wide_fm(&self) -> bool {
		matches!(self.id, "wfm" | "bcfm")
	}
}

/// What somebody came to an OpenWebRX receiver for, as the end of its address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Want {
	Fm,
	Am,
	Dab,
	/// Aircraft, ships and two-way radio.
	Talk,
}

impl Want {
	pub(crate) const ALL: [Want; 4] = [Want::Fm, Want::Am, Want::Dab, Want::Talk];

	pub(crate) fn id(self) -> &'static str {
		match self {
			Want::Fm => "fm",
			Want::Am => "am",
			Want::Dab => "dab",
			Want::Talk => "vhf",
		}
	}

	fn of(kind: Kind, url: &Url) -> Option<Want> {
		Want::ALL.into_iter().find(|w| kind == Kind::OpenWebRx && url.fragment() == Some(w.id()))
	}

	/// Whether a band of this name and range has it.
	pub(crate) fn fits(self, name: &str, (low, high): (u64, u64)) -> bool {
		let ranges: &[(u64, u64)] = match self {
			Want::Fm => &[(88_000_000, 107_500_000)],
			Want::Am => &[(150_000, 30_000_000)],
			Want::Dab => &[(174_000_000, 240_000_000)],
			Want::Talk => &[(118_000_000, 174_000_000), (380_000_000, 520_000_000)],
		};
		ranges.iter().any(|(from, to)| low < *to && high > *from)
			// Others share these frequencies; an owner who set up DAB says so.
			&& (self != Want::Dab || name.to_lowercase().contains("dab"))
	}

	/// `at`, in a mode that plays it.
	fn suited(self, mut at: Tuning) -> Tuning {
		let mode = match self {
			Want::Fm if !at.mode.is_some_and(Mode::is_wide_fm) => "wfm",
			Want::Dab => "dab",
			_ => return at,
		};
		at.mode = Kind::OpenWebRx.mode(mode);
		at
	}
}

/// A stretch its owner set an OpenWebRX receiver up for. Everyone on that radio is on the same one.
#[derive(Clone, Debug, PartialEq)]
pub struct Band {
	id: String,
	pub name: String,
	range: Option<(u64, u64)>,
}

/// The bands in an OpenWebRX receiver's `status.json`, by the name it gives them in a session.
pub(crate) fn web_bands(status: &Value) -> Vec<(String, (u64, u64))> {
	status["sdrs"].as_array().into_iter().flatten()
		.flat_map(|sdr| {
			let radio = sdr["name"].as_str().unwrap_or_default();
			sdr["profiles"].as_array().into_iter().flatten().filter_map(move |p| {
				let (center, half) = (p["center_freq"].as_u64()?, p["sample_rate"].as_u64()? / 2);
				Some((format!("{radio} {}", p["name"].as_str()?), (center.saturating_sub(half), center + half)))
			})
		})
		.collect()
}

/// Spaces out band changes, by the server's own sum.
struct BandRest {
	last: Instant,
	sum: f64,
}

impl BandRest {
	fn missing(&self, now: Instant) -> f64 {
		BAND_REST - now.duration_since(self.last).as_secs_f64()
	}

	/// How long to wait before the next change.
	fn wait(&self, now: Instant) -> Duration {
		let missing = self.missing(now);
		if missing > 0.0 && self.sum + missing > BAND_LIMIT { Duration::from_secs_f64(missing + 0.5) } else { Duration::ZERO }
	}

	fn changed(&mut self, now: Instant) {
		let missing = self.missing(now);
		self.sum = if missing < 0.0 { 0.0 } else { self.sum + missing };
		self.last = now;
	}
}

impl Kind {
	pub fn label(self) -> &'static str {
		match self {
			Kind::FmDx => "FM-DX",
			Kind::Kiwi => "KiwiSDR",
			Kind::OpenWebRx => "OpenWebRX",
			Kind::SpyServer => "SpyServer",
			Kind::Uber => "UberSDR",
		}
	}

	/// Covers shortwave and tunes for one listener alone: moving to the next one keeps the frequency.
	fn is_personal(self) -> bool {
		matches!(self, Kind::Kiwi | Kind::Uber)
	}

	/// Tuning moves everyone who listens there.
	pub fn is_shared(self) -> bool {
		matches!(self, Kind::FmDx | Kind::SpyServer)
	}

	/// Empty where the receiver has none to choose. `State::modes` is what one offers.
	fn modes(self) -> &'static [Mode] {
		match self {
			Kind::FmDx | Kind::SpyServer => &[],
			Kind::Kiwi => &KIWI_MODES,
			Kind::OpenWebRx => &WEBRX_MODES,
			Kind::Uber => &UBER_MODES,
		}
	}

	/// How far from the carrier a filter can reach, in Hz: the audio carries no more.
	fn limit(self, mode: &Mode) -> i64 {
		match self {
			Kind::OpenWebRx if mode.whole() => mode.high,
			Kind::OpenWebRx if mode.id == "wfm" => 100_000,
			Kind::OpenWebRx => 12_000,
			Kind::Uber if matches!(mode.id, "am" | "sam" | "nfm" | "fm") => 12_000,
			_ => 6000,
		}
	}

	fn mode(self, id: &str) -> Option<&'static Mode> {
		self.modes().iter().find(|m| m.id == id)
	}

	/// The mode another kind of receiver was on, or the nearest this one has.
	fn like(self, mode: Option<&Mode>) -> Option<&'static Mode> {
		let id = mode.map_or("am", |m| m.id);
		self.mode(id)
			.or_else(|| self.mode(match id {
				"lsn" => "lsb",
				"usn" => "usb",
				"cw" | "cwn" => "cwu",
				"cwu" | "cwl" => "cw",
				"nbfm" | "nnfm" => "nfm",
				"nfm" | "fm" => "nbfm",
				_ => "am",
			}))
	}
}

/// Turns the sound of a mode into text, on the receiver's side.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Decoder {
	pub id: &'static str,
	label: &'static str,
	/// The sidebands this receiver runs it on.
	usb: bool,
	lsb: bool,
}

impl Decoder {
	pub fn label(&self) -> String {
		patois::t(self.label)
	}
}

/// The decoders whose answer is plain text; a receiver offers others that answer with tables.
const DECODERS: [(&str, &str); 6] = [
	("cwdecoder", crate::t("Morse code")),
	("rtty170", crate::t("RTTY 170 Hz, 45 baud")),
	("rtty450", crate::t("RTTY 450 Hz, 50 baud")),
	("rtty85", crate::t("RTTY 85 Hz, 50 baud")),
	("bpsk31", "BPSK31"),
	("bpsk63", "BPSK63"),
];
/// Where in the sideband a decoder listens, in Hz.
pub const TONES: std::ops::RangeInclusive<u32> = 400..=2300;
const TONE: u32 = 1000;
/// Squelch levels, in dBm.
pub const SQUELCH: std::ops::RangeInclusive<i32> = -130..=-20;
/// Narrowest filter, in Hz.
const NARROWEST: u32 = 50;
/// Decoded text kept.
const TEXT_LIMIT: usize = 4000;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Tuning {
	hz: u64,
	mode: Option<&'static Mode>,
	/// Filter width in Hz; `None` is the mode's own.
	width: Option<u32>,
	/// Both ends of the filter, set one by one. Takes the place of `width`.
	edges: Option<(i64, i64)>,
	/// OpenWebRX: silence below this many dBm.
	squelch: Option<i32>,
	decoder: Option<Decoder>,
	tone: u32,
}

/// Something to change about a receiver.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Change {
	Tune { hz: u64, mode: Option<&'static Mode> },
	Width(Option<u32>),
	/// Low and high end of the filter in Hz from the carrier: see `State::parse_edges`.
	Edges(i64, i64),
	Squelch(Option<i32>),
	Decoder(Option<Decoder>),
	Tone(u32),
	/// FM-DX, for everyone listening.
	Mono(bool),
	/// FM-DX, for everyone listening: one of `State::antennas`.
	Antenna(usize),
	/// FM-DX, for everyone listening: one of `State::filters`, on or off.
	Filter(usize, bool),
	/// OpenWebRX, for everyone on the same radio: one of `State::bands`.
	Band(usize),
	/// One of `State::programmes`.
	Programme(usize),
}

impl Tuning {
	fn new(hz: u64, mode: Option<&'static Mode>) -> Tuning {
		Tuning { hz, mode, width: None, edges: None, squelch: None, decoder: None, tone: TONE }
	}

	fn take(&mut self, change: Change) {
		match change {
			Change::Tune { hz, mode } => {
				self.hz = hz;
				if mode.is_some() && mode != self.mode {
					// A width for AM means nothing to CW.
					(self.mode, self.width, self.edges) = (mode, None, None);
				}
				self.decoder = self.decoder.filter(|d| d.runs_on(self.mode));
			}
			Change::Width(width) => (self.width, self.edges) = (width, None),
			Change::Edges(low, high) => (self.width, self.edges) = (None, Some((low, high))),
			Change::Squelch(squelch) => self.squelch = squelch,
			Change::Tone(tone) => self.tone = tone,
			Change::Decoder(decoder) => {
				self.decoder = decoder;
				if let Some(d) = decoder.filter(|d| !d.runs_on(self.mode)) {
					self.mode = Kind::OpenWebRx.mode(if d.usb { "usb" } else { "lsb" });
				}
				if decoder.is_some() {
					// It needs the whole sideband its tone sits in.
					(self.width, self.edges) = (None, None);
				}
			}
			Change::Mono(_) | Change::Antenna(_) | Change::Filter(..) | Change::Band(_) | Change::Programme(_) => {}
		}
	}

	/// The filter's edges around the carrier, in Hz.
	fn cut(&self, mode: &Mode, limit: i64) -> (i64, i64) {
		if let Some((low, high)) = self.edges {
			return (low.max(-limit), high.min(limit));
		}
		let Some(width) = self.width.map(i64::from) else {
			return (mode.low, mode.high);
		};
		let (low, high) = if mode.id.starts_with("cw") || mode.low < 0 && mode.high > 0 {
			let middle = i64::midpoint(mode.low, mode.high);
			(middle - width / 2, middle + width / 2)
		} else if mode.high <= 0 {
			(mode.high - width, mode.high)
		} else {
			(mode.low, mode.low + width)
		};
		(low.max(-limit), high.min(limit))
	}
}

impl Decoder {
	fn runs_on(self, mode: Option<&Mode>) -> bool {
		mode.is_some_and(|m| m.id == "usb" && self.usb || m.id == "lsb" && self.lsb)
	}

	/// One entry of a receiver's `modes` message.
	fn read(entry: &Value) -> Option<Decoder> {
		if entry["type"] != "digimode" {
			return None;
		}
		let (id, label) = *DECODERS.iter().find(|(id, _)| entry["modulation"] == *id)?;
		let on = |side: &str| entry["underlying"].as_array().is_some_and(|m| m.iter().any(|m| m == side));
		let (usb, lsb) = (on("usb"), on("lsb"));
		(usb || lsb).then_some(Decoder { id, label, usb, lsb })
	}
}

/// A stretch of a KiwiSDR's own band plan and its channel spacing.
#[derive(Clone, Copy, Debug, PartialEq)]
struct PlanBand {
	low: u64,
	high: u64,
	/// 1 to 3; 0 is everywhere.
	region: u64,
	step: u64,
}

/// What a connected receiver is doing.
#[derive(Clone, Debug, PartialEq)]
pub struct State {
	pub kind: Kind,
	pub hz: u64,
	pub mode: Option<&'static Mode>,
	/// The modes to choose from.
	pub modes: Vec<&'static Mode>,
	pub low_hz: u64,
	pub high_hz: u64,
	/// In the receiver's own unit: see `signal_label`.
	pub signal: Option<i32>,
	/// The FM station's RDS name.
	pub station: Option<String>,
	/// Its RDS code, which tells stations of one name apart.
	pub pi: Option<String>,
	/// FM-DX: how far away the transmitter is, in km.
	pub distance: Option<u32>,
	pub stereo: Option<bool>,
	/// The owner lets listeners tune.
	pub tunable: bool,
	/// The last tuning did not take.
	pub refused: bool,
	/// FM-DX: asked for something and not there yet, so `hz` is still the old frequency.
	pub waiting: bool,
	/// FM-DX and OpenWebRX: how many others are listening.
	pub others: Option<u32>,
	/// Filter width chosen, in Hz; `None` is the mode's own.
	pub width: Option<u32>,
	/// The filter's ends chosen one by one, in Hz from the carrier.
	edges: Option<(i64, i64)>,
	/// OpenWebRX: silent below this many dBm.
	pub squelch: Option<i32>,
	/// Text decoders the receiver offers, and the one running.
	pub decoders: Vec<Decoder>,
	pub decoder: Option<Decoder>,
	pub tone: u32,
	/// What the decoder has read.
	pub text: String,
	/// FM-DX: forced to mono, for everyone listening. `None` where guests cannot change it.
	pub mono: Option<bool>,
	/// FM-DX: antennas to choose from, and the one in use.
	pub antennas: Vec<String>,
	pub antenna: Option<usize>,
	/// FM-DX: the tuner's own filters by the name its page gives them, on or off.
	pub filters: Vec<(String, bool)>,
	/// FM-DX: filter widths of this tuner, in Hz.
	fm_widths: Vec<u32>,
	/// OpenWebRX: the bands its owner set up, and the one its radio is on.
	pub bands: Vec<Band>,
	pub band: Option<usize>,
	/// DAB: what the multiplex carries, and what is on.
	pub programmes: Vec<String>,
	pub programme: Option<usize>,
	/// Channel spacing of medium wave where the receiver is.
	am_channel: u64,
	/// ITU region of the receiver, 1 to 3; 0 when it does not say.
	region: u64,
	plan: Arc<Vec<PlanBand>>,
	page: String,
	/// Where listeners write to each other. `None` where the receiver has none.
	pub chat: Option<Arc<chat::Chat>>,
}

/// `4625`, `98.5`: no more decimals than needed.
fn trimmed(hz: u64, unit: u64) -> String {
	let (whole, rest) = (hz / unit, hz % unit);
	let digits = unit.ilog10() as usize;
	let text = format!("{whole}.{rest:0digits$}");
	text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

fn hz_of(number: &str, unit: u64) -> Option<u64> {
	let value: f64 = number.trim().replace(',', ".").parse().ok()?;
	(value.is_finite() && value > 0.0).then(|| (value * unit as f64).round() as u64)
}

impl State {
	/// A receiver that has said nothing yet.
	fn new(kind: Kind, page: String) -> State {
		State {
			kind,
			hz: 0,
			mode: None,
			modes: kind.modes().iter().take(if kind == Kind::OpenWebRx { 6 } else { usize::MAX }).collect(),
			low_hz: 0,
			high_hz: 0,
			signal: None,
			station: None,
			pi: None,
			distance: None,
			stereo: None,
			tunable: false,
			refused: false,
			waiting: false,
			others: None,
			width: None,
			edges: None,
			squelch: None,
			decoders: Vec::new(),
			decoder: None,
			tone: TONE,
			text: String::new(),
			mono: None,
			antennas: Vec::new(),
			antenna: None,
			filters: Vec::new(),
			fm_widths: Vec::new(),
			bands: Vec::new(),
			band: None,
			programmes: Vec::new(),
			programme: None,
			am_channel: 9000,
			region: 0,
			plan: Arc::default(),
			page,
			chat: None,
		}
	}

	/// Narrow, usual and wide filter widths for the mode, in Hz; on FM-DX all its tuner has. Empty
	/// where there is no filter to set.
	pub fn widths(&self) -> Vec<u32> {
		if self.kind == Kind::FmDx {
			return self.fm_widths.clone();
		}
		let Some(mode) = self.mode.filter(|m| !m.whole()) else {
			return Vec::new();
		};
		let usual = (mode.high - mode.low) as u32;
		let widest = (2 * self.kind.limit(mode)) as u32;
		let mut widths = vec![(usual / 2).max(NARROWEST), usual, (usual * 3 / 2).min(widest)];
		widths.dedup();
		widths
	}

	/// A typed filter width in kHz, in Hz. An FM-DX tuner has only some: the nearest.
	pub fn parse_width(&self, text: &str) -> Option<u32> {
		if self.kind == Kind::FmDx {
			let wanted = u32::try_from(hz_of(text, 1000)?).ok()?;
			return self.fm_widths.iter().copied().min_by_key(|w| w.abs_diff(wanted));
		}
		let widest = 2 * self.kind.limit(self.mode?) as u64;
		hz_of(text, 1000).filter(|w| (u64::from(NARROWEST)..=widest).contains(w)).map(|w| w as u32)
	}

	/// Low and high end of the filter in use, in Hz from the carrier. `None` where there is no
	/// filter to set, or only whole widths.
	pub fn edges(&self) -> Option<(i64, i64)> {
		let mode = self.mode.filter(|m| !m.whole())?;
		let now = Tuning { width: self.width, edges: self.edges, ..Tuning::new(self.hz, Some(mode)) };
		Some(now.cut(mode, self.kind.limit(mode)))
	}

	/// On another mode now, with that mode's own filter.
	pub fn changed_to(&mut self, mode: Option<&'static Mode>) {
		(self.mode, self.width, self.edges) = (mode, None, None);
	}

	/// Typed ends of the filter, in Hz from the carrier.
	pub fn parse_edges(&self, low: &str, high: &str) -> Option<(i64, i64)> {
		let limit = self.kind.limit(self.mode?);
		// A minus sign copied from a web page can be another character.
		let hz = |text: &str| text.trim().replace(['\u{2212}', '\u{2013}'], "-").parse::<i64>().ok().filter(|hz| hz.abs() <= limit);
		let (low, high) = (hz(low)?, hz(high)?);
		(high - low >= i64::from(NARROWEST)).then_some((low, high))
	}

	/// The filter's width where one was chosen, in Hz, however it was set.
	pub fn chosen_width(&self) -> Option<u32> {
		self.width.or_else(|| self.edges().filter(|_| self.edges.is_some()).map(|(low, high)| (high - low) as u32))
	}

	fn scale(&self) -> u64 {
		if self.kind.is_shared() || self.low_hz >= 30_000_000 { 1_000_000 } else { 1000 }
	}

	/// The unit frequencies are shown and typed in.
	pub fn unit(&self) -> &'static str {
		if self.scale() == 1000 { "kHz" } else { "MHz" }
	}

	/// `hz` in `unit()`, without the unit.
	pub fn number(&self, hz: u64) -> String {
		trimmed(hz, self.scale())
	}

	/// `98.5 MHz`, `4625 kHz USB`.
	pub fn describe(&self) -> String {
		let mut text = format!("{} {}", self.number(self.hz), self.unit());
		if let Some(mode) = self.mode {
			text = format!("{text} {}", mode.label());
		}
		text
	}

	/// The whole range, `87.5 - 108 MHz`.
	pub fn range(&self) -> String {
		format!("{} - {} {}", self.number(self.low_hz), self.number(self.high_hz), self.unit())
	}

	/// What is on, in one line: `98.5 MHz, KISS, 58 dBf`.
	pub fn summary(&self) -> String {
		[Some(self.describe()), self.station.clone(), self.signal_label()]
			.into_iter().flatten().collect::<Vec<_>>().join(", ")
	}

	/// The ends of the band `hz` is in. FM-DX tuners have nothing between shortwave and FM.
	fn band_at(&self, hz: u64) -> (u64, u64) {
		let (low, high) = match self.kind {
			Kind::FmDx if hz <= FM_AM_HIGH => (self.low_hz, self.high_hz.min(FM_AM_HIGH)),
			Kind::FmDx => (self.low_hz.max(FM_LOW), self.high_hz),
			_ => (self.low_hz, self.high_hz),
		};
		if low <= high { (low, high) } else { (self.low_hz, self.high_hz) }
	}

	fn covers(&self, hz: u64) -> bool {
		let (low, high) = self.band_at(hz);
		(low..=high).contains(&hz)
	}

	/// Takes in decoded text, keeping the newest.
	fn read(&mut self, text: &str) {
		self.text.extend(text.chars().filter(|c| *c == '\n' || !c.is_control()));
		let over = self.text.chars().count().saturating_sub(TEXT_LIMIT);
		if let Some((at, _)) = self.text.char_indices().nth(over).filter(|_| over > 0) {
			self.text.drain(..at);
		}
	}

	/// `58 dBf`, `-73 dBm`. Only the difference between two frequencies says much.
	pub fn signal_label(&self) -> Option<String> {
		let unit = match self.kind {
			Kind::FmDx => "dBf",
			// Below the loudest its samples can hold.
			Kind::SpyServer | Kind::Uber => "dBFS",
			Kind::Kiwi | Kind::OpenWebRx => "dBm",
		};
		self.signal.map(|s| format!("{s} {unit}"))
	}

	/// A typed frequency, when this receiver covers it. In `unit()`, unless it names its own.
	pub fn parse(&self, text: &str) -> Option<u64> {
		self.typed(text).filter(|hz| self.covers(*hz))
	}

	/// The band that has a typed frequency the present one does not.
	pub fn other_band(&self, text: &str) -> Option<&Band> {
		let hz = self.typed(text)?;
		self.bands.iter().find(|b| b.range.is_some_and(|(low, high)| (low..=high).contains(&hz)))
	}

	fn typed(&self, text: &str) -> Option<u64> {
		let text = text.trim().to_lowercase();
		let (number, unit) = if let Some(number) = text.strip_suffix("mhz") {
			(number, 1_000_000)
		} else if let Some(number) = text.strip_suffix("khz") {
			(number, 1000)
		} else {
			(text.as_str(), self.scale())
		};
		hz_of(number, unit)
	}

	/// Steps to offer, in Hz.
	pub fn steps(&self) -> &'static [u64] {
		if self.kind.is_shared() {
			&[1000, 5000, 9000, 10_000, 50_000, 100_000, 200_000]
		} else {
			&[100, 500, 1000, 5000, 9000, 10_000, 12_500, 25_000, 100_000]
		}
	}

	/// The usual spacing for this band and mode.
	fn usual_step(&self) -> u64 {
		if self.kind.is_shared() && self.hz > FM_AM_HIGH {
			return if self.region == 2 { 200_000 } else { 100_000 };
		}
		match self.mode.map_or("am", |m| m.id) {
			"wfm" | "bcfm" => 100_000,
			"lsb" | "lsn" | "usb" | "usn" | "cw" | "cwn" | "cwu" | "cwl" => self.planned_step().unwrap_or(1000),
			"nbfm" | "nnfm" | "nfm" | "fm" => self.planned_step().unwrap_or(12_500),
			_ if (148_500..=283_500).contains(&self.hz) => 9000,
			_ if (526_500..=1_710_000).contains(&self.hz) => self.am_channel,
			_ => self.planned_step().unwrap_or(5000),
		}
	}

	/// The spacing the receiver's own band plan gives this frequency.
	fn planned_step(&self) -> Option<u64> {
		self.plan.iter()
			.find(|b| (b.region == 0 || b.region == self.region) && (b.low..=b.high).contains(&self.hz))
			.map(|b| b.step)
	}

	/// One step up or down from `hz`, onto the step's own channels. `None` takes the usual step.
	pub fn step(&self, hz: u64, step: Option<u64>, up: bool) -> u64 {
		const AMERICAN: u64 = 200_000;
		let automatic = step.is_none();
		let step = step.unwrap_or_else(|| self.usual_step());
		// FM in the Americas sits on odd tenths, which are not multiples of 200 kHz.
		let next = match (up, step == AMERICAN) {
			(true, true) if automatic => (hz + step / 2) / step * step + step / 2,
			(false, true) if automatic => ((hz + step / 2).saturating_sub(1) / step * step).saturating_sub(step / 2),
			(true, true) => hz + step,
			(false, true) => hz.saturating_sub(step),
			(true, false) => (hz / step + 1) * step,
			(false, false) => (hz.saturating_sub(1) / step) * step,
		};
		let (low, high) = self.band_at(hz);
		next.clamp(low, high)
	}

	/// The address that opens this receiver on this frequency, in the form its own site uses.
	/// FM-DX and SpyServer have no such form, so theirs is ours. An FM-DX receiver goes there only
	/// when nobody else is on it: see `alone`.
	pub fn link(&self) -> Option<String> {
		let hz = self.hz;
		if self.kind.is_shared() {
			let region = if self.kind == Kind::SpyServer && self.region == 2 { format!("{AMERICAN},") } else { String::new() };
			return (hz > 0).then(|| format!("{}#{region}freq={hz}", self.page));
		}
		let mode = self.mode?.id;
		match self.kind {
			Kind::FmDx | Kind::SpyServer => None,
			Kind::Kiwi => Some(format!("{}?f={}{mode}", self.page, trimmed(hz, 1000))),
			Kind::Uber => Some(format!("{}?freq={hz}&mode={mode}", self.page)),
			Kind::OpenWebRx => Some(format!("{}#freq={hz},mod={mode}", self.page)),
		}
	}
}

impl State {
	/// Whether a title only repeats the frequency, which a tuning window has just said.
	pub fn is_frequency(&self, title: &str) -> bool {
		match self.kind {
			Kind::Kiwi | Kind::Uber => true,
			Kind::FmDx | Kind::SpyServer => title.ends_with(" MHz"),
			// `98.5 MHz Wide FM`; with a comma, the station follows.
			Kind::OpenWebRx => title.starts_with(|c: char| c.is_ascii_digit())
				&& (title.contains(" MHz") || title.contains(" kHz"))
				&& !title.contains(", "),
		}
	}

	/// Whether there are stations to look for: everywhere but in digital radio.
	pub fn can_seek(&self) -> bool {
		self.tunable && self.mode.is_none_or(|m| m.id != "dab")
	}

	/// Broadcast FM is on, where a station can have stereo and RDS.
	pub fn is_fm(&self) -> bool {
		match self.kind {
			Kind::FmDx => self.hz >= FM_LOW,
			Kind::SpyServer => true,
			Kind::OpenWebRx => self.mode.is_some_and(Mode::is_wide_fm),
			Kind::Kiwi | Kind::Uber => false,
		}
	}

	/// `station` tuned as now, to save under `link()`'s address.
	pub fn saved(&self, station: &Station, link: String) -> Station {
		// Saved again from a saved one: its old frequency goes.
		let name = station.name.rsplit_once(" - ")
			.filter(|(_, end)| end.starts_with(|c: char| c.is_ascii_digit()) && (end.contains(" kHz") || end.contains(" MHz")))
			.map_or(station.name.as_str(), |(name, _)| name);
		Station {
			id: format!("receiver:{link}"),
			name: format!("{name} - {}", self.describe()),
			url: link,
			..station.clone()
		}
	}
}

/// What to do after a frequency on the way to the next station.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sought {
	/// Go here and measure.
	Try(u64),
	/// The station is here.
	Found(u64),
	/// None in reach of one seek; it stopped here.
	Nothing(u64),
}

/// Looks for the next station, one step at a time. The caller tunes and measures.
///
/// Stereo or RDS tells a station at once. On strength alone it takes one step more, to see whether
/// that was the top.
#[derive(Debug)]
pub struct Seek {
	up: bool,
	/// The strength it started at, until that station is behind.
	leaving: Option<i32>,
	/// The strength and RDS code it started at.
	from: (i32, Option<String>),
	floor: i32,
	best: Option<(u64, i32)>,
	steps: u32,
}

impl Seek {
	pub fn new(up: bool) -> Seek {
		Seek { up, leaving: None, from: (0, None), floor: 0, best: None, steps: 0 }
	}

	/// `state` as measured on the frequency asked for last.
	pub fn next(&mut self, state: &State) -> Sought {
		let (hz, signal) = (state.hz, state.signal.unwrap_or(i32::MIN / 2));
		let quiet = state.signal.unwrap_or(i32::MAX);
		let (rise, fall) = if state.is_fm() { (SEEK_RISE, SEEK_FALL) } else { (SEEK_RISE_AM, SEEK_FALL_AM) };
		// Morse is narrower than its usual step.
		let step = state.mode.filter(|m| m.id.starts_with("cw")).map(|_| 500);
		if self.steps == 0 {
			(self.leaving, self.floor) = (Some(signal), quiet);
			self.from = (signal, state.pi.clone());
		} else {
			self.floor = self.floor.min(quiet);
			// Out of the filter it was in.
			let behind = match state.mode.filter(|_| !state.is_fm()) {
				Some(mode) => u64::from(self.steps) * step.unwrap_or_else(|| state.usual_step()) >= mode.low.abs_diff(mode.high),
				None => self.steps > 3,
			};
			if behind || self.leaving.is_some_and(|from| signal.abs_diff(from) >= rise as u32) {
				self.leaving = None;
			}
			// A strong station is heard beside its own frequency too: its top is the one before.
			if let Some((top, strength)) = self.best && signal <= strength - fall {
				return Sought::Found(top);
			}
			// One step off, the station just left can still be read.
			let same = self.steps == 1 && state.pi.is_some() && state.pi == self.from.1 && signal <= self.from.0;
			let named = !same && (state.pi.is_some() || state.stereo == Some(true));
			// An FM-DX tuner knows neither beside a station. Software radios do, 100 kHz off.
			let exact = state.kind == Kind::FmDx || state.usual_step() >= 200_000;
			if state.kind != Kind::FmDx || !state.is_fm() || signal >= FM_CLEAR {
				if named && exact {
					return Sought::Found(hz);
				}
				if self.leaving.is_none()
					&& self.best.is_none_or(|(_, strength)| signal > strength)
					&& (named || signal >= self.floor.saturating_add(rise))
				{
					self.best = Some((hz, signal));
				}
			}
		}
		let on = state.step(hz, step, self.up);
		let most = if state.kind.is_shared() || state.is_fm() { SEEK_STEPS } else { SEEK_STEPS_ALONE };
		self.steps += 1;
		if on == hz || self.steps > most {
			return self.best.map_or(Sought::Nothing(hz), |(top, _)| Sought::Found(top));
		}
		Sought::Try(on)
	}
}

/// How many dB better another frequency must be before the one in use is left for it.
const FINE_GAIN: i32 = 3;
/// The same for an AM carrier, which stands out more; less is noise coming and going.
const FINE_GAIN_AM: i32 = 8;
/// On FM, this many dB below the strongest is still the same station at its best.
const FINE_FLAT: i32 = 6;
/// Half the filter in Hz while an AM carrier is looked for: nothing else is as strong in there.
const FINE_FILTER: i64 = 500;

/// Looks for the sweet spot of the station being heard: a little to each side, then the best.
/// The caller tunes and measures.
#[derive(Debug)]
pub struct Fine {
	from: u64,
	/// Distance between two tries.
	grid: u64,
	tries: Vec<u64>,
	heard: Vec<(u64, i32, bool)>,
	/// Speech comes and goes: it takes longer, and its loudest counts.
	pub speech: bool,
}

impl Fine {
	/// `None` in digital radio, which has no side to lean to.
	pub fn new(state: &State) -> Option<Fine> {
		if !state.can_seek() {
			return None;
		}
		let id = state.mode.map_or("am", |m| m.id);
		let (grid, each, speech) = if state.is_fm() {
			(50_000, 2, false)
		} else if id.contains("fm") {
			(2500, 2, false)
		} else if id.starts_with("cw") {
			(200, 3, true)
		} else if id.contains("am") || id.starts_with("sa") {
			(1000, 5, false)
		} else {
			(250, 4, true)
		};
		// AM carriers sit on whole kHz, FM stations on whole 50 kHz.
		let middle = if speech || id.contains("fm") && !state.is_fm() { state.hz } else { (state.hz + grid / 2) / grid * grid };
		// Nearest first, one side and then the other. The last one is tried first.
		let mut tries: Vec<u64> = (1..=each).rev()
			.flat_map(|n| [middle.saturating_sub(n * grid), middle + n * grid])
			.chain((middle != state.hz).then_some(middle))
			.filter(|hz| state.covers(*hz) && *hz != state.hz)
			.collect();
		tries.push(state.hz);
		Some(Fine { from: state.hz, grid, tries, heard: Vec::new(), speech })
	}

	/// The frequency to measure first: the one in use.
	pub fn from(&self) -> u64 {
		self.from
	}

	/// What was measured on the frequency asked for last: its strength, and stereo or RDS.
	/// `Nothing` is back where it began, which was best.
	pub fn next(&mut self, signal: i32, named: bool) -> Sought {
		if let Some(hz) = self.tries.pop() {
			self.heard.push((hz, signal, named));
		}
		if let Some(hz) = self.tries.last() {
			return Sought::Try(*hz);
		}
		let known = self.heard.iter().any(|h| h.2);
		let (_, here, here_known) = self.heard[0];
		let best = self.heard.iter().filter(|h| h.2 == known).map(|h| h.1).max().unwrap_or(here);
		// An FM tuner hears a station about as well 50 kHz beside it: the middle of where it does.
		let near = if self.grid == 50_000 { FINE_FLAT } else { 0 };
		let top: Vec<(u64, i32)> = self.heard.iter().filter(|h| h.2 == known && h.1 >= best.saturating_sub(near)).map(|h| (h.0, h.1)).collect();
		let middle = top.iter().map(|t| t.0).sum::<u64>() / top.len().max(1) as u64;
		// Two in the middle: FM stations are on whole 100 kHz, but for very few.
		let spot = top.iter().min_by_key(|(hz, strength)| (hz.abs_diff(middle), near > 0 && hz % 100_000 != 0, -strength, hz.abs_diff(self.from)))
			.map_or(self.from, |t| t.0);
		// Alike everywhere is only noise, or one station over the whole stretch.
		let flat = near > 0 && top.len() < self.heard.len() && best >= FM_CLEAR;
		if spot != self.from && (best >= here.saturating_add(if self.grid == 1000 { FINE_GAIN_AM } else { FINE_GAIN }) || known != here_known || flat) {
			Sought::Found(spot)
		} else {
			Sought::Nothing(self.from)
		}
	}
}

/// The filter closed down to find a carrier with. Opens again when dropped.
pub struct Narrowed {
	station_url: String,
	before: Change,
}

impl Narrowed {
	/// `None` where only AM would gain by it and this is not AM, or its filter is for everyone.
	pub fn new(station_url: &str) -> Option<Narrowed> {
		let state = state(station_url)?;
		let am = state.mode.is_some_and(|m| m.id.starts_with("am") || m.id.starts_with("sa") || m.id == "qam");
		if state.kind.is_shared() || !am {
			return None;
		}
		let before = state.edges.map_or(Change::Width(state.width), |(low, high)| Change::Edges(low, high));
		change(station_url, Change::Edges(-FINE_FILTER, FINE_FILTER))
			.then(|| Narrowed { station_url: station_url.to_owned(), before })
	}
}

impl Drop for Narrowed {
	fn drop(&mut self) {
		if !change(&self.station_url, self.before)
			&& let Some(last) = LAST.lock().get_mut(&self.station_url)
		{
			// Disconnected: it comes back with what was last set.
			last.take(self.before);
		}
	}
}

struct Session {
	station_url: String,
	state: Arc<Mutex<State>>,
	commands: mpsc::UnboundedSender<Change>,
	posts: mpsc::UnboundedSender<chat::Post>,
}

static SESSIONS: Mutex<Vec<Session>> = Mutex::new(Vec::new());
/// What each receiver was last tuned to, by station address, so a reconnect stays there. The
/// `PERSONAL` entry follows every KiwiSDR and UberSDR: moving to the next one keeps the frequency.
static LAST: LazyLock<Mutex<HashMap<String, Tuning>>> = LazyLock::new(Mutex::default);
const PERSONAL: &str = "personal";
/// Receiver pages met so far and what they are, so the dial does not warm them and playing one
/// need not read its page first.
static KNOWN: LazyLock<Mutex<HashMap<String, Kind>>> = LazyLock::new(Mutex::default);

/// What the receiver behind this station is doing, while it is connected.
pub fn state(station_url: &str) -> Option<State> {
	let sessions = SESSIONS.lock();
	let session = sessions.iter().find(|s| s.station_url == station_url)?;
	let state = session.state.lock().clone();
	Some(state)
}

/// Tunes the receiver behind this station. A recording of the same station follows: it is the
/// same radio. False when it is not connected, not tunable, or does not cover `hz`.
pub fn tune(station_url: &str, hz: u64, mode: Option<&str>) -> bool {
	let mut sent = false;
	for session in SESSIONS.lock().iter().filter(|s| s.station_url == station_url) {
		let mut state = session.state.lock();
		if !state.tunable || !state.covers(hz) {
			continue;
		}
		if state.kind.is_shared() && hz == state.hz && !state.waiting {
			// Already there: sent again, it would only clear the station's name for everyone.
			sent = true;
			continue;
		}
		state.waiting = state.kind == Kind::FmDx;
		let mode = mode.and_then(|id| state.kind.mode(id)).or(state.mode);
		state.refused = false;
		sent |= session.commands.send(Change::Tune { hz, mode }).is_ok();
	}
	sent
}

/// Changes something else about the receiver behind this station. False when it is not connected
/// or has nothing of the kind.
pub fn change(station_url: &str, change: Change) -> bool {
	let mut sent = false;
	for session in SESSIONS.lock().iter().filter(|s| s.station_url == station_url) {
		let state = session.state.lock();
		let fits = match change {
			Change::Tune { .. } => false,
			Change::Width(_) => !state.widths().is_empty(),
			Change::Edges(..) => state.edges().is_some(),
			Change::Antenna(at) => at < state.antennas.len(),
			Change::Filter(at, _) => at < state.filters.len(),
			Change::Band(at) => at < state.bands.len(),
			Change::Programme(at) => at < state.programmes.len(),
			Change::Squelch(_) => state.kind == Kind::OpenWebRx,
			Change::Decoder(d) => state.kind == Kind::OpenWebRx && d.is_none_or(|d| state.decoders.contains(&d)),
			Change::Tone(tone) => state.kind == Kind::OpenWebRx && TONES.contains(&tone),
			Change::Mono(_) => state.mono.is_some(),
		};
		sent |= fits && state.tunable && session.commands.send(change).is_ok();
	}
	sent
}

/// Whether this address is a receiver's, connected or not. Opening one holds a listening slot on
/// somebody's radio, so only a play does it.
pub fn is_known(station_url: &str) -> bool {
	Url::parse(station_url).is_ok_and(|u| {
		u.port() == Some(8073) || kiwi_proxied(&u) || u.scheme() == "sdr"
			// Saved on a frequency: warming it would tune it.
			|| u.fragment().is_some_and(|f| f.starts_with("freq="))
	})
		|| KNOWN.lock().contains_key(station_url)
}

/// Whether kiwisdr.com relays this receiver, as it does for about half of them.
fn kiwi_proxied(url: &Url) -> bool {
	url.host_str().is_some_and(|h| h.ends_with(".proxy.kiwisdr.com") || h.ends_with(".proxy2.kiwisdr.com"))
}

/// Where to ask a KiwiSDR. The lists name relayed ones without a port, and port 80 there only
/// sends us on to 8073. The relay refuses a listener who connects often, for minutes and for every
/// receiver behind it, so each connection saved counts.
fn kiwi_direct(base: &Url) -> Url {
	let mut url = base.clone();
	if url.scheme() == "http" && url.port().is_none() && kiwi_proxied(&url) {
		let _ = url.set_port(Some(8073));
	}
	url
}

pub(crate) fn remember(station_url: &str, kind: Kind) {
	KNOWN.lock().insert(station_url.to_owned(), kind);
}

/// The receiver at this address when its page has nothing to add. An FM-DX page says what guests
/// may do, so that one is always read.
pub(crate) fn known_page(station_url: &str) -> Option<Page> {
	let url = Url::parse(station_url).ok()?;
	let kind = KNOWN.lock().get(station_url).copied()
		.or_else(|| kiwi_proxied(&url).then_some(Kind::Kiwi))
		.filter(|k| matches!(k, Kind::Kiwi | Kind::OpenWebRx | Kind::Uber))?;
	Some(Page {
		tuning: link_tuning(kind, &url),
		want: Want::of(kind, &url),
		unread: true,
		..Page::bare(kind, base_of(&url))
	})
}

/// A receiver that did not answer where `known_page` said: its page tells where it is now. It is
/// no receiver of this kind any more when this is `None`.
async fn moved(client: &Client, page: &Page, station_url: &str) -> Option<Page> {
	// A relayed KiwiSDR is nothing else, and asking more makes the relay refuse for longer.
	if !page.unread || kiwi_proxied(&page.base) {
		return None;
	}
	KNOWN.lock().remove(station_url);
	match crate::net::open(client, station_url).await {
		Ok(crate::net::Opened::Receiver(found)) if found.kind == page.kind => {
			remember(station_url, page.kind);
			Some(*found)
		}
		_ => None,
	}
}

/// The station was left: one saved on a frequency, or picked for a band, opens there next time,
/// not where it was left.
pub(crate) fn left(station_url: &str) {
	let explicit = Url::parse(station_url).is_ok_and(|u| {
		[Kind::Kiwi, Kind::OpenWebRx, Kind::Uber].iter().any(|k| link_tuning(*k, &u).is_some())
			|| Want::ALL.iter().any(|w| u.fragment() == Some(w.id()))
	});
	if explicit {
		LAST.lock().remove(station_url);
	}
}

/// Removes its session when the connection ends, however it ends.
struct Registered(Arc<Mutex<State>>);

impl Registered {
	/// The last one is what the listener writes in its chat.
	fn new(station_url: &str, state: State) -> (Registered, mpsc::UnboundedReceiver<Change>, mpsc::UnboundedReceiver<chat::Post>) {
		let state = Arc::new(Mutex::new(state));
		let (commands, rx) = mpsc::unbounded_channel();
		let (posts, written) = mpsc::unbounded_channel();
		SESSIONS.lock().push(Session {
			station_url: station_url.to_owned(),
			state: state.clone(),
			commands,
			posts,
		});
		(Registered(state), rx, written)
	}

	/// Called before the receiver is told: the listener can leave while that is on its way, and a
	/// tuning noted after `left` would open there next time.
	fn tuned(&self, station_url: &str, to: Tuning) -> String {
		let mut state = self.0.lock();
		if to.decoder.is_some() && (to.decoder, to.tone) != (state.decoder, state.tone) {
			state.text.clear();
		}
		if state.hz != to.hz {
			(state.station, state.pi, state.stereo) = (None, None, None);
		}
		(state.hz, state.mode) = (to.hz, to.mode);
		(state.width, state.edges, state.squelch) = (to.width, to.edges, to.squelch);
		(state.decoder, state.tone) = (to.decoder, to.tone);
		let mut last = LAST.lock();
		last.insert(station_url.to_owned(), to);
		if state.kind.is_personal() {
			// The next receiver gets the frequency, not this one's filter.
			last.insert(PERSONAL.to_owned(), Tuning::new(to.hz, to.mode));
		}
		state.describe()
	}
}

impl Drop for Registered {
	fn drop(&mut self) {
		SESSIONS.lock().retain(|s| !Arc::ptr_eq(&s.state, &self.0));
	}
}

/// A receiver's page, as `net::open` found it.
#[derive(Clone, Debug)]
pub struct Page {
	pub kind: Kind,
	pub title: Option<String>,
	/// Where the receiver answers, after redirects, ending in a slash.
	base: Url,
	tuning: Option<Tuning>,
	/// FM-DX: the page offers its frequency box to guests, and its stereo switch.
	guests_tune: bool,
	guests_mono: bool,
	/// FM-DX: the band its owner allows.
	limits: Option<(u64, u64)>,
	/// FM-DX: what its page lets guests choose. Empty where it does not.
	widths: Vec<Choice>,
	antennas: Vec<Choice>,
	/// FM-DX: the names of its two filter switches.
	filters: Vec<String>,
	/// OpenWebRX: which of its bands is wanted.
	want: Option<Want>,
	/// Made up from the address alone: see `known_page`.
	unread: bool,
}

/// An entry of a list on an FM-DX page.
#[derive(Clone, Debug, PartialEq)]
struct Choice {
	value: String,
	/// What tuners with older firmware call it.
	old: String,
	label: String,
}

fn base_of(url: &Url) -> Url {
	let mut base = url.clone();
	base.set_query(None);
	base.set_fragment(None);
	let path = format!("{}/", base.path().trim_end_matches('/'));
	base.set_path(&path);
	base
}

/// An UberSDR sends browsers on to the page of its present design; it answers above that.
fn uber_base(at: &Url) -> Url {
	let mut base = base_of(at);
	if let Some(above) = base.path().strip_suffix("v2/").map(str::to_owned) {
		base.set_path(&above);
	}
	base
}

/// The frequency in a receiver's own link: `?f=4625.00usbz10`, `#freq=7055000,mod=lsb`,
/// `?freq=7055000&mode=lsb`. Ours for the others: `#freq=98500000`, `#region=2,freq=98500000`.
fn link_tuning(kind: Kind, url: &Url) -> Option<Tuning> {
	match kind {
		Kind::Kiwi => {
			let value = url.query_pairs().find(|(k, _)| k == "f")?.1.into_owned();
			let end = value.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(value.len());
			let hz = hz_of(&value[..end], 1000)?;
			// `amn` before `am`; a zoom such as `z10` can follow.
			let mode = kind.modes().iter()
				.filter(|m| value[end..].starts_with(m.id))
				.max_by_key(|m| m.id.len());
			Some(Tuning::new(hz, mode.or(kind.mode("am"))))
		}
		Kind::OpenWebRx | Kind::FmDx | Kind::SpyServer => {
			let fields: HashMap<&str, &str> = url.fragment()?.split(',')
				.filter_map(|f| f.split_once('='))
				.collect();
			let hz = fields.get("freq")?.parse().ok()?;
			Some(Tuning::new(hz, fields.get("mod").and_then(|m| kind.mode(m))))
		}
		Kind::Uber => {
			let field = |name: &str| url.query_pairs().find(|(k, _)| k == name).map(|(_, v)| v);
			let hz = field("freq")?.parse().ok().filter(|hz| *hz > 0)?;
			Some(Tuning::new(hz, field("mode").and_then(|m| kind.mode(&m)).or(kind.mode("am"))))
		}
	}
}

/// The band an FM-DX page says its owner allows: `Limit: 87.5 MHz - 108 MHz`.
fn limits(text: &str) -> Option<(u64, u64)> {
	text.split("Limit:").skip(1).find_map(|rest| {
		let mut ends = rest.split("MHz").map(|n| hz_of(n.trim().trim_start_matches('-'), 1_000_000));
		let (low, high) = (ends.next()??, ends.next()??);
		(low < high).then_some((low, high))
	})
}

/// Whether `html`, read from `at`, is a receiver's page. `asked` is the address before redirects,
/// which can drop the frequency in it.
pub(crate) fn detect(asked: &str, at: &Url, html: &str) -> Option<Page> {
	// Cheap look first: every web page opened by mistake comes through here.
	let kind = if html.contains("openwebrx-frequency-container") {
		Kind::OpenWebRx
	} else if html.contains("3las.js") {
		Kind::FmDx
	} else if html.contains("src=\"kiwisdr") {
		Kind::Kiwi
	} else if html.contains("| UberSDR</title>") {
		Kind::Uber
	} else {
		return None;
	};
	let page = scraper::Html::parse_document(html);
	let has = |css: &str| {
		scraper::Selector::parse(css).is_ok_and(|s| page.select(&s).next().is_some())
	};
	if kind == Kind::FmDx && !has("button.playbutton") {
		return None;
	}
	let choices = |css: &str| -> Vec<Choice> {
		let Some(css) = scraper::Selector::parse(css).ok().filter(|_| kind == Kind::FmDx) else {
			return Vec::new();
		};
		page.select(&css)
			.filter_map(|li| Some(Choice {
				value: li.attr("data-value")?.to_owned(),
				old: li.attr("data-value2").unwrap_or_default().to_owned(),
				label: crate::station::known(&li.text().collect::<String>())?,
			}))
			.collect()
	};
	let filters: Vec<String> = ["button.data-eq", "button.data-ims"].iter()
		.filter_map(|css| {
			let css = scraper::Selector::parse(css).ok()?;
			page.select(&css).next()?.attr("aria-label").map(str::to_owned)
		})
		.collect();
	let title = scraper::Selector::parse("head > title").ok()
		.and_then(|s| page.select(&s).next().map(|t| t.text().collect::<String>()))
		.map(|t| t.trim().trim_end_matches("- FM-DX Webserver").trim().to_owned())
		// The other two name their software there, not the receiver.
		.filter(|t| kind == Kind::FmDx && !t.is_empty());
	Some(Page {
		kind,
		title,
		base: if kind == Kind::Uber { uber_base(at) } else { base_of(at) },
		tuning: Url::parse(asked).ok().and_then(|u| link_tuning(kind, &u)),
		guests_tune: has("input#commandinput:not([disabled]):not([readonly])")
			&& !has(r#".tuner-status:not([style*="display: none"])"#),
		guests_mono: has(r#".stereo-container[role="button"]:not([aria-disabled="true"]):not([disabled])"#),
		limits: limits(&page.root_element().text().collect::<String>()).filter(|_| kind == Kind::FmDx),
		widths: choices("#data-bw li[data-value]"),
		antennas: choices("#data-ant li[data-value]"),
		// They are set together, so one alone cannot be.
		filters: if filters.len() == 2 { filters } else { Vec::new() },
		want: Url::parse(asked).ok().and_then(|u| Want::of(kind, &u)),
		unread: false,
	})
}

/// `sdr://host:port`, the address SpyServers are handed around by. There is no page to read.
pub(crate) fn spy_server(address: &str) -> Option<Page> {
	let url = Url::parse(address).ok().filter(|u| u.scheme() == "sdr" && u.host_str().is_some())?;
	Some(Page { tuning: link_tuning(Kind::SpyServer, &url), ..Page::bare(Kind::SpyServer, url) })
}

/// Whether the FM-DX page at this address lets guests tune.
pub(crate) fn guests_tune(url: &Url, html: &str) -> bool {
	detect(url.as_str(), url, html).is_some_and(|p| p.kind == Kind::FmDx && p.guests_tune)
}

impl Page {
	/// One known by nothing but its address.
	fn bare(kind: Kind, base: Url) -> Page {
		Page {
			kind,
			title: None,
			base,
			tuning: None,
			guests_tune: true,
			guests_mono: false,
			limits: None,
			widths: Vec::new(),
			antennas: Vec::new(),
			filters: Vec::new(),
			want: None,
			unread: false,
		}
	}

	/// What the decoder will be given.
	pub(crate) fn hint(&self) -> &'static str {
		if self.kind == Kind::FmDx { "mp3" } else { "wav" }
	}

	/// The receiver's name, asked of it where its page does not say; its host when it has none.
	pub(crate) async fn name(&self, client: &Client) -> String {
		let asked = async {
			match self.kind {
				Kind::FmDx | Kind::SpyServer => None,
				Kind::Kiwi => {
					let status = crate::net::get_bytes(client, self.base.join("status").ok()?.as_str()).await.ok()?;
					String::from_utf8_lossy(&status).lines()
						.find_map(|l| l.strip_prefix("name="))
						.and_then(crate::station::known)
				}
				Kind::OpenWebRx => {
					let status: Value = crate::net::get_json(client, self.base.join("status.json").ok()?.as_str()).await.ok()?;
					status["receiver"]["name"].as_str().and_then(crate::station::known)
				}
				Kind::Uber => {
					let about: Value = crate::net::get_json(client, self.base.join("api/description").ok()?.as_str()).await.ok()?;
					about["receiver"]["name"].as_str().and_then(crate::station::known)
				}
			}
		};
		self.title.clone()
			.or(asked.await)
			.or_else(|| self.base.host_str().map(str::to_owned))
			.unwrap_or_else(|| self.kind.label().into())
	}

	/// The page to save in a link: where the listener went, not where a proxy sent them.
	fn link_base(&self, station_url: &str) -> String {
		Url::parse(station_url).map_or_else(|_| self.base.to_string(), |u| base_of(&u).to_string())
	}

	fn first_tuning(&self, station_url: &str) -> Option<Tuning> {
		let last = LAST.lock();
		last.get(station_url).copied()
			.or(self.tuning)
			.or_else(|| last.get(PERSONAL)
				.filter(|_| self.kind.is_personal())
				.map(|t| Tuning::new(t.hz, self.kind.like(t.mode))))
	}
}

fn failed(text: impl Into<String>) -> CoreError {
	CoreError::Http(text.into())
}

pub(crate) type Socket = WebSocketStream<reqwest::Upgraded>;

/// A WebSocket over the shared client, so certificates and redirects behave as for any stream.
async fn socket(client: &Client, base: &Url, path: &str) -> Result<Socket> {
	let url = base.join(path).map_err(|_| failed(patois::t("Unreachable")))?;
	upgrade(
		client.get(url.clone())
			.header("User-Agent", crate::net::user_agent_for(url.as_str()))
			.header("Origin", base.origin().ascii_serialization()),
	).await
}

/// Asks for a WebSocket and waits for it.
pub(crate) async fn upgrade(request: reqwest::RequestBuilder) -> Result<Socket> {
	let key = BASE64.encode(uuid::Uuid::new_v4().as_bytes());
	let request = request
		.header("Connection", "Upgrade")
		.header("Upgrade", "websocket")
		.header("Sec-WebSocket-Version", "13")
		.header("Sec-WebSocket-Key", &key)
		.send();
	let response = timeout(CONNECT, request).await
		.map_err(|_| failed(patois::t("No data")))?
		.map_err(crate::net::http_err)?;
	let accepted = response.headers().get("sec-websocket-accept")
		.is_some_and(|a| a.as_bytes() == derive_accept_key(key.as_bytes()).as_bytes());
	if response.status().as_u16() != 101 || !accepted {
		return Err(failed(format!("HTTP {}", response.status().as_u16())));
	}
	let upgraded = response.upgrade().await.map_err(crate::net::http_err)?;
	let limits = WebSocketConfig::default().max_message_size(Some(MAX_MESSAGE));
	Ok(WebSocketStream::from_raw_socket(upgraded, Role::Client, Some(limits)).await)
}

pub(crate) async fn say(socket: &mut Socket, text: impl Into<String>) -> Result<()> {
	timeout(CONNECT, socket.send(Message::text(text.into()))).await
		.ok()
		.and_then(|sent| sent.ok())
		.ok_or_else(|| failed(patois::t("No data")))
}

/// The next message; an error once the receiver closed.
pub(crate) fn message(
	read: Option<std::result::Result<Message, tokio_tungstenite::tungstenite::Error>>,
) -> Result<Message> {
	match read {
		Some(Ok(Message::Close(_))) | None => Err(failed(patois::t("No data"))),
		Some(Ok(m)) => Ok(m),
		Some(Err(_)) => Err(failed(patois::t("Unreachable"))),
	}
}

/// `tuning` with every change waiting: a held arrow key sends one tuning, not twenty.
fn changed(mut tuning: Tuning, first: Change, rx: &mut mpsc::UnboundedReceiver<Change>) -> Tuning {
	tuning.take(first);
	while let Ok(next) = rx.try_recv() {
		tuning.take(next);
	}
	tuning
}

/// The header of an endless 16-bit stereo WAV.
fn wav_header(rate: u32) -> Bytes {
	let mut h = Vec::with_capacity(44);
	h.extend(b"RIFF\xff\xff\xff\xffWAVEfmt \x10\0\0\0\x01\0\x02\0");
	h.extend(rate.to_le_bytes());
	h.extend((rate * 4).to_le_bytes());
	h.extend(b"\x04\0\x10\0data\xff\xff\xff\xff");
	h.into()
}

/// Listens until the connection or the receiver's owner ends it.
pub(crate) async fn run(
	client: Client,
	page: Page,
	station_url: String,
	tx: Sender<Bytes>,
	titles: Sender<Option<String>>,
) -> Result<()> {
	remember(&station_url, page.kind);
	match page.kind {
		Kind::FmDx => fm_dx(&client, &page, &station_url, &tx, &titles).await,
		Kind::Kiwi => kiwi(&client, &page, &station_url, &tx, &titles).await,
		Kind::OpenWebRx => open_web_rx(&client, &page, &station_url, &tx, &titles).await,
		Kind::SpyServer => spy::run(&page, &station_url, &tx, &titles).await,
		Kind::Uber => uber::run(&client, &page, &station_url, &tx, &titles).await,
	}
}

// FM-DX Webserver

async fn fm_dx(
	client: &Client,
	page: &Page,
	station_url: &str,
	tx: &Sender<Bytes>,
	titles: &Sender<Option<String>>,
) -> Result<()> {
	let mut audio = socket(client, &page.base, "audio").await?;
	// Its player's own fallback for browsers without its codecs.
	say(&mut audio, r#"{"type":"fallback","data":"mp3"}"#).await?;
	// Not tunable until its frequency is known: there is nothing to step from.
	let (low_hz, high_hz) = page.limits.unwrap_or((FM_AM_LOW, FM_HIGH));
	let (session, commands, posts) = Registered::new(station_url, State {
		low_hz,
		high_hz,
		antennas: page.antennas.iter().map(|a| a.label.clone()).collect(),
		fm_widths: page.widths.iter().filter_map(|w| w.value.parse().ok()).filter(|w| *w > 0).collect(),
		..State::new(Kind::FmDx, page.link_base(station_url))
	});
	let listen = async {
		let mut heard = Instant::now();
		loop {
			let left = STALL.saturating_sub(heard.elapsed());
			let read = timeout(left, audio.next()).await.map_err(|_| failed(patois::t("No data")))?;
			if let Message::Binary(bytes) = message(read)?
				&& !bytes.is_empty()
			{
				heard = Instant::now();
				if !send(tx, bytes).await {
					return Ok(());
				}
			}
		}
	};
	tokio::select! {
		ended = listen => ended,
		() = fm_dx_state(client, page, station_url, &session, commands, titles) => Ok(()),
		() = fm_dx_place(client, page, &session) => Ok(()),
		() = chat::follow(client, &page.base, &session, posts, None) => Ok(()),
	}
}

/// Learns the channel spacing from where the receiver is, and then waits.
async fn fm_dx_place(client: &Client, page: &Page, session: &Registered) {
	if let Ok(url) = page.base.join("static_data")
		&& let Ok(place) = crate::net::get_json::<Value>(client, url.as_str()).await
		&& number(&place["qthLongitude"]).is_some_and(|l| (-170.0..-30.0).contains(&l))
	{
		let mut state = session.0.lock();
		(state.region, state.am_channel) = (2, 10_000);
	}
	std::future::pending().await
}

/// Whether nobody else is on this FM-DX receiver. Asked before its `text` opens, for that counts us
/// too, though not at once. Our own other connections, such as the one being left, do not count.
async fn alone(client: &Client, api: &Url, station_url: &str, session: &Registered) -> bool {
	let Ok(now) = crate::net::get_json::<Value>(client, api.as_str()).await else {
		return false;
	};
	let page = |url: &str| Url::parse(url).ok().map(|u| base_of(&u));
	let here = page(station_url);
	let ours = SESSIONS.lock().iter()
		.filter(|s| !Arc::ptr_eq(&s.state, &session.0) && page(&s.station_url) == here)
		.count();
	number(&now["users"]).is_some_and(|n| n as usize <= ours)
}

/// The next thing an FM-DX receiver says about itself, if it is text.
async fn fm_dx_said(control: &mut Option<Socket>) -> Result<Option<Value>> {
	let Some(socket) = control else {
		return std::future::pending().await;
	};
	Ok(match message(socket.next().await)? {
		Message::Text(text) => serde_json::from_str(&text).ok(),
		_ => None,
	})
}

/// Follows the receiver's frequency and RDS, and tunes it. Others can tune it at any moment.
///
/// `text` stays open as long as we listen, as its own page does. The server counts listeners by it:
/// with none left it goes back to its owner's frequency after ten seconds, or turns the tuner off.
async fn fm_dx_state(
	client: &Client,
	page: &Page,
	station_url: &str,
	session: &Registered,
	mut commands: mpsc::UnboundedReceiver<Change>,
	titles: &Sender<Option<String>>,
) {
	let Ok(api) = page.base.join("api") else {
		return std::future::pending().await;
	};
	// Saved on a frequency. It moves the radio for everybody on it, so only with nobody there.
	let mut saved = page.first_tuning(station_url).map(|t| t.hz)
		.filter(|hz| page.guests_tune && session.0.lock().covers(*hz));
	if saved.is_some() && !alone(client, &api, station_url, session).await {
		saved = None;
	}
	let mut control = socket(client, &page.base, "text").await.ok();
	let mut latest = None;
	let mut due = tokio::time::Instant::now();
	// What was asked for last, and how many more answers may still show the old state.
	let mut asked: Option<(Option<u64>, Option<bool>, u32)> = None;
	if let (Some(hz), Some(socket)) = (saved, &mut control)
		&& say(socket, format!("T{}", hz / 1000)).await.is_ok()
	{
		asked = Some((Some(hz), None, FM_CONFIRMS));
		due += FM_CONFIRM;
	}
	let (mut before, mut said) = ((0, String::new()), (0, String::new()));
	loop {
		tokio::select! {
			Some(first) = commands.recv() => {
				sleep(FM_GATHER).await;
				let (mut tune, mut mono) = (None, None);
				let (mut width, mut antenna) = (None, None);
				let mut filters: Vec<bool> = session.0.lock().filters.iter().map(|(_, on)| *on).collect();
				let before_filters = filters.clone();
				let mut next = Some(first);
				while let Some(change) = next {
					match change {
						Change::Tune { hz, .. } => tune = Some(hz),
						Change::Mono(on) => mono = Some(on),
						Change::Width(hz) => {
							let wanted = hz.unwrap_or(0).to_string();
							width = page.widths.iter().find(|w| w.value == wanted);
						}
						Change::Antenna(at) => antenna = page.antennas.get(at),
						Change::Filter(at, on) => if let Some(filter) = filters.get_mut(at) {
							*filter = on;
						},
						_ => {}
					}
					next = commands.try_recv().ok();
				}
				let sent = async {
					// Closed by its owner, or never let in: only a wish to tune connects again.
					let socket = match &mut control {
						Some(open) => open,
						none => none.insert(socket(client, &page.base, "text").await?),
					};
					if let Some(hz) = tune {
						say(socket, format!("T{}", hz / 1000)).await?;
					}
					if let Some(on) = mono {
						say(socket, if on { "B1" } else { "B0" }).await?;
					}
					if let Some(width) = width {
						// Both, as its page does: tuners know one or the other.
						say(socket, format!("F{}", width.old)).await?;
						say(socket, format!("W{}", width.value)).await?;
					}
					if let Some(antenna) = antenna {
						say(socket, format!("Z{}", antenna.value)).await?;
					}
					if filters != before_filters {
						let bits: String = filters.iter().map(|on| if *on { '1' } else { '0' }).collect();
						say(socket, format!("G{bits}")).await?;
					}
					Ok::<_, CoreError>(())
				};
				let lost = sent.await.is_err();
				if lost {
					control = None;
				}
				// A lost connection comes back here, not to where it was saved.
				if let Some(hz) = tune.filter(|_| page.tuning.is_some()) {
					LAST.lock().insert(station_url.to_owned(), Tuning::new(hz, None));
				}
				asked = (!lost).then_some((tune, mono, FM_CONFIRMS));
				let mut state = session.0.lock();
				(state.refused, state.waiting) = (lost, !lost);
				latest = None;
				due = tokio::time::Instant::now() + FM_CONFIRM;
				continue;
			}
			said = fm_dx_said(&mut control) => {
				match said {
					Ok(Some(now)) if !now["freq"].is_null() => {
						// The first answer after tuning still has the old station's signal, and RDS
						// comes later: a seek needs what follows.
						let mut state = session.0.lock();
						if asked.is_none() && fm_dx_hz(&now) == Some(state.hz) {
							state.hear(&now);
						}
						drop(state);
						latest = Some(now);
					}
					Ok(_) => {}
					Err(_) => control = None,
				}
				continue;
			}
			() = tokio::time::sleep_until(due) => {}
		}
		due = tokio::time::Instant::now() + if asked.is_some() { FM_CONFIRM } else { FM_POLL };
		let now = match latest.take() {
			Some(now) => now,
			// It speaks only when something changes.
			None => match crate::net::get_json::<Value>(client, api.as_str()).await {
				Ok(now) => now,
				Err(_) => continue,
			},
		};
		let Some(hz) = fm_dx_hz(&now) else {
			continue;
		};
		let (title, frequency) = {
			let mut state = session.0.lock();
			state.hz = hz;
			state.hear(&now);
			let is = |value: &Value, name: &str| number(value).is_some_and(|v| v.to_string() == name);
			state.antenna = page.antennas.iter().position(|a| is(&now["ant"], &a.value));
			state.width = page.widths.iter()
				.find(|w| is(&now["bw"], &w.value) || is(&now["bw"], &w.old))
				.and_then(|w| w.value.parse().ok())
				.filter(|w| *w > 0);
			state.filters = page.filters.iter().zip(["eq", "ims"])
				.map(|(name, key)| Some((name.clone(), flag(&now[key])?)))
				.collect::<Option<_>>()
				.unwrap_or_default();
			state.others = number(&now["users"]).map(|n| (n as u32).saturating_sub(control.is_some().into()));
			state.tunable = page.guests_tune;
			state.mono = forced_mono(&now).filter(|_| page.guests_tune && page.guests_mono);
			asked = asked.and_then(|(want, mono, left)| {
				let waiting = want.is_some_and(|w| w != hz) || mono.is_some_and(|m| state.mono != Some(m));
				state.refused = waiting && left == 0;
				(waiting && left > 0).then(|| (want, mono, left - 1))
			});
			state.waiting = asked.is_some();
			let frequency = state.describe();
			let title = rds_text(&now).unwrap_or_else(|| match &state.station {
				Some(name) => format!("{frequency}, {name}"),
				None => frequency.clone(),
			});
			(title, frequency)
		};
		let now_on = (hz, title);
		if let Some(title) = fm_dx_title(&before, &said, &now_on, frequency) {
			said = (hz, title.clone());
			let _ = titles.send(Some(title));
		}
		before = now_on;
	}
}

/// What to call the station now, `None` while the last thing said stands. Each is a frequency
/// with its title. Twice the same before it is said: weak RDS arrives in pieces, and some stations
/// scroll words through their name. Until such a text settles the new frequency stands in, or the
/// one tuned away from would stay.
fn fm_dx_title(before: &(u64, String), said: &(u64, String), now: &(u64, String), frequency: String) -> Option<String> {
	if now == before {
		(now != said).then(|| now.1.clone())
	} else {
		(now.0 == before.0 && now.0 != said.0).then_some(frequency)
	}
}

fn fm_dx_hz(now: &Value) -> Option<u64> {
	hz_of(&number(&now["freq"])?.to_string(), 1_000_000)
}

impl State {
	/// The station an FM-DX receiver is hearing.
	fn hear(&mut self, now: &Value) {
		self.signal = number(&now["sig"]).map(|s| s.round() as i32);
		self.station = sender(now);
		self.pi = rds(now, "pi").filter(|pi| pi != "?");
		self.distance = self.pi.is_some().then(|| number(&now["txInfo"]["dist"])).flatten().map(|km| km.round() as u32);
		self.stereo = flag(&now["st"]);
	}
}

/// A JSON number, or one in a string.
fn number(value: &Value) -> Option<f64> {
	value.as_f64().or_else(|| value.as_str()?.trim().parse().ok())
}

/// Whether the receiver is held to mono.
fn forced_mono(state: &Value) -> Option<bool> {
	flag(&state["stForced"])
}

/// `true`, `1` or `"1"`, by version.
fn flag(value: &Value) -> Option<bool> {
	value.as_bool().or_else(|| match number(value)? {
		0.0 => Some(false),
		1.0 => Some(true),
		_ => None,
	})
}

fn rds(state: &Value, key: &str) -> Option<String> {
	let text: String = state[key].as_str()?.chars().filter(|c| !c.is_control()).collect();
	crate::station::known(&text)
}

/// The station: as the receiver looked it up from its RDS code, which arrives whole, or the name in
/// its RDS, which on a weak signal has wrong letters.
fn sender(state: &Value) -> Option<String> {
	let found = state["pi"].as_str().is_some_and(|pi| pi != "?").then_some(&state["txInfo"]);
	match found.and_then(|tx| Some((rds(tx, "tx")?, rds(tx, "city")))) {
		Some((name, Some(city))) if !name.contains(&city) => Some(format!("{name}, {city}")),
		Some((name, _)) => Some(name),
		None => rds(state, "ps"),
	}
}

/// RadioText: two buffers and a flag naming the current one.
fn rds_text(state: &Value) -> Option<String> {
	let current = if number(&state["rt_flag"]) == Some(1.0) { "rt1" } else { "rt0" };
	rds(state, current).or_else(|| rds(state, "rt"))
}

// KiwiSDR

#[derive(Debug, PartialEq)]
struct KiwiStatus {
	low_hz: u64,
	high_hz: u64,
	/// Hz between the dial and what the receiver is told, behind a converter.
	offset: i64,
}

/// The receiver's `/status`: closed, full, or ready.
fn kiwi_status(text: &str) -> Result<KiwiStatus> {
	let field = |key: &str| {
		text.lines().find_map(|l| l.split_once('=').filter(|(k, _)| *k == key)).map(|(_, v)| v.trim())
	};
	let count = |key: &str| field(key).and_then(|v| v.parse::<u32>().ok());
	if field("status") != Some("active") || field("offline") != Some("no") {
		return Err(failed(patois::t("Receiver offline")));
	}
	// The owner's number of slots for programs other than its web page.
	if count("ext_api").unwrap_or(0) == 0 {
		return Err(failed(patois::t("Receiver open only on its website")));
	}
	if let (Some(users), Some(max)) = (count("users"), count("users_max"))
		&& users >= max
	{
		return Err(failed(patois::t("Receiver full")));
	}
	let band = field("bands").and_then(|b| b.split_once('-'))
		.and_then(|(low, high)| Some((low.parse::<u64>().ok()?, high.parse::<u64>().ok()?)))
		.filter(|(low, high)| low < high)
		.ok_or_else(|| failed(patois::t("Bad reply")))?;
	let offset = field("freq_offset").and_then(|o| o.parse::<f64>().ok()).unwrap_or(0.0);
	Ok(KiwiStatus {
		low_hz: band.0.max(1000),
		high_hz: band.1,
		offset: (offset * 1000.0) as i64,
	})
}

fn kiwi_tune(to: Tuning, offset: i64) -> String {
	let mode = to.mode.unwrap_or(&KIWI_MODES[0]);
	let khz = (to.hz as i64 - offset) as f64 / 1000.0;
	let (low, high) = to.cut(mode, Kind::Kiwi.limit(mode));
	format!("SET mod={} low_cut={low} high_cut={high} freq={khz:.3}", mode.id)
}

/// One `SND` message as little-endian stereo, and its signal in dBm. One channel becomes two, so
/// a change to a stereo mode does not restart the decoder.
fn kiwi_sound(message: &[u8]) -> Option<(Vec<u8>, i32)> {
	const STEREO: u8 = 0x08;
	const COMPRESSED: u8 = 0x10;
	const LITTLE_ENDIAN: u8 = 0x80;
	let flags = *message.get(3)?;
	if !message.starts_with(b"SND") || flags & COMPRESSED != 0 {
		return None;
	}
	// Flags, sequence, signal; stereo adds a GPS time.
	let header = if flags & STEREO != 0 { 20 } else { 10 };
	let samples = message.get(header..).filter(|s| !s.is_empty())?;
	let signal = f64::from(u16::from_be_bytes([message[8], message[9]])) / 10.0 - 127.0;
	let copies = if flags & STEREO != 0 { 1 } else { 2 };
	let mut out = Vec::with_capacity(samples.len() * copies);
	for s in samples.as_chunks::<2>().0 {
		let s = if flags & LITTLE_ENDIAN != 0 { [s[0], s[1]] } else { [s[1], s[0]] };
		for _ in 0..copies {
			out.extend(s);
		}
	}
	Some((out, signal.round() as i32))
}

/// The receiver's `/status`, and where it answers: a proxy can send us on to it.
async fn kiwi_ask(client: &Client, base: &Url) -> Result<(String, Url)> {
	let status = kiwi_direct(base).join("status").map_err(|_| failed(patois::t("Unreachable")))?;
	let response = client.get(status.clone())
		.header("User-Agent", crate::net::user_agent_for(status.as_str()))
		// It hangs up after each answer without saying so; the audio must not go out on that line.
		.header("Connection", "close")
		.timeout(CONNECT)
		.send().await
		.and_then(reqwest::Response::error_for_status)
		.map_err(|e| if e.is_connect() && !e.is_timeout() && kiwi_proxied(base) {
			failed(patois::t("kiwisdr.com refuses connections for now, try again in a few minutes"))
		} else {
			crate::net::http_err(e)
		})?;
	let at = response.url().join("./").map_err(|_| failed(patois::t("Unreachable")))?;
	let text = response.text().await.map_err(crate::net::http_err)?;
	if !text.lines().any(|l| l.starts_with("status=")) {
		return Err(failed(patois::t("Bad reply")));
	}
	Ok((text, at))
}

async fn kiwi(
	client: &Client,
	page: &Page,
	station_url: &str,
	tx: &Sender<Bytes>,
	titles: &Sender<Option<String>>,
) -> Result<()> {
	let (status, base) = match kiwi_ask(client, &page.base).await {
		Ok(said) => said,
		Err(e) => {
			let page = moved(client, page, station_url).await.ok_or(e)?;
			kiwi_ask(client, &page.base).await?
		}
	};
	let status = kiwi_status(&status)?;
	let mut tuning = page.first_tuning(station_url)
		.filter(|t| (status.low_hz..=status.high_hz).contains(&t.hz))
		.unwrap_or_else(|| Tuning::new(
			KIWI_START_HZ.clamp(status.low_hz, status.high_hz),
			Some(&KIWI_MODES[0]),
		));
	let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis());
	let mut ws = socket(client, &base, &format!("{now}/SND")).await?;
	say(&mut ws, "SET auth t=kiwi p=#").await?;
	say(&mut ws, format!("SET ident_user={}", chat::kiwi_name())).await?;
	say(&mut ws, "SET compression=0").await?;
	let (session, mut commands, _) = Registered::new(station_url, State {
		hz: tuning.hz,
		mode: tuning.mode,
		low_hz: status.low_hz,
		high_hz: status.high_hz,
		tunable: true,
		..State::new(Kind::Kiwi, page.link_base(station_url))
	});
	let mut keepalive = tokio::time::interval(KIWI_KEEPALIVE);
	let mut heard = Instant::now();
	let (mut let_in, mut rate, mut playing) = (false, None, false);
	loop {
		tokio::select! {
			read = ws.next() => {
				let bytes = match message(read)? {
					Message::Binary(b) => b,
					Message::Text(t) => t.into(),
					_ => continue,
				};
				if let Some(text) = bytes.strip_prefix(b"MSG ") {
					for (key, value) in String::from_utf8_lossy(text).split(' ').filter_map(|f| f.split_once('=')) {
						match key {
							"badp" if value == "0" => let_in = true,
							"badp" => return Err(failed(patois::t("Receiver needs a password"))),
							"too_busy" => return Err(failed(patois::t("Receiver full"))),
							"down" | "redirect" | "inactivity_timeout" | "kiwi_tlimit" => return Err(failed(over())),
							"audio_rate" => rate = value.parse::<u32>().ok().filter(|r| (8000..=48_000).contains(r)),
							"load_cfg" => if let Some(config) = kiwi_config(value) {
								let mut state = session.0.lock();
								state.am_channel = am_channel(&config).unwrap_or(state.am_channel);
								// Counted from 0; 3 is "any".
								state.region = config["init"]["ITU_region"].as_u64().filter(|r| *r < 3).map_or(0, |r| r + 1);
							},
							"load_dxcfg" => if let Some(config) = kiwi_config(value) {
								session.0.lock().plan = Arc::new(band_plan(&config));
							},
							_ => {}
						}
					}
					if let (true, false, Some(rate)) = (let_in, playing, rate) {
						say(&mut ws, format!("SET AR OK in={rate} out=48000")).await?;
						say(&mut ws, "SET agc=1 hang=0 thresh=-100 slope=6 decay=1000 manGain=50").await?;
						let _ = titles.send(Some(session.tuned(station_url, tuning)));
						say(&mut ws, kiwi_tune(tuning, status.offset)).await?;
						playing = true;
						if !send(tx, wav_header(rate)).await {
							return Ok(());
						}
					}
				} else if playing && let Some((sound, signal)) = kiwi_sound(&bytes) {
					heard = Instant::now();
					session.0.lock().signal = Some(signal);
					if !send(tx, sound.into()).await {
						return Ok(());
					}
				}
			}
			Some(first) = commands.recv() => {
				tuning = changed(tuning, first, &mut commands);
				// Before it plays, the first tuning takes it along.
				if playing {
					let _ = titles.send(Some(session.tuned(station_url, tuning)));
					say(&mut ws, kiwi_tune(tuning, status.offset)).await?;
				}
			}
			_ = keepalive.tick() => {
				if heard.elapsed() > STALL {
					return Err(failed(patois::t("No data")));
				}
				if playing {
					say(&mut ws, "SET keepalive").await?;
				}
			}
		}
	}
}

/// A settings message: percent-encoded JSON.
fn kiwi_config(text: &str) -> Option<Value> {
	serde_json::from_str(&percent_encoding::percent_decode_str(text).decode_utf8().ok()?).ok()
}

/// The band plan the receiver's owner keeps, in kHz there.
fn band_plan(config: &Value) -> Vec<PlanBand> {
	config["bands"].as_array().into_iter().flatten()
		.filter_map(|row| {
			let hz = |key: &str| number(&row[key]).filter(|v| (0.0..=30_000.0).contains(v)).map(|v| (v * 1000.0).round() as u64);
			Some(PlanBand {
				low: hz("min")?,
				high: hz("max")?,
				region: row["itu"].as_u64().filter(|r| *r <= 3)?,
				step: hz("chan").filter(|s| (1..=100_000).contains(s))?,
			})
		})
		.collect()
}

/// Medium wave spacing from the receiver's settings: 9 kHz, or 10 in the Americas.
fn am_channel(config: &Value) -> Option<u64> {
	match config["init"]["AM_BCB_chan"].as_u64()? {
		0 => Some(9000),
		1 => Some(10_000),
		_ => None,
	}
}

// OpenWebRX

/// IMA ADPCM with a `SYNC` marker and fresh state every 1001 bytes of each channel. Two channels
/// take turns byte by byte.
struct Adpcm {
	marker: usize,
	state: Vec<u8>,
	left: usize,
	tracks: Vec<Track>,
	/// The first channel's samples, waiting for the second's.
	first: [i16; 2],
}

#[derive(Clone, Default)]
struct Track {
	index: i32,
	sample: i32,
}

const ADPCM_STEPS: [i32; 89] = [
	7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66, 73,
	80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449, 494,
	544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272, 2499,
	2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630, 9493, 10442,
	11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794, 32767,
];

impl Adpcm {
	const RUN: usize = 1001;

	fn new(channels: usize) -> Adpcm {
		Adpcm { marker: 0, state: Vec::new(), left: 0, tracks: vec![Track::default(); channels], first: [0; 2] }
	}

	fn decode(&mut self, bytes: &[u8]) -> Vec<i16> {
		let channels = self.tracks.len();
		let mut out = Vec::with_capacity(bytes.len() * 2);
		for &b in bytes {
			if self.left > 0 {
				let at = (Self::RUN * channels - self.left) % channels;
				let track = &mut self.tracks[at];
				let two = [track.nibble(b & 15), track.nibble(b >> 4)];
				if channels == 1 {
					out.extend(two);
				} else if at == 0 {
					self.first = two;
				} else {
					out.extend([self.first[0], two[0], self.first[1], two[1]]);
				}
				self.left -= 1;
			} else if self.marker == 4 {
				self.state.push(b);
				if self.state.len() == 4 * channels {
					for (track, s) in self.tracks.iter_mut().zip(self.state.as_chunks::<4>().0) {
						track.index = i32::from(i16::from_le_bytes([s[0], s[1]])).clamp(0, 88);
						track.sample = i32::from(i16::from_le_bytes([s[2], s[3]]));
					}
					self.state.clear();
					(self.marker, self.left) = (0, Self::RUN * channels);
				}
			} else if b == b"SYNC"[self.marker] {
				self.marker += 1;
			} else {
				self.marker = usize::from(b == b'S');
			}
		}
		out
	}
}

impl Track {
	fn nibble(&mut self, code: u8) -> i16 {
		let step = ADPCM_STEPS[self.index as usize];
		let mut delta = step >> 3;
		for (bit, part) in [(4, step), (2, step >> 1), (1, step >> 2)] {
			if code & bit != 0 {
				delta += part;
			}
		}
		if code & 8 != 0 {
			delta = -delta;
		}
		self.sample = (self.sample + delta).clamp(i16::MIN.into(), i16::MAX.into());
		let change = [-1, -1, -1, -1, 2, 4, 6, 8][usize::from(code & 7)];
		self.index = (self.index + change).clamp(0, 88);
		self.sample as i16
	}
}

/// What an OpenWebRX server said about the band it is on.
#[derive(Default, Debug, PartialEq)]
struct WebRxBand {
	center: u64,
	span: u64,
	start_offset: i64,
	start_mode: Option<&'static Mode>,
	adpcm: Option<bool>,
	sdr: String,
	profile: String,
}

impl WebRxBand {
	/// Takes in a `config` message, which can hold only what changed. True when the band moved, or
	/// the server put the listener on a radio anew.
	fn update(&mut self, config: &Value) -> bool {
		let before = (self.center, self.span);
		let placed = config["sdr_id"].is_string() || config["profile_id"].is_string();
		if let Some(v) = config["sdr_id"].as_str() {
			v.clone_into(&mut self.sdr);
		}
		if let Some(v) = config["profile_id"].as_str() {
			v.clone_into(&mut self.profile);
		}
		if let Some(v) = config["center_freq"].as_u64() {
			self.center = v;
		}
		if let Some(v) = config["samp_rate"].as_u64() {
			self.span = v;
		}
		if let Some(v) = config["start_offset_freq"].as_i64() {
			self.start_offset = v;
		}
		if let Some(v) = config["start_mod"].as_str() {
			self.start_mode = Kind::OpenWebRx.mode(v);
		}
		if let Some(v) = config["audio_compression"].as_str() {
			self.adpcm = Some(v == "adpcm");
		}
		placed || before != (self.center, self.span)
	}

	/// Its name in the list of bands.
	fn id(&self) -> String {
		format!("{}|{}", self.sdr, self.profile)
	}

	fn covers(&self, hz: u64) -> bool {
		(self.low()..=self.high()).contains(&hz)
	}

	fn known(&self) -> bool {
		self.center > 0 && self.span > 0 && self.adpcm.is_some()
	}

	fn low(&self) -> u64 {
		self.center.saturating_sub(self.span / 2)
	}

	fn high(&self) -> u64 {
		self.center + self.span / 2
	}

	fn start(&self) -> Tuning {
		Tuning::new(
			self.center.saturating_add_signed(self.start_offset),
			self.start_mode.or(Some(&WEBRX_MODES[0])),
		)
	}

	/// The tuning as close to `to` as the band allows, filter included, and its command.
	fn tune(&self, mut to: Tuning) -> (Tuning, String) {
		let half = (self.span / 2) as i64;
		let mut mode = to.mode.unwrap_or(&WEBRX_MODES[0]);
		if mode.high - mode.low > 2 * half {
			(mode, to.width) = (&WEBRX_MODES[4], None);
		}
		let (low, high) = to.cut(mode, Kind::OpenWebRx.limit(mode).min(half));
		let offset = (to.hz as i64 - self.center as i64).min(half - high).max(-half - low);
		let edge = |hz: i64| if mode.whole() { Value::Null } else { hz.into() };
		let command = json!({"type": "dspcontrol", "params": {
			"mod": mode.id,
			"offset_freq": offset,
			"low_cut": edge(low),
			"high_cut": edge(high),
			"squelch_level": to.squelch.unwrap_or(-150),
			"secondary_mod": to.decoder.map_or(Value::Bool(false), |d| d.id.into()),
			"secondary_offset_freq": to.tone,
		}});
		(to.hz, to.mode) = (self.center.saturating_add_signed(offset), Some(mode));
		(to, command.to_string())
	}
}

/// The song or text, and the station, of an OpenWebRX `metadata` message about FM.
fn web_rds(said: &Value) -> (Option<String>, Option<String>) {
	let tag = |name: &str| {
		said["radiotext_plus"]["tags"].as_array().into_iter().flatten()
			.find(|t| t["content-type"] == name)
			.and_then(|t| rds(t, "data"))
	};
	let song = match (tag("item.artist"), tag("item.title")) {
		(Some(artist), Some(title)) => Some(format!("{artist} - {title}")),
		_ => None,
	};
	(song.or_else(|| rds(said, "radiotext")), tag("stationname.long").or_else(|| rds(said, "ps")).or_else(|| rds(said, "callsign")))
}

/// What a DAB multiplex carries: number and name, by name.
fn web_programmes(said: &Value) -> Option<Vec<(u64, String)>> {
	let mut list: Vec<(u64, String)> = said["programmes"].as_object()?.iter()
		.filter_map(|(id, name)| Some((id.parse().ok()?, crate::station::known(name.as_str()?)?)))
		.collect();
	list.sort_by_cached_key(|(_, name)| name.to_lowercase());
	Some(list)
}

fn programme(id: u64) -> String {
	json!({"type": "dspcontrol", "params": {"audio_service_id": id}}).to_string()
}

async fn open_web_rx(
	client: &Client,
	page: &Page,
	station_url: &str,
	tx: &Sender<Bytes>,
	titles: &Sender<Option<String>>,
) -> Result<()> {
	let mut page = page.clone();
	let mut ws = match socket(client, &page.base, "ws/").await {
		Ok(ws) => ws,
		Err(e) => {
			page = moved(client, &page, station_url).await.ok_or(e)?;
			socket(client, &page.base, "ws/").await?
		}
	};
	let mut rest = BandRest { last: Instant::now(), sum: 0.0 };
	say(&mut ws, "SERVER DE CLIENT client=BlindRadio type=receiver").await?;
	say(&mut ws, json!({"type": "connectionproperties", "params": {
		"output_rate": WEBRX_RATE / 2,
		"hd_output_rate": WEBRX_RATE,
	}}).to_string()).await?;
	let mut band = WebRxBand::default();
	let (session, mut commands, mut posts) = Registered::new(
		station_url,
		State::new(Kind::OpenWebRx, page.link_base(station_url)),
	);
	let mut tuning = band.start();
	let (mut normal, mut hd, mut stereo) = (Adpcm::new(1), Adpcm::new(1), Adpcm::new(2));
	let mut check = tokio::time::interval(KIWI_KEEPALIVE);
	let mut heard = Instant::now();
	let mut playing = false;
	let mut last = 0i16;
	let mut title = String::new();
	// The bands' frequencies are only on its status page.
	let status = page.base.join("status.json").map(String::from).unwrap_or_default();
	let ranges = async {
		web_bands(&crate::net::get_json::<Value>(client, &status).await.unwrap_or_default())
	};
	tokio::pin!(ranges);
	let mut known: Option<HashMap<String, (u64, u64)>> = None;
	// The frequency this address was opened for. Its band can be another than the radio is on.
	let mut wanted = page.first_tuning(station_url);
	let mut arrived = wanted.is_none() && page.want.is_none();
	let mut next_band: Option<(usize, tokio::time::Instant)> = None;
	let mut programmes: Vec<(u64, String)> = Vec::new();
	loop {
		let due = next_band.map_or_else(tokio::time::Instant::now, |(_, at)| at);
		tokio::select! {
			read = ws.next() => match message(read)? {
				Message::Text(text) => {
					let Ok(said) = serde_json::from_str::<Value>(&text) else {
						continue;
					};
					let value = &said["value"];
					// Only OpenWebRX+ has it, where its owner wants it.
					if said["type"] == "config" && let Some(on) = value["allow_chat"].as_bool() {
						let has = session.0.lock().chat.is_some();
						if on && !has {
							session.chat_open();
						} else if !on {
							session.0.lock().chat = None;
						}
					}
					match said["type"].as_str() {
						Some("chat_message") => session.chat_web_rx(&said),
						// The decoder could not run; the sound goes on.
						Some("demodulator_error") if tuning.decoder.is_some() => {
							tuning.take(Change::Decoder(None));
							let (_, command) = band.tune(tuning);
							say(&mut ws, command).await?;
							session.tuned(station_url, tuning);
							session.0.lock().refused = true;
						}
						Some("modes") => {
							let list = || value.as_array().into_iter().flatten();
							let mut state = session.0.lock();
							state.decoders = list().filter_map(Decoder::read).collect();
							state.modes = WEBRX_MODES.iter().enumerate()
								.filter(|(i, mode)| *i < 6 || list().any(|m| m["modulation"] == mode.id))
								.map(|(_, mode)| mode)
								.collect();
						}
						Some("profiles") => {
							let mut state = session.0.lock();
							state.bands = value.as_array().into_iter().flatten()
								.filter_map(|p| {
									let name = p["name"].as_str()?;
									Some(Band {
										id: p["id"].as_str()?.to_owned(),
										name: crate::sources::plain(name),
										range: known.as_ref().and_then(|k| k.get(name).copied()),
									})
								})
								.collect();
							state.band = state.bands.iter().position(|b| b.id == band.id());
						}
						Some("clients") => session.0.lock().others = number(value).map(|n| (n as u32).saturating_sub(1)),
						// A band its owner keeps for a password.
						Some("log_message") if value.as_str().is_some_and(|v| v.contains("locked")) => {
							session.0.lock().refused = true;
						}
						// Text. Tables from other decoders come under this name too.
						Some("secondary_demod") => if let Some(text) = value.as_str().filter(|_| tuning.decoder.is_some()) {
							session.0.lock().read(text);
						},
						Some("metadata") if value["mode"] == "RDS" && tuning.mode.is_some_and(Mode::is_wide_fm) => {
							let (text, station) = web_rds(value);
							let mut state = session.0.lock();
							state.pi = rds(value, "pi");
							state.station = station;
							let now = text.unwrap_or_else(|| match &state.station {
								Some(name) => format!("{}, {name}", state.describe()),
								None => state.describe(),
							});
							if now != title {
								title.clone_from(&now);
								let _ = titles.send(Some(now));
							}
						}
						Some("metadata") if value["mode"] == "DAB" => if let Some(list) = web_programmes(value)
							&& list != programmes
						{
							// The list grows while it is read: what is on stays on.
							let on = session.0.lock().programme.and_then(|at| programmes.get(at)).map(|p| p.0);
							let at = on.and_then(|id| list.iter().position(|p| p.0 == id)).or((!list.is_empty()).then_some(0));
							programmes = list;
							{
								let mut state = session.0.lock();
								state.programmes = programmes.iter().map(|p| p.1.clone()).collect();
								state.programme = at;
							}
							if let Some((id, name)) = at.and_then(|at| programmes.get(at)).filter(|p| on != Some(p.0)) {
								say(&mut ws, programme(*id)).await?;
								let _ = titles.send(Some(name.clone()));
							}
						},
						Some("backoff") if said["reason"].as_str().is_some_and(|r| r.contains("clients")) => {
							return Err(failed(patois::t("Receiver full")));
						}
						Some("backoff" | "sdr_error" | "demodulator_error") => {
							return Err(failed(patois::t("Receiver unavailable")));
						}
						Some("smeter") => {
							let level = number(value).filter(|l| *l > 0.0);
							session.0.lock().signal = level.map(|l| (10.0 * l.log10()).round() as i32);
						}
						Some("config") => {
							let moved = band.update(value);
							if !band.known() || (playing && !moved) {
								continue;
							}
							// Its owner or a listener moved it to another band: follow to where that starts.
							let to = page.first_tuning(station_url).filter(|t| band.covers(t.hz))
								.or_else(|| wanted.filter(|t| band.covers(t.hz)))
								.unwrap_or_else(|| {
									let start = band.start();
									let name = session.0.lock().bands.iter().find(|b| b.id == band.id()).map(|b| b.name.clone());
									match page.want.filter(|w| w.fits(&name.unwrap_or_default(), (band.low(), band.high()))) {
										Some(want) => want.suited(start),
										None => start,
									}
								});
							let command;
							(tuning, command) = band.tune(to);
							programmes.clear();
							{
								let mut state = session.0.lock();
								(state.low_hz, state.high_hz, state.tunable) = (band.low(), band.high(), true);
								state.band = state.bands.iter().position(|b| b.id == band.id());
								(state.programmes, state.programme) = (Vec::new(), None);
							}
							say(&mut ws, command).await?;
							// Another radio starts silent.
							say(&mut ws, r#"{"type":"dspcontrol","action":"start"}"#).await?;
							if !playing {
								playing = true;
								if !send(tx, wav_header(WEBRX_RATE)).await {
									return Ok(());
								}
							}
							title = session.tuned(station_url, tuning);
							let _ = titles.send(Some(title.clone()));
						}
						_ => {}
					}
				}
				Message::Binary(bytes) if playing => {
					let Some((kind, body)) = bytes.split_first() else {
						continue;
					};
					let codec = match kind {
						2 => &mut normal,
						4 => &mut hd,
						6 => &mut stereo,
						_ => continue,
					};
					let samples = if band.adpcm == Some(true) {
						codec.decode(body)
					} else {
						body.as_chunks::<2>().0.iter().map(|s| i16::from_le_bytes(*s)).collect()
					};
					heard = Instant::now();
					let mut sound = Vec::with_capacity(samples.len() * 8);
					let mut both = |s: i16| for _ in 0..2 {
						sound.extend(s.to_le_bytes());
					};
					match kind {
						6 => sound.extend(samples.iter().flat_map(|s| s.to_le_bytes())),
						4 => samples.into_iter().for_each(both),
						_ => for s in samples {
							both(i16::midpoint(last, s));
							both(s);
							last = s;
						},
					}
					if !sound.is_empty() && !send(tx, sound.into()).await {
						return Ok(());
					}
				}
				_ => {}
			},
			read = &mut ranges, if known.is_none() => {
				let read: HashMap<_, _> = read.into_iter().collect();
				let mut state = session.0.lock();
				for band in &mut state.bands {
					band.range = read.iter().find(|(name, _)| crate::sources::plain(name) == band.name).map(|(_, r)| *r);
				}
				known = Some(read);
			}
			() = tokio::time::sleep_until(due), if next_band.is_some() => {
				let id = next_band.take().and_then(|(at, _)| session.0.lock().bands.get(at).map(|b| b.id.clone()));
				if let Some(id) = id {
					rest.changed(Instant::now());
					heard = Instant::now();
					say(&mut ws, json!({"type": "selectprofile", "params": {"profile": id}}).to_string()).await?;
				}
			}
			Some(post) = posts.recv() => say(&mut ws, post.web_rx()).await?,
			Some(first) = commands.recv() => {
				let mut next = Some(first);
				let mut retune = false;
				while let Some(change) = next {
					match change {
						Change::Band(at) => {
							(wanted, arrived) = (None, true);
							next_band = Some((at, tokio::time::Instant::now() + rest.wait(Instant::now())));
							session.0.lock().refused = false;
						}
						Change::Programme(at) => if let Some((id, name)) = programmes.get(at) {
							say(&mut ws, programme(*id)).await?;
							session.0.lock().programme = Some(at);
							let _ = titles.send(Some(name.clone()));
						},
						change => {
							tuning.take(change);
							retune = true;
						}
					}
					next = commands.try_recv().ok();
				}
				if retune {
					let command;
					(tuning, command) = band.tune(tuning);
					title = session.tuned(station_url, tuning);
					say(&mut ws, command).await?;
					let _ = titles.send(Some(title.clone()));
				}
			}
			_ = check.tick() => {
				session.chat_check();
				if heard.elapsed() > STALL {
					return Err(failed(patois::t("No data")));
				}
			}
		}
		if arrived || !playing {
			continue;
		}
		// Opened for something on another band. Going there moves everyone on that radio, so only
		// a listener who is alone goes by itself; anyone else chooses in Tune Receiver.
		let state = session.0.lock();
		let fits = |name: &str, range: (u64, u64)| match wanted {
			Some(to) => (range.0..=range.1).contains(&to.hz),
			None => page.want.is_some_and(|w| w.fits(name, range)),
		};
		let here = state.band.map_or("", |at| state.bands[at].name.as_str());
		if fits(here, (band.low(), band.high())) || state.others.is_some_and(|n| n > 0) {
			arrived = true;
		} else if known.is_some() && state.others.is_some() && !state.bands.is_empty() {
			arrived = true;
			next_band = state.bands.iter().position(|b| b.range.is_some_and(|r| fits(&b.name, r)))
				.map(|at| (at, tokio::time::Instant::now() + rest.wait(Instant::now())));
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn url(s: &str) -> Url {
		Url::parse(s).unwrap()
	}

	fn state(kind: Kind, hz: u64, mode: Option<&str>, low_hz: u64, high_hz: u64) -> State {
		State {
			hz,
			mode: mode.and_then(|m| kind.mode(m)),
			low_hz,
			high_hz,
			signal: Some(-73),
			tunable: true,
			am_channel: 10_000,
			..State::new(kind, "http://kiwi.example:8073/".into())
		}
	}

	#[test]
	fn a_relayed_kiwi_is_asked_on_its_own_port() {
		let direct = |u: &str| kiwi_direct(&Url::parse(u).unwrap()).to_string();
		assert_eq!(direct("http://1.proxy.kiwisdr.com"), "http://1.proxy.kiwisdr.com:8073/");
		assert_eq!(direct("http://1.proxy2.kiwisdr.com/"), "http://1.proxy2.kiwisdr.com:8073/");
		assert_eq!(direct("http://1.proxy.kiwisdr.com:8074/"), "http://1.proxy.kiwisdr.com:8074/");
		assert_eq!(direct("http://kiwi.example/"), "http://kiwi.example/");
		// A favorite, before any list is loaded.
		let page = known_page("http://saved.proxy.kiwisdr.com/?f=4625usb").unwrap();
		assert!(page.kind == Kind::Kiwi && page.unread);
		assert!(is_known("http://saved.proxy.kiwisdr.com/"));
		assert!(known_page("http://kiwisdr.com/").is_none());
	}

	#[test]
	fn pages_are_told_apart() {
		let at = url("http://sdr.example:8073/rx?x=1");
		let fm = r#"<head><title>Berlin - FM-DX Webserver</title><script src="js/3las/3las.js"></script></head>
			<button class="playbutton"></button><input id="commandinput">"#;
		let page = detect(at.as_str(), &at, fm).unwrap();
		assert_eq!((page.kind, page.title.as_deref(), page.guests_tune), (Kind::FmDx, Some("Berlin"), true));
		assert_eq!(page.base.as_str(), "http://sdr.example:8073/rx/");
		let locked = format!("{fm}<div class=\"tuner-status\"></div>");
		assert!(!detect(at.as_str(), &at, &locked).unwrap().guests_tune);
		let web = r#"<div id="openwebrx-frequency-container"></div><a href="http://kiwisdr.com">"#;
		assert_eq!(detect(at.as_str(), &at, web).unwrap().kind, Kind::OpenWebRx);
		let kiwi = r#"<script src="kiwisdr.min.js"></script>"#;
		assert_eq!(detect(at.as_str(), &at, kiwi).unwrap().kind, Kind::Kiwi);
		assert!(detect(at.as_str(), &at, "<a href=\"http://kiwisdr.com\">radio</a>").is_none());
	}

	#[test]
	fn an_uber_sdr_answers_above_its_page() {
		let at = url("https://u.example/v2/");
		let page = detect("https://u.example/?freq=7055000&mode=lsb", &at, "<title>N1 WebSDR – Hill | UberSDR</title>").unwrap();
		assert_eq!((page.kind, page.base.as_str()), (Kind::Uber, "https://u.example/"));
		let to = page.tuning.unwrap();
		assert_eq!((to.hz, to.mode.unwrap().id), (7_055_000, "lsb"));
		let link = State { page: "https://u.example/".into(), ..state(Kind::Uber, 7_055_000, Some("lsb"), 10_000, 30_000_000) }.link().unwrap();
		assert_eq!(link, "https://u.example/?freq=7055000&mode=lsb");
		assert_eq!(link_tuning(Kind::Uber, &url(&link)).unwrap(), to);
	}

	#[test]
	fn a_known_receiver_needs_no_page() {
		remember("http://w9.example:8073/#fm", Kind::OpenWebRx);
		let page = known_page("http://w9.example:8073/#fm").unwrap();
		assert_eq!((page.want, page.base.as_str(), page.unread), (Some(Want::Fm), "http://w9.example:8073/", true));
		remember("http://f9.example/", Kind::FmDx);
		assert!(known_page("http://f9.example/").is_none(), "its page says what guests may do");
		assert!(known_page("http://never.example/").is_none());
	}

	#[test]
	fn the_next_receiver_gets_the_nearest_mode() {
		let like = |kind: Kind, from: Kind, id: &str| kind.like(from.mode(id)).unwrap().id;
		assert_eq!(like(Kind::Uber, Kind::Kiwi, "cwn"), "cwu");
		assert_eq!(like(Kind::Uber, Kind::Kiwi, "nbfm"), "nfm");
		assert_eq!(like(Kind::Kiwi, Kind::Uber, "cwl"), "cw");
		assert_eq!(like(Kind::Uber, Kind::Kiwi, "qam"), "am");
		assert_eq!(like(Kind::Kiwi, Kind::Kiwi, "sau"), "sau");
	}

	#[test]
	fn filter_ends_are_set_one_by_one() {
		let hf = state(Kind::Kiwi, 7_055_000, Some("lsb"), 1000, 30_000_000);
		assert_eq!(hf.edges(), Some((-2700, -300)));
		assert_eq!(hf.parse_edges("-2400", " \u{2212}150 "), Some((-2400, -150)));
		for (low, high) in [("-300", "-2700"), ("-100", "-80"), ("-9000", "0"), ("x", "0")] {
			assert_eq!(hf.parse_edges(low, high), None, "{low} {high}");
		}
		let mut to = Tuning::new(7_055_000, Kind::Kiwi.mode("lsb"));
		to.take(Change::Edges(-2400, -150));
		assert_eq!(kiwi_tune(to, 0), "SET mod=lsb low_cut=-2400 high_cut=-150 freq=7055.000");
		let shown = State { edges: to.edges, ..hf };
		assert_eq!((shown.edges(), shown.chosen_width()), (Some((-2400, -150)), Some(2250)));
		to.take(Change::Width(None));
		assert_eq!(to.edges, None);
		assert_eq!(state(Kind::FmDx, 1, None, 1, 2).edges(), None);
	}

	#[test]
	fn links_carry_a_frequency_both_ways() {
		let kiwi = |s: &str| link_tuning(Kind::Kiwi, &url(s)).map(|t| (t.hz, t.mode.unwrap().id));
		assert_eq!(kiwi("http://k:8073/?f=4625.00usbz10"), Some((4_625_000, "usb")));
		assert_eq!(kiwi("http://k:8073/?f=810amn"), Some((810_000, "amn")));
		assert_eq!(kiwi("http://k:8073/?f=5000"), Some((5_000_000, "am")));
		assert_eq!(kiwi("http://k:8073/?f=x"), None);
		let web = link_tuning(Kind::OpenWebRx, &url("http://w/#freq=7055000,mod=lsb")).unwrap();
		assert_eq!((web.hz, web.mode.unwrap().id), (7_055_000, "lsb"));

		let tuned = state(Kind::Kiwi, 4_625_500, Some("usb"), 1000, 30_000_000);
		let link = tuned.link().unwrap();
		assert_eq!(link, "http://kiwi.example:8073/?f=4625.5usb");
		assert_eq!(kiwi(&link), Some((4_625_500, "usb")));
		let fm = State { page: "http://fm.example/".into(), ..state(Kind::FmDx, 98_500_000, None, 64_000_000, 108_000_000) };
		let link = fm.link().unwrap();
		assert_eq!(link, "http://fm.example/#freq=98500000");
		assert_eq!(link_tuning(Kind::FmDx, &url(&link)).unwrap().hz, 98_500_000);
		assert!(is_known(&link), "never warmed: that would tune it");
		let link = tuned.link().unwrap();

		let hill = Station {
			id: "kiwi:x".into(),
			name: "Hill - North".into(),
			url: "x".into(),
			source: crate::station::Source::Custom,
			info: None,
			details: Default::default(),
		};
		let once = tuned.saved(&hill, link.clone());
		assert_eq!(once.name, "Hill - North - 4625.5 kHz USB");
		assert_eq!(tuned.saved(&once, link).name, once.name);
		let once = fm.saved(&hill, "x".into());
		assert_eq!((once.name.as_str(), fm.saved(&once, "x".into()).name), ("Hill - North - 98.5 MHz", once.name.clone()));
	}

	#[test]
	fn frequencies_read_type_and_step() {
		let fm = state(Kind::FmDx, 98_500_000, None, 64_000_000, 108_000_000);
		assert_eq!(fm.describe(), "98.5 MHz");
		assert_eq!(fm.parse("101,3"), Some(101_300_000));
		assert_eq!(fm.parse("4625"), None);
		assert_eq!(fm.parse("98.5 MHz"), Some(98_500_000));
		assert_eq!(fm.parse("98500 khz"), Some(98_500_000));
		assert_eq!(fm.step(98_500_000, None, true), 98_600_000);
		assert_eq!(fm.step(98_500_000, Some(200_000), false), 98_300_000);
		assert_eq!(fm.step(108_000_000, None, true), 108_000_000);
		let american = State { region: 2, ..fm.clone() };
		for (from, up, to) in [(98_500, true, 98_700), (98_400, true, 98_500), (98_500, false, 98_300), (98_600, false, 98_500)] {
			assert_eq!(american.step(from * 1000, None, up), to * 1000, "{from} {up}");
		}
		let hf = state(Kind::Kiwi, 1_000_000, Some("am"), 1000, 30_000_000);
		assert_eq!(hf.describe(), "1000 kHz AM");
		assert_eq!(hf.step(1_000_000, None, true), 1_010_000);
		assert_eq!(hf.step(1_000_000, Some(9000), true), 1_008_000);
		assert_eq!(hf.step(1_003_000, Some(5000), false), 1_000_000);
		assert_eq!(hf.parse("nan"), None);
		assert_eq!(hf.signal_label().as_deref(), Some("-73 dBm"));
	}

	#[test]
	fn fm_dx_title_leaves_the_old_frequency_while_rds_scrolls() {
		let on = |hz: u64, title: &str| (hz, title.to_string());
		let said = on(100_900_000, "100.9 MHz");
		let title = |before, said, now| fm_dx_title(before, said, now, "101 MHz".into());
		let (one, two) = (on(101_000_000, "zijeme"), on(101_000_000, "tu s vami"));
		let plain = on(101_000_000, "101 MHz");
		assert_eq!(title(&said, &said, &one), None);
		assert_eq!(title(&one, &said, &two).as_deref(), Some("101 MHz"));
		assert_eq!(title(&two, &plain, &one), None);
		assert_eq!(title(&one, &plain, &one).as_deref(), Some("zijeme"));
		assert_eq!(title(&one, &one, &one), None);
	}

	#[test]
	fn fm_dx_stays_in_the_band_it_is_on() {
		let am = state(Kind::FmDx, 225_000, None, FM_AM_LOW, FM_HIGH);
		assert_eq!((am.describe().as_str(), am.range().as_str()), ("0.225 MHz", "0.144 - 108 MHz"));
		assert_eq!(am.step(225_000, None, true), 234_000, "long wave, not up to FM");
		assert_eq!(am.step(FM_AM_HIGH, Some(100_000), true), FM_AM_HIGH);
		assert_eq!((am.parse("0.999"), am.parse("45")), (Some(999_000), None));
		let fm = state(Kind::FmDx, FM_LOW, None, FM_AM_LOW, FM_HIGH);
		assert_eq!(fm.step(FM_LOW, None, false), FM_LOW, "not down to nothing");
		let owned = state(Kind::FmDx, 225_000, None, 87_500_000, FM_HIGH);
		assert_eq!(owned.step(225_000, None, true), 87_500_000);
		assert_eq!(owned.parse("66"), None);
	}

	#[test]
	fn the_page_says_what_its_owner_allows() {
		assert_eq!(limits("Limit: my own! Limit: 87.5 MHz - 108 MHz x"), Some((87_500_000, 108_000_000)));
		assert_eq!(limits("Limit: none"), None);
		assert_eq!(limits("87.5 MHz - 108 MHz"), None);
	}

	#[test]
	fn stations_are_named_by_what_was_looked_up() {
		let mut now = json!({"ps": "CLUSd XX", "pi": "6B81", "txInfo": {"tx": "Kustradio", "city": "Knokke"}});
		assert_eq!(sender(&now).as_deref(), Some("Kustradio, Knokke"));
		now["pi"] = json!("?");
		assert_eq!(sender(&now).as_deref(), Some("CLUSd XX"));
	}

	#[test]
	fn kiwi_status_says_why_not() {
		let ok = "status=active\noffline=no\nusers=1\nusers_max=8\next_api=4\nbands=0-30000000\nfreq_offset=0.000\n";
		assert_eq!(kiwi_status(ok).unwrap(), KiwiStatus { low_hz: 1000, high_hz: 30_000_000, offset: 0 });
		for (from, to, says) in [
			("users=1", "users=8", "Receiver full"),
			("ext_api=4", "ext_api=0", "Receiver open only on its website"),
			("offline=no", "offline=yes", "Receiver offline"),
		] {
			assert_eq!(kiwi_status(&ok.replace(from, to)).unwrap_err().to_string(), says);
		}
		let up = Tuning::new(144_300_000, Kind::Kiwi.mode("usb"));
		assert_eq!(kiwi_tune(up, 116_000_000), "SET mod=usb low_cut=300 high_cut=2700 freq=28300.000");
	}

	#[test]
	fn kiwi_sound_becomes_stereo() {
		// Flags 0, sequence, signal 540 = -73 dBm, one big-endian sample.
		let mono = [&b"SND"[..], &[0, 1, 0, 0, 0, 2, 28], &[1, 2]].concat();
		assert_eq!(kiwi_sound(&mono), Some((vec![2, 1, 2, 1], -73)));
		let stereo = [&b"SND"[..], &[0x88, 1, 0, 0, 0, 2, 28], &[0; 10], &[1, 2, 3, 4]].concat();
		assert_eq!(kiwi_sound(&stereo), Some((vec![1, 2, 3, 4], -73)));
		assert_eq!(kiwi_sound(b"SND"), None);
	}

	#[test]
	fn adpcm_waits_for_its_marker_across_packets() {
		let mut codec = Adpcm::new(1);
		assert!(codec.decode(b"junkSY").is_empty());
		assert!(codec.decode(&[b'N', b'C', 0, 0, 100]).is_empty());
		// Low nibble first: code 0 adds nothing at step 7, code 7 adds 7 + 3 + 1.
		assert_eq!(codec.decode(&[0, 0x70]), [100, 111]);
		assert_eq!(codec.left, Adpcm::RUN - 1);

		let mut two = Adpcm::new(2);
		assert!(two.decode(b"SYNC\0\0\x64\0\0\0\0\0\0").is_empty(), "the first channel alone");
		assert_eq!(two.decode(&[0x70]), [100, 0, 100, 11]);
	}

	#[test]
	fn open_web_rx_stays_inside_its_band() {
		let mut band = WebRxBand::default();
		assert!(band.update(&json!({"center_freq": 7_100_000, "samp_rate": 200_000, "start_mod": "lsb",
			"start_offset_freq": -45_000, "audio_compression": "adpcm"})));
		assert!(band.known());
		assert!(!band.update(&json!({"start_mod": "lsb"})));
		assert_eq!(band.start().hz, 7_055_000);
		let (to, command) = band.tune(Tuning::new(7_200_000, Kind::OpenWebRx.mode("usb")));
		assert_eq!(to.hz, 7_197_300);
		assert!(command.contains("\"offset_freq\":97300"), "{command}");
	}

	#[test]
	fn bands_are_found_by_what_they_carry() {
		let status = json!({"sdrs": [{"name": "RTL", "profiles": [
			{"name": "2 m", "center_freq": 145_000_000, "sample_rate": 2_000_000},
			{"name": "FM low", "center_freq": 89_000_000, "sample_rate": 2_400_000},
			{"name": "DAB 11D", "center_freq": 222_064_000, "sample_rate": 2_048_000},
			{"name": "1.25 m", "center_freq": 223_500_000, "sample_rate": 4_000_000},
			{"name": "40 m", "center_freq": 7_100_000, "sample_rate": 250_000},
			{"name": "broken"},
		]}]});
		let bands = web_bands(&status);
		let with = |want: Want| bands.iter().filter(|(n, r)| want.fits(n, *r)).map(|(n, _)| n.as_str()).collect::<Vec<_>>();
		assert_eq!(with(Want::Fm), ["RTL FM low"]);
		assert_eq!(with(Want::Dab), ["RTL DAB 11D"]);
		assert_eq!(with(Want::Talk), ["RTL 2 m"]);
		assert_eq!(with(Want::Am), ["RTL 40 m"]);
		let at = url("http://w.example/#fm");
		let page = detect(at.as_str(), &at, r#"<div id="openwebrx-frequency-container">"#).unwrap();
		assert_eq!((page.want, page.base.as_str()), (Some(Want::Fm), "http://w.example/"));
		assert_eq!(Want::Fm.suited(Tuning::new(1, Kind::OpenWebRx.mode("nfm"))).mode.unwrap().id, "wfm");
	}

	#[test]
	fn band_changes_stay_below_the_ban() {
		let start = Instant::now();
		let mut rest = BandRest { last: start, sum: 0.0 };
		let (mut now, mut server) = (start, 0.0);
		for _ in 0..20 {
			now += Duration::from_millis(200) + rest.wait(now + Duration::from_millis(200));
			let missing = BAND_REST - now.duration_since(rest.last).as_secs_f64();
			server = if missing < 0.0 { 0.0 } else { server + missing };
			assert!(server < 30.0, "{server}");
			rest.changed(now);
		}
		assert_eq!(BandRest { last: start, sum: 0.0 }.wait(start), Duration::ZERO, "the first one at once");
	}

	#[test]
	fn seek_stops_on_the_top_of_the_next_station() {
		let level = |khz: u64| match khz {
			98_500 | 99_000 => 60,
			98_400 | 98_600 | 98_900 | 99_100 => 40,
			_ => 12,
		};
		let seek = |from: u64, up: bool| {
			let (mut seek, mut hz) = (Seek::new(up), from * 1000);
			loop {
				let here = State { signal: Some(level(hz / 1000)), ..state(Kind::FmDx, hz, None, FM_LOW, FM_HIGH) };
				match seek.next(&here) {
					Sought::Try(next) => hz = next,
					end => return end,
				}
			}
		};
		assert_eq!(seek(98_500, true), Sought::Found(99_000_000));
		assert_eq!(seek(99_000, false), Sought::Found(98_500_000));
		assert_eq!(seek(97_900, true), Sought::Found(98_500_000), "from hiss");
		assert_eq!(seek(100_000, true), Sought::Nothing(102_000_000), "no sweep over the band");
	}

	/// Steps through what real receivers said, by kHz: signal, stereo, RDS code.
	fn sought(kind: Kind, region: u64, from: u64, band: &[(u64, i32, bool, Option<&str>)]) -> (Sought, u32) {
		let (mut seek, mut hz, mut steps) = (Seek::new(true), from * 1000, 0);
		loop {
			let (_, signal, stereo, pi) = *band.iter().find(|b| b.0 * 1000 == hz).unwrap();
			let here = State {
				signal: Some(signal),
				stereo: Some(stereo),
				pi: pi.map(str::to_owned),
				region,
				..state(kind, hz, None, FM_LOW, FM_HIGH)
			};
			match seek.next(&here) {
				Sought::Try(next) => (hz, steps) = (next, steps + 1),
				end => return (end, steps),
			}
		}
	}

	#[test]
	fn seek_stops_on_a_station_without_going_past_it() {
		let sofia = [
			(97_600, 85, true, Some("8389")), (97_700, 32, false, None), (97_800, 22, false, None), (97_900, 19, false, None),
			(98_000, 29, true, None), (98_100, 18, false, None), (98_200, 52, false, None), (98_300, 88, true, Some("8388")),
			(98_400, 47, false, None),
		];
		assert_eq!(sought(Kind::FmDx, 0, 97_600, &sofia), (Sought::Found(98_000_000), 4));
		assert_eq!(sought(Kind::FmDx, 0, 98_000, &sofia), (Sought::Found(98_300_000), 3));
		// A full band, where nothing is 10 dB above the rest.
		let ohio = [(101_100, 36, true, None), (101_300, 43, true, Some("773E")), (101_500, 39, true, None)];
		assert_eq!(sought(Kind::FmDx, 2, 101_100, &ohio), (Sought::Found(101_300_000), 1));
		// Mono and without RDS only strength tells, one step later.
		let mono = [(99_900, 43, true, None), (100_100, 58, false, None), (100_300, 30, false, None)];
		assert_eq!(sought(Kind::FmDx, 2, 99_900, &mono), (Sought::Found(100_100_000), 2));
		// The station just left, read from beside it, and one too weak to hear.
		let weak = [
			(97_600, 85, true, Some("8389")), (97_700, 60, true, Some("8389")), (97_800, 8, false, None), (97_900, 12, true, Some("842A")),
			(98_000, 6, false, None), (98_100, 40, true, Some("C31E")),
		];
		assert_eq!(sought(Kind::FmDx, 0, 97_600, &weak).0, Sought::Found(98_100_000));
		// The splash of a strong station is no station.
		let strong = [(92_000, 31, false, None), (92_100, 21, false, None), (92_200, 51, false, None), (92_300, 50, false, None), (92_400, 87, true, Some("837D"))];
		assert_eq!(sought(Kind::FmDx, 0, 92_000, &strong).0, Sought::Found(92_400_000));
		// A software radio hears stereo beside a station too.
		let spy = [(97_600, -50, false, None), (97_700, -30, true, None), (97_800, -20, true, None), (97_900, -31, true, None)];
		assert_eq!(sought(Kind::SpyServer, 0, 97_600, &spy).0, Sought::Found(97_800_000));
	}

	#[test]
	fn seek_finds_am_by_its_strength() {
		// Medium wave in Sardinia, as an UberSDR heard it.
		let levels = [-109, -82, -104, -106, -104, -105, -89, -101, -102, -72, -85, -87, -98, -103, -103, -103];
		let run = |levels: &[i32], channel: u64, from: u64, up: bool| {
			let (mut seek, mut hz) = (Seek::new(up), from * 1000);
			loop {
				let signal = levels.get(((hz - 900_000) / channel) as usize).copied();
				let here = State { signal, am_channel: channel, ..state(Kind::Uber, hz, Some("am"), 10_000, 30_000_000) };
				match seek.next(&here) {
					Sought::Try(next) => hz = next,
					end => return end,
				}
			}
		};
		let seek = |from: u64, up: bool| run(&levels, 9000, from, up);
		assert_eq!(seek(900, true), Sought::Found(909_000));
		assert_eq!(seek(909, true), Sought::Found(954_000));
		assert_eq!(seek(954, true), Sought::Found(981_000));
		assert_eq!(seek(1026, false), Sought::Found(981_000));
		// A full band in Pennsylvania.
		let full = [-52, -58, -47, -47, -55, -53, -51, -58, -55, -53, -45, -51, -54, -61, -57, -43, -59];
		let seek = |from: u64| run(&full, 10_000, from, true);
		assert_eq!((seek(900), seek(920), seek(960)), (Sought::Found(920_000), Sought::Found(1_000_000), Sought::Found(1_000_000)));
		// Nothing but noise.
		assert!(matches!(run(&[-97, -95, -97, -96, -94, -98, -97, -97, -96, -98, -97, -95].repeat(6), 9000, 900, true), Sought::Nothing(_)));
		for (kind, mode, can) in [(Kind::Kiwi, "usb", true), (Kind::OpenWebRx, "nfm", true), (Kind::OpenWebRx, "dab", false)] {
			assert_eq!(state(kind, 7_100_000, Some(mode), 10_000, 30_000_000).can_seek(), can, "{mode}");
		}
	}

	#[test]
	fn fine_tuning_finds_the_middle_of_a_station() {
		let tune = |kind: Kind, mode: Option<&str>, from: u64, heard: &dyn Fn(u64) -> (i32, bool)| {
			let (low, high) = if mode.is_some() { (10_000, 30_000_000) } else { (FM_LOW, FM_HIGH) };
			let mut fine = Fine::new(&state(kind, from, mode, low, high)).unwrap();
			let mut hz = fine.from();
			loop {
				let (signal, named) = heard(hz);
				match fine.next(signal, named) {
					Sought::Try(next) => hz = next,
					end => return end,
				}
			}
		};
		// A carrier in the closed filter, or not.
		let am = |hz: u64| (if hz.abs_diff(4_625_000) <= 500 { -70 } else { -98 + (hz / 1000 % 3) as i32 }, false);
		for from in [4_625_000, 4_622_000, 4_629_000, 4_627_300] {
			let end = tune(Kind::Kiwi, Some("am"), from, &am);
			assert_eq!(end, if from == 4_625_000 { Sought::Nothing(from) } else { Sought::Found(4_625_000) }, "{from}");
		}
		let noise = |hz: u64| (-98 + (hz / 1000 % 3) as i32, false);
		assert_eq!(tune(Kind::Kiwi, Some("am"), 4_622_000, &noise), Sought::Nothing(4_622_000));
		// FM falls off to both sides; stereo is there only near the middle.
		let fm = |hz: u64| {
			let off = (hz.abs_diff(98_500_000) / 50_000) as i32;
			(60 - off * off * 4, off < 2)
		};
		assert_eq!(tune(Kind::FmDx, None, 98_400_000, &fm), Sought::Found(98_500_000));
		assert_eq!(tune(Kind::FmDx, None, 98_550_000, &fm), Sought::Found(98_500_000));
		assert_eq!(tune(Kind::FmDx, None, 98_500_000, &fm), Sought::Nothing(98_500_000));
		// Nearly as good 50 kHz off, and on one side only.
		let wide = |hz: u64| (match hz { 106_400_000 => 23, 106_450_000 => 55, 106_500_000 => 56, 106_550_000 => 54, _ => 15 }, hz > 106_400_000 && hz < 106_600_000);
		assert_eq!(tune(Kind::FmDx, None, 106_450_000, &wide), Sought::Found(106_500_000));
		assert_eq!(tune(Kind::FmDx, None, 106_500_000, &wide), Sought::Nothing(106_500_000));
		let side = |hz: u64| (match hz { 106_450_000 => 56, 106_500_000 => 55, _ => 15 }, false);
		assert_eq!(tune(Kind::FmDx, None, 106_450_000, &side), Sought::Found(106_500_000));
		assert!(Fine::new(&state(Kind::OpenWebRx, 222_000_000, Some("dab"), 1, 300_000_000)).is_none());
	}

	#[test]
	fn an_fm_dx_page_lists_what_guests_can_change() {
		let at = url("http://f.example/");
		let html = r#"<script src="js/3las/3las.js"></script><button class="playbutton"></button><input id="commandinput">
			<div id="data-bw"><li class="option" data-value="0" data-value2="-1">Auto</li><li class="option" data-value="56000" data-value2="0">56 kHz</li></div>
			<div id="data-ant"><li data-value="0">Beam</li><li data-value="1">Dipole</li></div>
			<button class="data-eq" aria-label="EQ Filter"></button><button class="data-ims" aria-label="iMS + Filter"></button>"#;
		let page = detect(at.as_str(), &at, html).unwrap();
		assert_eq!((page.widths.len(), page.widths[1].old.as_str(), page.antennas[1].label.as_str()), (2, "0", "Dipole"));
		assert_eq!(page.filters, ["EQ Filter", "iMS + Filter"]);
		let tuner = State { fm_widths: vec![56_000, 114_000, 200_000], ..state(Kind::FmDx, FM_LOW, None, FM_LOW, FM_HIGH) };
		assert_eq!((tuner.parse_width("110"), tuner.widths().len()), (Some(114_000), 3));
	}

	#[test]
	fn a_spy_server_is_an_address() {
		let page = spy_server("sdr://radio.example:5555#region=2").unwrap();
		assert_eq!((page.kind, page.base.port()), (Kind::SpyServer, Some(5555)));
		assert!(spy_server("http://radio.example:5555").is_none());
		let shared = state(Kind::SpyServer, 98_500_000, None, FM_LOW, FM_HIGH);
		assert_eq!(shared.unit(), "MHz");
		let american = State { region: 2, page: "sdr://radio.example:5555/".into(), ..shared };
		let link = american.link().unwrap();
		assert_eq!(link, "sdr://radio.example:5555/#region=2,freq=98500000");
		assert_eq!(spy_server(&link).unwrap().tuning.unwrap().hz, 98_500_000);
	}

	#[test]
	fn filters_widen_around_what_the_mode_listens_to() {
		let cut = |kind: Kind, id: &str, width: u32| {
			let mode = kind.mode(id).unwrap();
			Tuning { width: Some(width), ..Tuning::new(0, Some(mode)) }.cut(mode, kind.limit(mode))
		};
		assert_eq!(cut(Kind::Kiwi, "am", 5000), (-2500, 2500));
		assert_eq!(cut(Kind::Kiwi, "am", 50_000), (-6000, 6000), "no wider than the audio");
		assert_eq!(cut(Kind::Kiwi, "usb", 1200), (300, 1500));
		assert_eq!(cut(Kind::Kiwi, "lsb", 1200), (-1500, -300));
		assert_eq!(cut(Kind::Kiwi, "cw", 100), (450, 550));
		let hf = state(Kind::Kiwi, 1_000_000, Some("am"), 1000, 30_000_000);
		assert_eq!(hf.widths(), [4900, 9800, 12_000]);
		assert_eq!((hf.parse_width("3,5"), hf.parse_width("0"), hf.parse_width("99")), (Some(3500), None, None));
		assert!(state(Kind::FmDx, 1, None, 1, 2).widths().is_empty());
	}

	#[test]
	fn changes_add_up() {
		let morse = Decoder::read(&json!({"type": "digimode", "modulation": "cwdecoder", "underlying": ["usb"]})).unwrap();
		assert!(Decoder::read(&json!({"type": "digimode", "modulation": "adsb", "underlying": ["usb"]})).is_none());
		let mode = |id: &str| Kind::OpenWebRx.mode(id);
		let mut to = Tuning::new(7_030_000, mode("am"));
		to.take(Change::Width(Some(3000)));
		to.take(Change::Tune { hz: 7_031_000, mode: mode("am") });
		assert_eq!((to.hz, to.width), (7_031_000, Some(3000)));
		to.take(Change::Squelch(Some(-90)));
		to.take(Change::Decoder(Some(morse)));
		assert_eq!((to.mode, to.width), (mode("usb"), None), "Morse needs a whole sideband");
		let band = WebRxBand { center: 7_100_000, span: 200_000, ..WebRxBand::default() };
		let (_, command) = band.tune(to);
		let sent: Value = serde_json::from_str(&command).unwrap();
		assert_eq!(sent["params"]["secondary_mod"], "cwdecoder");
		assert_eq!(sent["params"]["squelch_level"], -90);
		to.take(Change::Tune { hz: 7_031_000, mode: mode("lsb") });
		assert_eq!(to.decoder, None, "not offered on LSB");
	}

	#[test]
	fn automatic_steps_follow_the_band_plan() {
		let mut hf = state(Kind::Kiwi, 7_200_000, Some("am"), 1000, 30_000_000);
		hf.plan = Arc::new(band_plan(&json!({"bands": [
			{"min": 7200, "max": 7450, "itu": 1, "chan": 5},
			{"min": 7000, "max": 7300, "itu": 0, "chan": 0.5},
			{"min": 0, "max": 30000, "itu": 0, "chan": 0},
		]})));
		assert_eq!(hf.plan.len(), 2, "no spacing, no use");
		assert_eq!(hf.step(7_200_000, None, true), 7_200_500);
		hf.region = 1;
		assert_eq!(hf.step(7_200_000, None, true), 7_205_000);
	}

	#[test]
	fn decoded_text_keeps_its_end() {
		let mut rx = state(Kind::OpenWebRx, 1, Some("usb"), 1, 2);
		rx.read("CQ\u{0}\u{7} é\n");
		assert_eq!(rx.text, "CQ é\n");
		rx.read(&"é".repeat(TEXT_LIMIT));
		assert_eq!(rx.text, "é".repeat(TEXT_LIMIT));
	}

	#[test]
	fn forced_mono_reads_every_form() {
		for (value, want) in [(json!(true), Some(true)), (json!("0"), Some(false)), (json!(1), Some(true)), (json!(null), None)] {
			assert_eq!(forced_mono(&json!({"stForced": value})), want);
		}
	}

	#[test]
	fn radio_text_beats_the_name() {
		let state = json!({"ps": " KISS ", "rt0": "Song by Artist   ", "rt1": "", "rt_flag": 0});
		assert_eq!(rds(&state, "ps").as_deref(), Some("KISS"));
		assert_eq!(rds_text(&state).as_deref(), Some("Song by Artist"));
		assert_eq!(rds_text(&json!({"rt0": "old", "rt1": "new", "rt_flag": 1})).as_deref(), Some("new"));
	}
}
