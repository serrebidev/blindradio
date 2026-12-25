//! Radios other people share on the web, tuned from here: FM-DX Webserver (FM), KiwiSDR and
//! OpenWebRX (shortwave and up). A station's address is the receiver's own page, so a pasted link
//! works and an exported playlist stays readable. `net::open` spots the page; `run` holds the
//! session and hands its audio to the decoder like any other stream.
//!
//! An FM-DX receiver is one radio for everyone on it: tuning moves all its listeners. KiwiSDR and
//! OpenWebRX tune per listener. Protocol details learned from StreamSift (MIT, Andre Louis).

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
const WEBRX_RATE: u32 = 24_000;
/// Where a KiwiSDR starts when nothing was tuned before: a time signal, heard almost everywhere.
const KIWI_START_HZ: u64 = 5_000_000;
/// The owner's time limit or a full receiver: connecting again would only push in.
pub(crate) const OVER: &str = "Receiver ended the session";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
	FmDx,
	Kiwi,
	OpenWebRx,
}

/// A way to demodulate: what the server calls it, its name here, and its filter in Hz.
#[derive(Debug, PartialEq, Eq)]
pub struct Mode {
	pub id: &'static str,
	pub label: &'static str,
	low: i64,
	high: i64,
}

const fn mode(id: &'static str, label: &'static str, low: i64, high: i64) -> Mode {
	Mode { id, label, low, high }
}

static KIWI_MODES: [Mode; 16] = [
	mode("am", "AM", -4900, 4900),
	mode("amn", "AM narrow", -2500, 2500),
	mode("amw", "AM wide", -6000, 6000),
	mode("sam", "Synchronous AM", -4900, 4900),
	mode("sal", "Synchronous AM, lower sideband", -4900, 0),
	mode("sau", "Synchronous AM, upper sideband", 0, 4900),
	mode("sas", "Synchronous AM, sidebands in stereo", -4900, 4900),
	mode("qam", "C-QUAM AM stereo", -4900, 4900),
	mode("lsb", "LSB", -2700, -300),
	mode("lsn", "LSB narrow", -2400, -300),
	mode("usb", "USB", 300, 2700),
	mode("usn", "USB narrow", 300, 2400),
	mode("cw", "CW", 300, 700),
	mode("cwn", "CW narrow", 470, 530),
	mode("nbfm", "Narrowband FM", -6000, 6000),
	mode("nnfm", "Narrowband FM, narrow", -3000, 3000),
];

static WEBRX_MODES: [Mode; 6] = [
	mode("am", "AM", -4000, 4000),
	mode("lsb", "LSB", -2700, -300),
	mode("usb", "USB", 300, 2700),
	mode("cw", "CW", 350, 950),
	mode("nfm", "Narrowband FM", -4000, 4000),
	mode("wfm", "Wide FM", -75_000, 75_000),
];

impl Kind {
	pub fn label(self) -> &'static str {
		match self {
			Kind::FmDx => "FM-DX",
			Kind::Kiwi => "KiwiSDR",
			Kind::OpenWebRx => "OpenWebRX",
		}
	}

	/// Empty where the receiver has none to choose.
	pub fn modes(self) -> &'static [Mode] {
		match self {
			Kind::FmDx => &[],
			Kind::Kiwi => &KIWI_MODES,
			Kind::OpenWebRx => &WEBRX_MODES,
		}
	}

	/// How far from the carrier a filter can reach, in Hz: the audio carries no more.
	fn limit(self, mode: &Mode) -> i64 {
		match self {
			Kind::OpenWebRx if mode.id == "wfm" => 100_000,
			Kind::OpenWebRx => 12_000,
			_ => 6000,
		}
	}

	fn mode(self, id: &str) -> Option<&'static Mode> {
		self.modes().iter().find(|m| m.id == id)
	}
}

