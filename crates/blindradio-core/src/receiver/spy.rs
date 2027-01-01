//! SpyServer: Airspy's own server, which sends raw radio samples over plain TCP. The FM is
//! demodulated here. Only the listener it gives control can move the radio; anyone else hears
//! what lies in the stretch that listener chose.

use super::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const VERSION: u32 = (2 << 24) | 1700;
const HEADER: usize = 20;
const MAX_BODY: usize = 1024 * 1024;
const HELLO: u32 = 0;
const SET: u32 = 2;
const STREAMING_MODE: u32 = 0;
const STREAMING: u32 = 1;
const IQ_FORMAT: u32 = 100;
const IQ_FREQUENCY: u32 = 101;
const IQ_DECIMATION: u32 = 102;
const IQ_GAIN: u32 = 103;
const U8: u32 = 1;
const I16: u32 = 2;
/// An FM station fits in this many samples a second.
const RATE: f64 = 180_000.0;
/// Where a radio starts that was on another band.
const START_HZ: u64 = 100_000_000;
/// The server lifts weak signals to fill its samples, and says by how much.
const AS_NEEDED: u32 = u32::MAX;

fn command(kind: u32, body: &[u8]) -> Vec<u8> {
	[&kind.to_le_bytes(), &(body.len() as u32).to_le_bytes(), body].concat()
}

fn set(setting: u32, value: u32) -> Vec<u8> {
	command(SET, &[setting.to_le_bytes(), value.to_le_bytes()].concat())
}

fn words<const N: usize>(body: &[u8]) -> Option<[u32; N]> {
	let words = body.as_chunks::<4>().0.get(..N)?;
	Some(std::array::from_fn(|i| u32::from_le_bytes(words[i])))
}

/// The radio, as it introduces itself.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Device {
	rate: f64,
	stages: u32,
	/// The least decimation it allows.
	least: u32,
	format: u32,
}

impl Device {
	fn read(body: &[u8]) -> Option<Device> {
		let w = words::<12>(body)?;
		let format = if w[11] == 0 { U8 } else { w[11] };
		(w[2] > 0 && w[4] < 32 && w[10] <= w[4] && matches!(format, U8 | I16))
			.then_some(Device { rate: f64::from(w[2]), stages: w[4], least: w[10], format })
	}

	/// The narrowest stream an FM station fits in, and its rate.
	fn decimation(&self) -> (u32, f64) {
		let rate = |d: u32| self.rate / f64::from(1u32 << d);
		let d = (self.least..=self.stages).rev().find(|d| rate(*d) >= RATE).unwrap_or(self.least);
		(d, rate(d))
	}
}

/// Who controls the radio, and what can be tuned.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Reach {
	hz: u64,
	low: u64,
	high: u64,
}

impl Reach {
	/// `None` where nothing of the FM band is in reach.
	fn read(body: &[u8]) -> Option<Reach> {
		let w = words::<9>(body)?;
		let (low, high) = (u64::from(w[5]).max(FM_LOW), u64::from(w[6]).min(FM_HIGH));
		(low <= high).then_some(Reach { hz: w[3].into(), low, high })
	}

	fn covers(&self, hz: u64) -> bool {
		(self.low..=self.high).contains(&hz)
	}
}

/// A low-pass filter's weights: a windowed sinc that adds up to 1.
fn low_pass(cutoff: f64, rate: f64, taps: usize) -> Vec<f32> {
	use std::f64::consts::PI;
	let middle = (taps - 1) as f64 / 2.0;
	let mut out: Vec<f64> = (0..taps)
		.map(|i| {
			let x = i as f64 - middle;
			let turn = 2.0 * PI * cutoff / rate;
			let sinc = if x == 0.0 { turn / PI } else { (turn * x).sin() / (PI * x) };
			sinc * (0.5 - 0.5 * (2.0 * PI * i as f64 / (taps - 1) as f64).cos())
		})
		.collect();
	let sum: f64 = out.iter().sum();
	out.iter_mut().for_each(|t| *t /= sum);
	out.into_iter().map(|t| t as f32).collect()
}

/// Keeps the last inputs a filter needs. Written twice, so a filter always sees one stretch.
struct Past {
	seen: Vec<f32>,
	at: usize,
}

impl Past {
	fn new(len: usize) -> Past {
		Past { seen: vec![0.0; len * 2], at: 0 }
	}

	fn push(&mut self, value: f32) {
		let len = self.seen.len() / 2;
		self.seen[self.at] = value;
		self.seen[self.at + len] = value;
		self.at = (self.at + 1) % len;
	}

	fn filtered(&self, taps: &[f32]) -> f32 {
		self.seen[self.at..].iter().zip(taps).map(|(s, t)| s * t).sum()
	}
}

