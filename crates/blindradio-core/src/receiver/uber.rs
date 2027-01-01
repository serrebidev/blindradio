//! UberSDR: long wave to shortwave on a web server of its own, tuned per listener. It wants to be
//! asked first, then sends each stretch of samples as one zstd frame. The protocol is public; the
//! code here is written from how it behaves.

use super::*;
use crate::resample::Resampler;
use std::io::Read;

/// Its sound changes rate with the mode. What the decoder gets does not.
const RATE: u32 = 48_000;
/// A server takes only so many commands a second and refuses the rest.
const GATHER: Duration = Duration::from_millis(100);
const REFUSED_REST: Duration = Duration::from_millis(500);
/// How long the start waits for what the receiver says about itself.
const ABOUT: Duration = Duration::from_secs(3);
/// A message with all it can say about the sound, and one with the sound alone.
const FULL: [u8; 2] = *b"CP";
const SHORT: [u8; 2] = *b"MP";
const SHORT_HEADER: usize = 13;

/// Rate and channels, which only full messages carry.
type Format = (u32, usize);

/// Samples as stereo, and the level in dBFS where the message has it.
fn sound(packet: &[u8], format: &mut Option<Format>) -> Option<(Vec<f32>, Option<i32>)> {
	let word = |at: usize| packet.get(at..at + 4).and_then(|b| b.try_into().ok());
	let (header, level) = match *packet.first_chunk::<2>()? {
		FULL => {
			let channels = usize::from(*packet.get(24)?);
			let rate = u32::from_le_bytes(word(20)?);
			if !(8000..=192_000).contains(&rate) || !(1..=2).contains(&channels) {
				return None;
			}
			*format = Some((rate, channels));
			if packet[2] < 2 {
				(29, None)
			} else {
				let level = f32::from_le_bytes(word(25)?);
				// -999 and the like: nothing measured yet.
				(37, (-200.0..=50.0).contains(&level).then_some(level.round() as i32))
			}
		}
		SHORT => (SHORT_HEADER, None),
		_ => return None,
	};
	let (_, channels) = (*format)?;
	let samples = packet.get(header..)?.as_chunks::<2>().0;
	let mut out = Vec::with_capacity(samples.len() * 2 / channels);
	for s in samples {
		let s = f32::from(i16::from_be_bytes(*s)) / 32_768.0;
		out.extend(std::iter::repeat_n(s, 2 / channels));
	}
	Some((out, level))
}

fn unpacked(frame: &[u8]) -> Option<Vec<u8>> {
	let mut out = Vec::new();
	ruzstd::decoding::StreamingDecoder::new(frame).ok()?
		.take(MAX_MESSAGE as u64)
		.read_to_end(&mut out).ok()?;
	Some(out)
}

/// Asks to be let in as `id`: how long a listener may stay, where the owner set a limit.
async fn enter(client: &Client, base: &Url, id: &str) -> Result<std::result::Result<Option<Duration>, CoreError>> {
	let url = base.join("connection").map_err(|_| failed(patois::t("Unreachable")))?;
	let said: Value = client.post(url.clone())
		.header("User-Agent", crate::net::user_agent_for(url.as_str()))
		.timeout(CONNECT)
		.json(&json!({"user_session_id": id}))
		.send().await
		.map_err(crate::net::http_err)?
		.json().await
		.map_err(|_| failed(patois::t("Bad reply")))?;
	let Some(allowed) = said["allowed"].as_bool() else {
		return Err(failed(patois::t("Bad reply")));
	};
	if !allowed {
		let why = said["reason"].as_str().unwrap_or_default().to_lowercase();
		let full = ["maximum", "full", "limit", "too many"].iter().any(|w| why.contains(w));
		return Ok(Err(failed(patois::t(if full { crate::t("Receiver full") } else { crate::t("Receiver unavailable") }))));
	}
	Ok(Ok(said["max_session_time"].as_u64().filter(|s| *s > 0).map(Duration::from_secs)))
}