/// Turns the sound of a mode into text, on the receiver's side.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Decoder {
	pub id: &'static str,
	pub label: &'static str,
	/// The sidebands this receiver runs it on.
	usb: bool,
	lsb: bool,
}

/// The decoders whose answer is plain text; a receiver offers others that answer with tables.
const DECODERS: [(&str, &str); 6] = [
	("cwdecoder", "Morse code"),
	("rtty170", "RTTY 170 Hz, 45 baud"),
	("rtty450", "RTTY 450 Hz, 50 baud"),
	("rtty85", "RTTY 85 Hz, 50 baud"),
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
	Squelch(Option<i32>),
	Decoder(Option<Decoder>),
	Tone(u32),
	/// FM-DX, for everyone listening.
	Mono(bool),
}

impl Tuning {
	fn new(hz: u64, mode: Option<&'static Mode>) -> Tuning {
		Tuning { hz, mode, width: None, squelch: None, decoder: None, tone: TONE }
	}

	fn take(&mut self, change: Change) {
		match change {
			Change::Tune { hz, mode } => {
				self.hz = hz;
				if mode.is_some() && mode != self.mode {
					// A width for AM means nothing to CW.
					(self.mode, self.width) = (mode, None);
				}
				self.decoder = self.decoder.filter(|d| d.runs_on(self.mode));
			}
			Change::Width(width) => self.width = width,
			Change::Squelch(squelch) => self.squelch = squelch,
			Change::Tone(tone) => self.tone = tone,
			Change::Decoder(decoder) => {
				self.decoder = decoder;
				if let Some(d) = decoder.filter(|d| !d.runs_on(self.mode)) {
					self.mode = Kind::OpenWebRx.mode(if d.usb { "usb" } else { "lsb" });
				}
				if decoder.is_some() {
					// It needs the whole sideband its tone sits in.
					self.width = None;
				}
			}
			Change::Mono(_) => {}
		}
	}