/// Raw samples to stereo sound.
struct Fm {
	rate: f64,
	channel: Vec<f32>,
	i: Past,
	q: Past,
	last: (f32, f32),
	audio: Vec<f32>,
	sum: Past,
	difference: Past,
	/// The 19 kHz pilot: phase, its speed in radians a sample, and how well it is held.
	phase: f64,
	speed: f64,
	held: f64,
	every: usize,
	skip: usize,
	/// How fast the treble boost of the transmitter is undone.
	soften: f32,
	ears: [f32; 2],
}

impl Fm {
	const PILOT: f64 = 19_000.0;

	/// `american` is 75 microseconds of treble boost, the rest of the world has 50.
	fn new(rate: f64, american: bool) -> Fm {
		let every = ((rate / 48_000.0) as usize).max(1);
		let tau = if american { 75e-6 } else { 50e-6 };
		let channel = low_pass(90_000f64.min(rate * 0.45), rate, 41);
		// Steep enough to end between 15 kHz of sound and the pilot.
		let audio = low_pass(16_500.0, rate, (rate / 1200.0) as usize | 1);
		Fm {
			rate,
			i: Past::new(channel.len()),
			q: Past::new(channel.len()),
			channel,
			last: (0.0, 0.0),
			sum: Past::new(audio.len()),
			difference: Past::new(audio.len()),
			audio,
			phase: 0.0,
			speed: std::f64::consts::TAU * Fm::PILOT / rate,
			held: 0.0,
			every,
			skip: 0,
			soften: 1.0 - (-(every as f64) / (rate * tau)).exp() as f32,
			ears: [0.0; 2],
		}
	}

	fn sound_rate(&self) -> u32 {
		(self.rate / self.every as f64).round() as u32
	}

	/// The pilot is there: the sound is stereo.
	fn stereo(&self) -> bool {
		self.held > 0.02
	}

	fn sample(&mut self, i: f32, q: f32, out: &mut Vec<u8>) {
		use std::f64::consts::TAU;
		self.i.push(i);
		self.q.push(q);
		let (i, q) = (self.i.filtered(&self.channel), self.q.filtered(&self.channel));
		let (li, lq) = std::mem::replace(&mut self.last, (i, q));
		let turn = f64::from((q * li - i * lq).atan2(i * li + q * lq));
		// 1 is the full 75 kHz swing.
		let mpx = turn * self.rate / TAU / 75_000.0;

		let (sin, cos) = self.phase.sin_cos();
		let error = mpx * cos;
		let centre = TAU * Fm::PILOT / self.rate;
		self.speed = (self.speed + error * 1e-6).clamp(centre * 0.999, centre * 1.001);
		self.phase = (self.phase + self.speed + error * 2e-3) % TAU;
		self.held += (mpx * sin - self.held) * 20.0 / self.rate;

		self.sum.push(mpx as f32);
		// The pilot is a sine; the difference rides on twice its phase.
		self.difference.push((mpx * 2.0 * (2.0 * sin * cos)) as f32);
		self.skip += 1;
		if self.skip < self.every {
			return;
		}
		self.skip = 0;
		let sum = self.sum.filtered(&self.audio);
		let difference = if self.stereo() { self.difference.filtered(&self.audio) } else { 0.0 };
		for (ear, value) in self.ears.iter_mut().zip([sum + difference, sum - difference]) {
			*ear += (value - *ear) * self.soften;
			let loud = (*ear * 0.8).clamp(-1.0, 1.0) * f32::from(i16::MAX);
			out.extend((loud as i16).to_le_bytes());
		}
	}
}

struct Link {
	socket: TcpStream,
	unread: Vec<u8>,
}

impl Link {
	async fn open(url: &Url) -> Result<Link> {
		let host = url.host_str().ok_or_else(|| failed(patois::t("Unreachable")))?;
		let host = host.trim_matches(['[', ']']);
		let socket = timeout(CONNECT, TcpStream::connect((host, url.port().unwrap_or(5555)))).await
			.map_err(|_| failed(patois::t("No data")))?
			.map_err(|_| failed(patois::t("Unreachable")))?;
		let mut link = Link { socket, unread: Vec::new() };
		link.say(&command(HELLO, &[&VERSION.to_le_bytes()[..], b"BlindRadio"].concat())).await?;
		Ok(link)
	}

	async fn say(&mut self, bytes: &[u8]) -> Result<()> {
		timeout(CONNECT, self.socket.write_all(bytes)).await
			.ok()
			.and_then(|sent| sent.ok())
			.ok_or_else(|| failed(patois::t("No data")))
	}