fn tune_message(to: Tuning) -> String {
	let mode = to.mode.unwrap_or(&UBER_MODES[0]);
	let (low, high) = to.cut(mode, Kind::Uber.limit(mode));
	json!({"type": "tune", "frequency": to.hz, "mode": mode.id, "bandwidthLow": low, "bandwidthHigh": high}).to_string()
}

pub(super) async fn run(
	client: &Client,
	page: &Page,
	station_url: &str,
	tx: &Sender<Bytes>,
	titles: &Sender<Option<String>>,
) -> Result<()> {
	let id = uuid::Uuid::new_v4().to_string();
	let mut page = page.clone();
	let stay = match enter(client, &page.base, &id).await {
		Ok(answer) => answer?,
		Err(e) => {
			page = moved(client, &page, station_url).await.ok_or(e)?;
			enter(client, &page.base, &id).await??
		}
	};
	let about: Value = match page.base.join("api/description") {
		Ok(url) => timeout(ABOUT, crate::net::get_json(client, url.as_str())).await
			.ok().and_then(|said| said.ok()).unwrap_or_default(),
		Err(_) => Value::Null,
	};
	let end = |key: &str, usual: u64| about["tuning_range"][key].as_u64().filter(|hz| *hz > 0).unwrap_or(usual);
	let (low_hz, high_hz) = (end("min_frequency", 10_000), end("max_frequency", 30_000_000));
	if low_hz >= high_hz {
		return Err(failed(patois::t("Bad reply")));
	}
	let american = number(&about["receiver"]["gps"]["lon"]).is_some_and(|l| (-170.0..-30.0).contains(&l));
	let mut tuning = page.first_tuning(station_url)
		.filter(|t| (low_hz..=high_hz).contains(&t.hz))
		.unwrap_or_else(|| Tuning::new(KIWI_START_HZ.clamp(low_hz, high_hz), Some(&UBER_MODES[0])));
	let mode = tuning.mode.unwrap_or(&UBER_MODES[0]);
	let (low, high) = tuning.cut(mode, Kind::Uber.limit(mode));
	let mut ws = socket(client, &page.base, &format!(
		"ws?frequency={}&mode={}&bandwidthLow={low}&bandwidthHigh={high}&format=pcm-zstd&version=2&user_session_id={id}",
		tuning.hz, mode.id,
	)).await?;
	let began = Instant::now();
	let (session, mut commands, posts) = Registered::new(station_url, State {
		low_hz,
		high_hz,
		tunable: true,
		am_channel: if american { 10_000 } else { 9000 },
		region: if american { 2 } else { 0 },
		..State::new(Kind::Uber, page.link_base(station_url))
	});
	let _ = titles.send(Some(session.tuned(station_url, tuning)));
	if !send(tx, wav_header(RATE)).await {
		return Ok(());
	}
	let mut keepalive = tokio::time::interval(KIWI_KEEPALIVE);
	let mut heard = Instant::now();
	let mut format = None;
	let mut resampler: Option<(u32, Resampler)> = None;
	let mut sent = tokio::time::Instant::now();
	let mut due: Option<tokio::time::Instant> = None;
	let chat = async {
		if about["chat_enabled"] != true {
			std::future::pending::<()>().await;
		}
		chat::follow(client, &page.base, &session, posts, Some(&id)).await;
	};
	tokio::pin!(chat);
	loop {
		tokio::select! {
			() = &mut chat => return Ok(()),
			read = ws.next() => {
				let Ok(read) = message(read) else {
					// The owner's time is up: coming back at once under another name would cheat them.
					let over = stay.is_some_and(|stay| began.elapsed() + CONNECT >= stay);
					return Err(failed(if over { super::over() } else { patois::t("No data") }));
				};
				match read {
					Message::Text(text) => {
						let said: Value = serde_json::from_str(&text).unwrap_or_default();
						if said["type"] != "error" {
							continue;
						}
						if said["status"] == 429 {
							due = Some(tokio::time::Instant::now() + REFUSED_REST);
						} else if said["error"].as_str().is_some_and(|e| e.contains("terminated")) {
							return Err(failed(super::over()));
						} else if format.is_none() {
							return Err(failed(patois::t("Receiver unavailable")));
						} else {
							session.0.lock().refused = true;
						}
					}
					Message::Binary(frame) => {
						let Some((samples, level)) = unpacked(&frame).and_then(|p| sound(&p, &mut format)) else {
							continue;
						};
						let Some((rate, _)) = format else { continue };
						heard = Instant::now();
						if level.is_some() {
							session.0.lock().signal = level;
						}
						if resampler.as_ref().is_none_or(|(of, _)| *of != rate) {
							resampler = Some((rate, Resampler::new(rate, RATE)));
						}
						let mut out = Vec::new();
						if let Some((_, resampler)) = &mut resampler {
							resampler.process(&samples, &mut out);
						}
						let bytes: Vec<u8> = out.iter()
							.flat_map(|s| ((s.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16).to_le_bytes())
							.collect();
						if !bytes.is_empty() && !send(tx, bytes.into()).await {
							return Ok(());
						}
					}
					_ => {}
				}
			}
			Some(first) = commands.recv() => {
				tuning = changed(tuning, first, &mut commands);
				due.get_or_insert(sent + GATHER);
			}
			() = tokio::time::sleep_until(due.unwrap_or(sent)), if due.is_some() => {
				(due, sent) = (None, tokio::time::Instant::now());
				let _ = titles.send(Some(session.tuned(station_url, tuning)));
				say(&mut ws, tune_message(tuning)).await?;
			}
			_ = keepalive.tick() => {
				if heard.elapsed() > STALL {
					return Err(failed(patois::t("No data")));
				}
				say(&mut ws, r#"{"type":"ping"}"#).await?;
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn full(version: u8, rate: u32, channels: u8, level: f32, samples: &[i16]) -> Vec<u8> {
		let mut p = [&FULL[..], &[version, 2], &[0; 16], &rate.to_le_bytes(), &[channels]].concat();
		if version >= 2 {
			p.extend(level.to_le_bytes());
			p.extend([0; 4]);
		}
		p.extend([0; 4]);
		p.extend(samples.iter().flat_map(|s| s.to_be_bytes()));
		p
	}

	#[test]
	fn messages_become_stereo() {
		let mut format = None;
		assert_eq!(sound(&[&SHORT[..], &[1; 13]].concat(), &mut format), None, "its rate is not known yet");
		let (samples, level) = sound(&full(2, 12_000, 1, -100.6, &[16_384, -16_384]), &mut format).unwrap();
		assert_eq!((samples, level, format), (vec![0.5, 0.5, -0.5, -0.5], Some(-101), Some((12_000, 1))));
		let short = [&SHORT[..], &[1; 11], &16_384i16.to_be_bytes()].concat();
		assert_eq!(sound(&short, &mut format), Some((vec![0.5, 0.5], None)));
		let (samples, level) = sound(&full(1, 24_000, 2, 0.0, &[16_384, 0]), &mut format).unwrap();
		assert_eq!((samples, level), (vec![0.5, 0.0], None));
		assert_eq!(sound(&full(2, 0, 1, 0.0, &[1]), &mut format), None);
		assert_eq!(sound(&full(2, 12_000, 1, 0.0, &[])[..30], &mut format), None, "cut short");
		assert_eq!(sound(b"", &mut format), None);
	}

	#[test]
	fn a_frame_unpacks() {
		// "BlindRadio" as one raw block, no checksum.
		let frame = [&[0x28, 0xb5, 0x2f, 0xfd, 0x20, 10, 0x51, 0, 0][..], b"BlindRadio"].concat();
		assert_eq!(unpacked(&frame).as_deref(), Some(&b"BlindRadio"[..]));
		assert_eq!(unpacked(b"no frame"), None);
	}

	#[test]
	fn tuning_names_its_filter() {
		let to = Tuning::new(7_100_000, Kind::Uber.mode("lsb"));
		let sent: Value = serde_json::from_str(&tune_message(to)).unwrap();
		assert_eq!(sent, json!({"type": "tune", "frequency": 7_100_000, "mode": "lsb", "bandwidthLow": -2700, "bandwidthHigh": -50}));
	}
}