	/// The filter's edges around the carrier, in Hz.
	fn cut(&self, mode: &Mode, limit: i64) -> (i64, i64) {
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
	pub low_hz: u64,
	pub high_hz: u64,
	/// In the receiver's own unit: dBf on FM-DX, dBm elsewhere.
	pub signal: Option<i32>,
	/// The FM station's RDS name.
	pub station: Option<String>,
	/// The owner lets listeners tune.
	pub tunable: bool,
	/// The last tuning did not take.
	pub refused: bool,
	/// FM-DX: asked for something and not there yet, so `hz` is still the old frequency.
	pub waiting: bool,
	/// FM-DX: how many others are listening.
	pub others: Option<u32>,
	/// Filter width chosen, in Hz; `None` is the mode's own.
	pub width: Option<u32>,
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
	/// Channel spacing of medium wave where the receiver is.
	am_channel: u64,
	/// ITU region of the receiver, 1 to 3; 0 when it does not say.
	region: u64,
	plan: Arc<Vec<PlanBand>>,
	page: String,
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
			low_hz: 0,
			high_hz: 0,
			signal: None,
			station: None,
			tunable: false,
			refused: false,
			waiting: false,
			others: None,
			width: None,
			squelch: None,
			decoders: Vec::new(),
			decoder: None,
			tone: TONE,
			text: String::new(),
			mono: None,
			am_channel: 9000,
			region: 0,
			plan: Arc::default(),
			page,
		}
	}

	/// Narrow, usual and wide filter widths for the mode, in Hz. Empty where there is no filter to set.
	pub fn widths(&self) -> Vec<u32> {
		let Some(mode) = self.mode.filter(|_| self.kind != Kind::FmDx) else {
			return Vec::new();
		};
		let usual = (mode.high - mode.low) as u32;
		let widest = (2 * self.kind.limit(mode)) as u32;
		let mut widths = vec![(usual / 2).max(NARROWEST), usual, (usual * 3 / 2).min(widest)];
		widths.dedup();
		widths
	}

	/// A typed filter width in kHz, in Hz.
	pub fn parse_width(&self, text: &str) -> Option<u32> {
		let widest = 2 * self.kind.limit(self.mode?) as u64;
		hz_of(text, 1000).filter(|w| (u64::from(NARROWEST)..=widest).contains(w)).map(|w| w as u32)
	}

	fn scale(&self) -> u64 {
		if self.kind == Kind::FmDx || self.low_hz >= 30_000_000 { 1_000_000 } else { 1000 }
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
			text = format!("{text} {}", mode.label);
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

	/// `58 dBf`, `-73 dBm`.
	pub fn signal_label(&self) -> Option<String> {
		let unit = if self.kind == Kind::FmDx { "dBf" } else { "dBm" };
		self.signal.map(|s| format!("{s} {unit}"))
	}

	/// A typed frequency, when this receiver covers it. In `unit()`, unless it names its own.
	pub fn parse(&self, text: &str) -> Option<u64> {
		let text = text.trim().to_lowercase();
		let (number, unit) = if let Some(number) = text.strip_suffix("mhz") {
			(number, 1_000_000)
		} else if let Some(number) = text.strip_suffix("khz") {
			(number, 1000)
		} else {
			(text.as_str(), self.scale())
		};
		hz_of(number, unit).filter(|hz| self.covers(*hz))
	}

	/// Steps to offer, in Hz.
	pub fn steps(&self) -> &'static [u64] {
		if self.kind == Kind::FmDx {
			&[1000, 5000, 9000, 10_000, 50_000, 100_000, 200_000]
		} else {
			&[100, 500, 1000, 5000, 9000, 10_000, 12_500, 25_000, 100_000]
		}
	}

	/// The usual spacing for this band and mode.
	fn usual_step(&self) -> u64 {
		if self.kind == Kind::FmDx && self.hz > FM_AM_HIGH {
			return if self.region == 2 { 200_000 } else { 100_000 };
		}
		match self.mode.map_or("am", |m| m.id) {
			"wfm" => 100_000,
			"lsb" | "lsn" | "usb" | "usn" | "cw" | "cwn" => self.planned_step().unwrap_or(1000),
			"nbfm" | "nnfm" | "nfm" => self.planned_step().unwrap_or(12_500),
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
	/// `None` for FM-DX: opening a saved station must not retune a radio others are hearing.
	pub fn link(&self) -> Option<String> {
		let (hz, mode) = (self.hz, self.mode?.id);
		match self.kind {
			Kind::FmDx => None,
			Kind::Kiwi => Some(format!("{}?f={}{mode}", self.page, trimmed(hz, 1000))),
			Kind::OpenWebRx => Some(format!("{}#freq={hz},mod={mode}", self.page)),
		}
	}
}

impl State {
	/// Whether a title only repeats the frequency, which a tuning window has just said.
	pub fn is_frequency(&self, title: &str) -> bool {
		self.kind != Kind::FmDx || title.ends_with(" MHz")
	}

	/// `station` tuned as now, to save under `link()`'s address.
	pub fn saved(&self, station: &Station, link: String) -> Station {
		// Saved again from a saved one: its old frequency goes.
		let name = station.name.rsplit_once(" - ")
			.filter(|(_, end)| end.contains(" kHz ") || end.contains(" MHz "))
			.map_or(station.name.as_str(), |(name, _)| name);
		Station {
			id: format!("receiver:{link}"),
			name: format!("{name} - {}", self.describe()),
			url: link,
			..station.clone()
		}
	}
}

struct Session {
	station_url: String,
	state: Arc<Mutex<State>>,
	commands: mpsc::UnboundedSender<Change>,
}

static SESSIONS: Mutex<Vec<Session>> = Mutex::new(Vec::new());
/// What each receiver was last tuned to, by station address, so a reconnect stays there. The
/// `KIWI` entry follows every KiwiSDR: moving to the next one keeps the frequency.
static LAST: LazyLock<Mutex<HashMap<String, Tuning>>> = LazyLock::new(Mutex::default);
const KIWI: &str = "kiwi";
/// Receiver pages met so far, so the dial does not warm them.
static KNOWN: LazyLock<Mutex<std::collections::HashSet<String>>> = LazyLock::new(Mutex::default);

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
		let shared = state.kind == Kind::FmDx;
		if shared && hz == state.hz && !state.waiting {
			// Already there: sent again, it would only clear the station's name for everyone.
			sent = true;
			continue;
		}
		state.waiting = shared;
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
			Change::Width(_) => state.kind != Kind::FmDx,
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
	Url::parse(station_url).is_ok_and(|u| u.port() == Some(8073))
		|| KNOWN.lock().contains(station_url)
}