	/// The next message: its type, the gain in dB the server added, and its body. Dropped
	/// halfway, it keeps what has arrived.
	async fn next(&mut self) -> Result<(u32, u32, Vec<u8>)> {
		loop {
			if let Some(head) = words::<5>(&self.unread) {
				let size = head[4] as usize;
				if size > MAX_BODY {
					return Err(failed(patois::t("Bad reply")));
				}
				if self.unread.len() >= HEADER + size {
					let rest = self.unread.split_off(HEADER + size);
					let mut message = std::mem::replace(&mut self.unread, rest);
					return Ok((head[1] & 0xffff, head[1] >> 16, message.split_off(HEADER)));
				}
			}
			match self.socket.read_buf(&mut self.unread).await {
				Ok(0) | Err(_) => return Err(failed(patois::t("No data"))),
				Ok(_) => {}
			}
		}
	}

	async fn greeted(&mut self) -> Result<(Device, Option<Reach>)> {
		let mut device = None;
		loop {
			match self.next().await? {
				(0, _, body) => device = Some(Device::read(&body).ok_or_else(|| failed(patois::t("Bad reply")))?),
				(1, _, body) => if let Some(device) = device {
					return Ok((device, Reach::read(&body)));
				},
				_ => {}
			}
		}
	}
}

/// Whether a server answers and has FM in reach now. Most of those listed as online do not.
pub(crate) async fn answers(url: &Url, within: Duration) -> bool {
	let asked = async { Link::open(url).await?.greeted().await };
	matches!(timeout(within, asked).await, Ok(Ok((_, Some(_)))))
}