pub(crate) fn remember(station_url: &str) {
	KNOWN.lock().insert(station_url.to_owned());
}

/// The station was left: one saved on a frequency opens there next time, not where it was left.
pub(crate) fn left(station_url: &str) {
	let explicit = Url::parse(station_url).is_ok_and(|u| {
		[Kind::Kiwi, Kind::OpenWebRx].iter().any(|k| link_tuning(*k, &u).is_some())
	});
	if explicit {
		LAST.lock().remove(station_url);
	}
}

/// Removes its session when the connection ends, however it ends.
struct Registered(Arc<Mutex<State>>);

impl Registered {
	fn new(station_url: &str, state: State) -> (Registered, mpsc::UnboundedReceiver<Change>) {
		let state = Arc::new(Mutex::new(state));
		let (commands, rx) = mpsc::unbounded_channel();
		SESSIONS.lock().push(Session {
			station_url: station_url.to_owned(),
			state: state.clone(),
			commands,
		});
		(Registered(state), rx)
	}

	fn tuned(&self, station_url: &str, to: Tuning) -> String {
		let mut state = self.0.lock();
		if to.decoder.is_some() && (to.decoder, to.tone) != (state.decoder, state.tone) {
			state.text.clear();
		}
		(state.hz, state.mode) = (to.hz, to.mode);
		(state.width, state.squelch) = (to.width, to.squelch);
		(state.decoder, state.tone) = (to.decoder, to.tone);
		let mut last = LAST.lock();
		last.insert(station_url.to_owned(), to);
		if state.kind == Kind::Kiwi {
			// The next receiver gets the frequency, not this one's filter.
			last.insert(KIWI.to_owned(), Tuning::new(to.hz, to.mode));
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
}

fn base_of(url: &Url) -> Url {
	let mut base = url.clone();
	base.set_query(None);
	base.set_fragment(None);
	let path = format!("{}/", base.path().trim_end_matches('/'));
	base.set_path(&path);
	base
}

/// The frequency in a receiver's own link: `?f=4625.00usbz10`, `#freq=7055000,mod=lsb`.
fn link_tuning(kind: Kind, url: &Url) -> Option<Tuning> {
	match kind {
		Kind::FmDx => None,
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
		Kind::OpenWebRx => {
			let fields: HashMap<&str, &str> = url.fragment()?.split(',')
				.filter_map(|f| f.split_once('='))
				.collect();
			let hz = fields.get("freq")?.parse().ok()?;
			Some(Tuning::new(hz, fields.get("mod").and_then(|m| kind.mode(m))))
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
	let title = scraper::Selector::parse("head > title").ok()
		.and_then(|s| page.select(&s).next().map(|t| t.text().collect::<String>()))
		.map(|t| t.trim().trim_end_matches("- FM-DX Webserver").trim().to_owned())
		// The other two name their software there, not the receiver.
		.filter(|t| kind == Kind::FmDx && !t.is_empty());
	Some(Page {
		kind,
		title,
		base: base_of(at),
		tuning: Url::parse(asked).ok().and_then(|u| link_tuning(kind, &u)),
		guests_tune: has("input#commandinput:not([disabled]):not([readonly])")
			&& !has(r#".tuner-status:not([style*="display: none"])"#),
		guests_mono: has(r#".stereo-container[role="button"]:not([aria-disabled="true"]):not([disabled])"#),
		limits: limits(&page.root_element().text().collect::<String>()).filter(|_| kind == Kind::FmDx),
	})
}

impl Page {
	/// What the decoder will be given.
	pub(crate) fn hint(&self) -> &'static str {
		if self.kind == Kind::FmDx { "mp3" } else { "wav" }
	}

	/// The receiver's name, asked of it where its page does not say; its host when it has none.
	pub(crate) async fn name(&self, client: &Client) -> String {
		let asked = async {
			match self.kind {
				Kind::FmDx => None,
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
			.or_else(|| last.get(KIWI).copied().filter(|_| self.kind == Kind::Kiwi))
	}
}

fn failed(text: &str) -> CoreError {
	CoreError::Http(text.into())
}

pub(crate) type Socket = WebSocketStream<reqwest::Upgraded>;

/// A WebSocket over the shared client, so certificates and redirects behave as for any stream.
async fn socket(client: &Client, base: &Url, path: &str) -> Result<Socket> {
	let url = base.join(path).map_err(|_| failed("Unreachable"))?;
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
		.map_err(|_| failed("No data"))?
		.map_err(crate::net::http_err)?;
	let accepted = response.headers().get("sec-websocket-accept")
		.is_some_and(|a| a.as_bytes() == derive_accept_key(key.as_bytes()).as_bytes());
	if response.status().as_u16() != 101 || !accepted {
		return Err(failed(&format!("HTTP {}", response.status().as_u16())));
	}
	let upgraded = response.upgrade().await.map_err(crate::net::http_err)?;
	let limits = WebSocketConfig::default().max_message_size(Some(MAX_MESSAGE));
	Ok(WebSocketStream::from_raw_socket(upgraded, Role::Client, Some(limits)).await)
}

pub(crate) async fn say(socket: &mut Socket, text: impl Into<String>) -> Result<()> {
	timeout(CONNECT, socket.send(Message::text(text.into()))).await
		.ok()
		.and_then(|sent| sent.ok())
		.ok_or_else(|| failed("No data"))
}

/// The next message; an error once the receiver closed.
pub(crate) fn message(
	read: Option<std::result::Result<Message, tokio_tungstenite::tungstenite::Error>>,
) -> Result<Message> {
	match read {
		Some(Ok(Message::Close(_))) | None => Err(failed("No data")),
		Some(Ok(m)) => Ok(m),
		Some(Err(_)) => Err(failed("Unreachable")),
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
	remember(&station_url);
	match page.kind {
		Kind::FmDx => fm_dx(&client, &page, &station_url, &tx, &titles).await,
		Kind::Kiwi => kiwi(&client, &page, &station_url, &tx, &titles).await,
		Kind::OpenWebRx => open_web_rx(&client, &page, &station_url, &tx, &titles).await,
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
	let (session, commands) = Registered::new(station_url, State {
		low_hz,
		high_hz,
		..State::new(Kind::FmDx, page.link_base(station_url))
	});
	let listen = async {
		let mut heard = Instant::now();
		loop {
			let left = STALL.saturating_sub(heard.elapsed());
			let read = timeout(left, audio.next()).await.map_err(|_| failed("No data"))?;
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
		() = fm_dx_state(client, page, &session, commands, titles) => Ok(()),
		() = fm_dx_place(client, page, &session) => Ok(()),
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
	session: &Registered,
	mut commands: mpsc::UnboundedReceiver<Change>,
	titles: &Sender<Option<String>>,
) {
	let Ok(api) = page.base.join("api") else {
		return std::future::pending().await;
	};
	let mut control = socket(client, &page.base, "text").await.ok();
	let mut latest = None;
	let mut due = tokio::time::Instant::now();
	// What was asked for last, and how many more answers may still show the old state.
	let mut asked: Option<(Option<u64>, Option<bool>, u32)> = None;
	let (mut before, mut said) = (String::new(), String::new());
	loop {
		tokio::select! {
			Some(first) = commands.recv() => {
				sleep(FM_GATHER).await;
				let (mut tune, mut mono) = (None, None);
				let mut next = Some(first);
				while let Some(change) = next {
					match change {
						Change::Tune { hz, .. } => tune = Some(hz),
						Change::Mono(on) => mono = Some(on),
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
					Ok::<_, CoreError>(())
				};
				let lost = sent.await.is_err();
				if lost {
					control = None;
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
					Ok(Some(now)) if !now["freq"].is_null() => latest = Some(now),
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
		let Some(hz) = number(&now["freq"]).and_then(|f| hz_of(&f.to_string(), 1_000_000)) else {
			continue;
		};
		let title = {
			let mut state = session.0.lock();
			state.hz = hz;
			state.signal = number(&now["sig"]).map(|s| s.round() as i32);
			state.station = sender(&now);
			state.others = number(&now["users"]).map(|n| (n as u32).saturating_sub(control.is_some().into()));
			state.tunable = page.guests_tune;
			state.mono = forced_mono(&now).filter(|_| page.guests_tune && page.guests_mono);
			asked = asked.and_then(|(want, mono, left)| {
				let waiting = want.is_some_and(|w| w != hz) || mono.is_some_and(|m| state.mono != Some(m));
				state.refused = waiting && left == 0;
				(waiting && left > 0).then(|| (want, mono, left - 1))
			});
			state.waiting = asked.is_some();
			rds_text(&now).unwrap_or_else(|| match &state.station {
				Some(name) => format!("{}, {name}", state.describe()),
				None => state.describe(),
			})
		};
		// Twice the same before it is said: weak RDS arrives in pieces, and some stations scroll
		// words through their name.
		if title == before && title != said {
			said.clone_from(&title);
			let _ = titles.send(Some(title.clone()));
		}
		before = title;
	}
}

/// A JSON number, or one in a string.
fn number(value: &Value) -> Option<f64> {
	value.as_f64().or_else(|| value.as_str()?.trim().parse().ok())
}

/// Whether the receiver is held to mono: `true`, `1` or `"1"`, by version.
fn forced_mono(state: &Value) -> Option<bool> {
	let value = &state["stForced"];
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
	let found = Some(&state["txInfo"]).filter(|_| state["pi"].as_str().is_some_and(|pi| pi != "?"));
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
		return Err(failed("Receiver offline"));
	}
	// The owner's number of slots for programs other than its web page.
	if count("ext_api").unwrap_or(0) == 0 {
		return Err(failed("Receiver open only on its website"));
	}
	if let (Some(users), Some(max)) = (count("users"), count("users_max"))
		&& users >= max
	{
		return Err(failed("Receiver full"));
	}
	let band = field("bands").and_then(|b| b.split_once('-'))
		.and_then(|(low, high)| Some((low.parse::<u64>().ok()?, high.parse::<u64>().ok()?)))
		.filter(|(low, high)| low < high)
		.ok_or_else(|| failed("Bad reply"))?;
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

async fn kiwi(
	client: &Client,
	page: &Page,
	station_url: &str,
	tx: &Sender<Bytes>,
	titles: &Sender<Option<String>>,
) -> Result<()> {
	let status = page.base.join("status").map_err(|_| failed("Unreachable"))?;
	let status = crate::net::get_bytes(client, status.as_str()).await?;
	let status = kiwi_status(&String::from_utf8_lossy(&status))?;
	let mut tuning = page.first_tuning(station_url)
		.filter(|t| (status.low_hz..=status.high_hz).contains(&t.hz))
		.unwrap_or_else(|| Tuning::new(
			KIWI_START_HZ.clamp(status.low_hz, status.high_hz),
			Some(&KIWI_MODES[0]),
		));
	let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis());
	let mut ws = socket(client, &page.base, &format!("{now}/SND")).await?;
	say(&mut ws, "SET auth t=kiwi p=#").await?;
	say(&mut ws, "SET ident_user=BlindRadio").await?;
	say(&mut ws, "SET compression=0").await?;
	let (session, mut commands) = Registered::new(station_url, State {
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
							"badp" => return Err(failed("Receiver needs a password")),
							"too_busy" => return Err(failed("Receiver full")),
							"down" | "redirect" | "inactivity_timeout" | "kiwi_tlimit" => return Err(failed(OVER)),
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
						say(&mut ws, kiwi_tune(tuning, status.offset)).await?;
						let _ = titles.send(Some(session.tuned(station_url, tuning)));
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
					say(&mut ws, kiwi_tune(tuning, status.offset)).await?;
					let _ = titles.send(Some(session.tuned(station_url, tuning)));
				}
			}
			_ = keepalive.tick() => {
				if heard.elapsed() > STALL {
					return Err(failed("No data"));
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

/// IMA ADPCM with a `SYNC` marker and fresh state every 1001 bytes.
#[derive(Default)]
struct Adpcm {
	marker: usize,
	state: Vec<u8>,
	left: usize,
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

	fn decode(&mut self, bytes: &[u8]) -> Vec<i16> {
		let mut out = Vec::with_capacity(bytes.len() * 2);
		for &b in bytes {
			if self.left > 0 {
				out.push(self.nibble(b & 15));
				out.push(self.nibble(b >> 4));
				self.left -= 1;
			} else if self.marker == 4 {
				self.state.push(b);
				if let [a, b, c, d] = self.state[..] {
					self.index = i32::from(i16::from_le_bytes([a, b])).clamp(0, 88);
					self.sample = i32::from(i16::from_le_bytes([c, d]));
					self.state.clear();
					(self.marker, self.left) = (0, Self::RUN);
				}
			} else if b == b"SYNC"[self.marker] {
				self.marker += 1;
			} else {
				self.marker = usize::from(b == b'S');
			}
		}
		out
	}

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
}

impl WebRxBand {
	/// Takes in a `config` message, which can hold only what changed. True when the band moved.
	fn update(&mut self, config: &Value) -> bool {
		let before = (self.center, self.span);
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
		before != (self.center, self.span)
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
		let command = json!({"type": "dspcontrol", "params": {
			"mod": mode.id,
			"offset_freq": offset,
			"low_cut": low,
			"high_cut": high,
			"squelch_level": to.squelch.unwrap_or(-150),
			"secondary_mod": to.decoder.map_or(Value::Bool(false), |d| d.id.into()),
			"secondary_offset_freq": to.tone,
		}});
		(to.hz, to.mode) = (self.center.saturating_add_signed(offset), Some(mode));
		(to, command.to_string())
	}
}

async fn open_web_rx(
	client: &Client,
	page: &Page,
	station_url: &str,
	tx: &Sender<Bytes>,
	titles: &Sender<Option<String>>,
) -> Result<()> {
	let mut ws = socket(client, &page.base, "ws/").await?;
	say(&mut ws, "SERVER DE CLIENT client=BlindRadio type=receiver").await?;
	say(&mut ws, json!({"type": "connectionproperties", "params": {
		"output_rate": WEBRX_RATE,
		"hd_output_rate": WEBRX_RATE,
	}}).to_string()).await?;
	let mut band = WebRxBand::default();
	let (session, mut commands) = Registered::new(
		station_url,
		State::new(Kind::OpenWebRx, page.link_base(station_url)),
	);
	let mut tuning = band.start();
	let (mut normal, mut hd) = (Adpcm::default(), Adpcm::default());
	let mut check = tokio::time::interval(KIWI_KEEPALIVE);
	let mut heard = Instant::now();
	let mut playing = false;
	loop {
		tokio::select! {
			read = ws.next() => match message(read)? {
				Message::Text(text) => {
					let Ok(said) = serde_json::from_str::<Value>(&text) else {
						continue;
					};
					let value = &said["value"];
					match said["type"].as_str() {
						// The decoder could not run; the sound goes on.
						Some("demodulator_error") if tuning.decoder.is_some() => {
							tuning.take(Change::Decoder(None));
							let (_, command) = band.tune(tuning);
							say(&mut ws, command).await?;
							session.tuned(station_url, tuning);
							session.0.lock().refused = true;
						}
						Some("modes") => {
							let offered = value.as_array().into_iter().flatten().filter_map(Decoder::read).collect();
							session.0.lock().decoders = offered;
						}
						// Text. Tables from other decoders come under this name too.
						Some("secondary_demod") => if let Some(text) = value.as_str().filter(|_| tuning.decoder.is_some()) {
							session.0.lock().read(text);
						},
						Some("backoff") if said["reason"].as_str().is_some_and(|r| r.contains("clients")) => {
							return Err(failed("Receiver full"));
						}
						Some("backoff" | "sdr_error" | "demodulator_error") => {
							return Err(failed("Receiver unavailable"));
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
							let wanted = page.first_tuning(station_url)
								.filter(|t| (band.low()..=band.high()).contains(&t.hz))
								.unwrap_or_else(|| band.start());
							let command;
							(tuning, command) = band.tune(wanted);
							{
								let mut state = session.0.lock();
								(state.low_hz, state.high_hz, state.tunable) = (band.low(), band.high(), true);
							}
							say(&mut ws, command).await?;
							if !playing {
								say(&mut ws, r#"{"type":"dspcontrol","action":"start"}"#).await?;
								playing = true;
								if !send(tx, wav_header(WEBRX_RATE)).await {
									return Ok(());
								}
							}
							let _ = titles.send(Some(session.tuned(station_url, tuning)));
						}
						_ => {}
					}
				}
				Message::Binary(bytes) if playing => {
					let codec = match bytes.first() {
						Some(2) => &mut normal,
						Some(4) => &mut hd,
						_ => continue,
					};
					let samples = if band.adpcm == Some(true) {
						codec.decode(&bytes[1..])
					} else {
						bytes[1..].as_chunks::<2>().0.iter().map(|s| i16::from_le_bytes(*s)).collect()
					};
					heard = Instant::now();
					let sound: Vec<u8> = samples.into_iter()
						.flat_map(|s| { let [a, b] = s.to_le_bytes(); [a, b, a, b] })
						.collect();
					if !sound.is_empty() && !send(tx, sound.into()).await {
						return Ok(());
					}
				}
				_ => {}
			},
			Some(first) = commands.recv() => {
				let command;
				(tuning, command) = band.tune(changed(tuning, first, &mut commands));
				say(&mut ws, command).await?;
				let _ = titles.send(Some(session.tuned(station_url, tuning)));
			}
			_ = check.tick() => {
				if heard.elapsed() > STALL {
					return Err(failed("No data"));
				}
			}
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
		assert_eq!(state(Kind::FmDx, 98_500_000, None, 64_000_000, 108_000_000).link(), None);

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
		let mut codec = Adpcm::default();
		assert!(codec.decode(b"junkSY").is_empty());
		assert!(codec.decode(&[b'N', b'C', 0, 0, 100]).is_empty());
		// Low nibble first: code 0 adds nothing at step 7, code 7 adds 7 + 3 + 1.
		assert_eq!(codec.decode(&[0, 0x70]), [100, 111]);
		assert_eq!(codec.left, Adpcm::RUN - 1);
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