pub(super) async fn run(
	page: &Page,
	station_url: &str,
	tx: &Sender<Bytes>,
	titles: &Sender<Option<String>>,
) -> Result<()> {
	let mut link = Link::open(&page.base).await?;
	let (device, reach) = timeout(CONNECT, link.greeted()).await.map_err(|_| failed(patois::t("No data")))??;
	let mut reach = reach.ok_or_else(|| failed(patois::t("Receiver in use on another band")))?;
	// Where the radio already is, unless this listener left it elsewhere.
	let hz = page.first_tuning(station_url).map(|t| t.hz)
		.into_iter().chain([reach.hz, START_HZ])
		.find(|hz| reach.covers(*hz))
		.unwrap_or(reach.low);
	let mut tuning = Tuning::new(hz, None);
	let american = Url::parse(station_url).is_ok_and(|u| u.fragment().is_some_and(|f| f.split(',').any(|p| p == AMERICAN)));
	let (session, mut commands, _) = Registered::new(station_url, State {
		low_hz: reach.low,
		high_hz: reach.high,
		tunable: true,
		region: if american { 2 } else { 0 },
		..State::new(Kind::SpyServer, page.link_base(station_url))
	});
	let (decimation, rate) = device.decimation();
	for (setting, value) in [
		(STREAMING_MODE, 1),
		(IQ_FORMAT, device.format),
		(IQ_DECIMATION, decimation),
		(IQ_GAIN, AS_NEEDED),
		(IQ_FREQUENCY, tuning.hz as u32),
		(STREAMING, 1),
	] {
		link.say(&set(setting, value)).await?;
	}
	let _ = titles.send(Some(session.tuned(station_url, tuning)));
	let mut fm = Fm::new(rate, american);
	if !send(tx, wav_header(fm.sound_rate())).await {
		return Ok(());
	}
	let mut check = tokio::time::interval(KIWI_KEEPALIVE);
	let mut heard = Instant::now();
	loop {
		tokio::select! {
			read = link.next() => {
				let (kind, added, body) = read?;
				let samples: Vec<f32> = match kind {
					1 => {
						// Whoever controls it can take the band away.
						reach = Reach::read(&body).ok_or_else(|| failed(patois::t("Receiver in use on another band")))?;
						if !reach.covers(tuning.hz) {
							tuning.hz = tuning.hz.clamp(reach.low, reach.high);
							link.say(&set(IQ_FREQUENCY, tuning.hz as u32)).await?;
							let _ = titles.send(Some(session.tuned(station_url, tuning)));
						}
						let mut state = session.0.lock();
						(state.low_hz, state.high_hz) = (reach.low, reach.high);
						continue;
					}
					100 => body.iter().map(|b| f32::from(*b) - 127.5).collect(),
					101 => body.as_chunks::<2>().0.iter().map(|s| f32::from(i16::from_le_bytes(*s)) / 256.0).collect(),
					_ => continue,
				};
				if samples.is_empty() {
					continue;
				}
				heard = Instant::now();
				let mean = samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32;
				let loud = (mean * 2.0).sqrt().max(0.1);
				let mut sound = Vec::with_capacity(samples.len() * 2);
				for s in samples.as_chunks::<2>().0 {
					fm.sample(s[0], s[1], &mut sound);
				}
				{
					let mut state = session.0.lock();
					state.signal = Some((20.0 * (loud / 127.0).log10() - added as f32).round() as i32);
					state.stereo = Some(fm.stereo());
				}
				if !send(tx, sound.into()).await {
					return Ok(());
				}
			}
			Some(first) = commands.recv() => {
				tuning = changed(tuning, first, &mut commands);
				link.say(&set(IQ_FREQUENCY, tuning.hz as u32)).await?;
				let _ = titles.send(Some(session.tuned(station_url, tuning)));
			}
			_ = check.tick() => {
				if heard.elapsed() > STALL {
					return Err(failed(patois::t("No data")));
				}
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::f64::consts::TAU;

	/// Strength of `hz` in one channel of 16-bit stereo sound.
	fn tone(sound: &[u8], rate: u32, ear: usize, hz: f64) -> f64 {
		let frames = sound.as_chunks::<4>().0;
		let frames = &frames[frames.len() / 2..];
		let (mut re, mut im) = (0.0, 0.0);
		for (n, f) in frames.iter().enumerate() {
			let s = f64::from(i16::from_le_bytes([f[ear * 2], f[ear * 2 + 1]])) / 32_768.0;
			let turn = TAU * hz * n as f64 / f64::from(rate);
			re += s * turn.cos();
			im += s * turn.sin();
		}
		2.0 * re.hypot(im) / frames.len() as f64
	}

	/// A station with 1 kHz on the left only.
	fn heard(rate: f64, pilot: f64) -> (Vec<u8>, Fm) {
		let mut fm = Fm::new(rate, false);
		let (mut out, mut phase) = (Vec::new(), 0.0f64);
		for n in 0..rate as usize {
			let t = n as f64 / rate;
			let left = 0.4 * (TAU * 1000.0 * t).sin();
			let stereo = if pilot > 0.0 { left * (TAU * 38_000.0 * t).sin() } else { 0.0 };
			let mpx = left + stereo + pilot * (TAU * 19_000.0 * t).sin();
			phase += TAU * 75_000.0 * mpx / rate;
			fm.sample(30.0 * phase.cos() as f32, 30.0 * phase.sin() as f32, &mut out);
		}
		(out, fm)
	}

	#[test]
	fn fm_plays_in_stereo_when_the_pilot_is_there() {
		for rate in [184_000.0, 250_000.0, 312_500.0] {
			let (sound, fm) = heard(rate, 0.1);
			let (left, right) = (tone(&sound, fm.sound_rate(), 0, 1000.0), tone(&sound, fm.sound_rate(), 1, 1000.0));
			assert!(fm.stereo() && left > 0.3 && right < left / 10.0, "{rate}: {left} {right}");
			assert!((45_000..=96_000).contains(&fm.sound_rate()), "{}", fm.sound_rate());
		}
		let (sound, fm) = heard(250_000.0, 0.0);
		let (left, right) = (tone(&sound, fm.sound_rate(), 0, 1000.0), tone(&sound, fm.sound_rate(), 1, 1000.0));
		assert!(!fm.stereo() && (left - right).abs() < 0.001 && left > 0.2, "{left} {right}");
	}

	#[test]
	fn the_stream_is_as_narrow_as_the_radio_allows() {
		let device = |rate: u32, stages: u32, least: u32, forced: u32| {
			let words = [1, 0, rate, 0, stages, 0, 0, 0, 0, 8, least, forced];
			Device::read(&words.iter().flat_map(|w: &u32| w.to_le_bytes()).collect::<Vec<_>>())
		};
		assert_eq!(device(10_000_000, 11, 0, 0).unwrap().decimation(), (5, 312_500.0));
		assert_eq!(device(2_400_000, 8, 4, 1).unwrap().decimation(), (4, 150_000.0), "it allows no more");
		assert_eq!(device(2_400_000, 8, 0, 4), None, "a format not read here");
		assert_eq!(device(2_400_000, 40, 0, 0), None);
	}

	#[test]
	fn only_the_fm_band_is_in_reach() {
		let reach = |low: u32, high: u32| {
			let words = [1, 0, 0, 98_000_000, 0, low, high, 0, 0];
			Reach::read(&words.iter().flat_map(|w: &u32| w.to_le_bytes()).collect::<Vec<_>>())
		};
		assert_eq!(reach(24_000_000, 1_700_000_000), Some(Reach { hz: 98_000_000, low: FM_LOW, high: FM_HIGH }));
		assert_eq!(reach(144_000_000, 146_000_000), None);
	}
}
