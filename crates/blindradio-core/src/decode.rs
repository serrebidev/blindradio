use parking_lot::Mutex;
use std::collections::VecDeque;
use std::io::Read;
use std::sync::{Arc, LazyLock};

use bytes::{Buf, Bytes};
use crossbeam_channel::{Receiver, Sender};
use symphonia::core::codecs::audio::{AudioDecoder, AudioDecoderOptions};
use symphonia::core::codecs::registry::CodecRegistry;
use symphonia::core::common::Tier;
use symphonia::core::errors::Error;
use symphonia::core::formats::probe::{Hint, Probe};
use symphonia::core::formats::{FormatOptions, FormatReader, TrackType};
use symphonia::core::io::{MediaSourceStream, ReadOnlySource};
use symphonia::core::meta::{MetadataOptions, Tag};

use crate::{CoreError, Result};

/// Back-to-back unsupported packets tolerated after first audio before the stream counts as unsupported.
const MAX_UNSUPPORTED_RUN: u32 = 4096;

#[derive(Default)]
struct SourceBytes {
	read: u64,
	taken: u64,
	bytes: VecDeque<u8>,
}

struct SourceReader {
	reader: Box<dyn Read + Send + Sync>,
	source: Arc<Mutex<SourceBytes>>,
}

impl Read for SourceReader {
	fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
		// Bound demuxer read-ahead so source-byte timing stays close to PCM.
		let limit = out.len().min(512);
		let n = self.reader.read(&mut out[..limit])?;
		let mut source = self.source.lock();
		source.bytes.extend(&out[..n]);
		source.read += n as u64;
		Ok(n)
	}
}

/// Blocking `Read` over chunks sent from the async network side.
pub struct ByteReader {
	rx: Receiver<Bytes>,
	chunk: Bytes,
}

pub fn byte_pipe() -> (Sender<Bytes>, ByteReader) {
	let (tx, rx) = crossbeam_channel::bounded(64);
	(
		tx,
		ByteReader {
			rx,
			chunk: Bytes::new(),
		},
	)
}

impl Read for ByteReader {
	fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
		while self.chunk.is_empty() {
			match self.rx.recv() {
				Ok(chunk) => self.chunk = chunk,
				Err(_) => return Ok(0),
			}
		}
		let n = buf.len().min(self.chunk.len());
		self.chunk.copy_to_slice(&mut buf[..n]);
		Ok(n)
	}
}

static PROBE: LazyLock<Probe> = LazyLock::new(|| {
	let mut probe = Probe::default();
	symphonia::default::register_enabled_formats(&mut probe);
	// Symphonia has no reader for a bare AC-3 stream; ours is in ac3.rs.
	probe.register_format::<crate::ac3::Ac3Reader<'_>>();
	probe
});

fn codecs() -> CodecRegistry {
	let mut codecs = CodecRegistry::new();
	symphonia::default::register_enabled_codecs(&mut codecs);
	// FDK handles HE-AAC (SBR/PS), which symphonia's native AAC decoder does not.
	codecs.register_audio_decoder_at_tier::<symphonia_adapter_fdk_aac::AacDecoder>(Tier::Preferred);
	codecs.register_audio_decoder::<symphonia_adapter_libopus::OpusDecoder>();
	// Symphonia has no Layer II decoder of its own; ours is in mp2.rs.
	codecs.register_audio_decoder::<crate::mp2::Mp2Decoder>();
	codecs.register_audio_decoder::<crate::ac3::Ac3Decoder>();
	codecs
}

fn no_data() -> CoreError {
	CoreError::Decode(patois::t("No data"))
}

fn decode_err(e: Error) -> CoreError {
	CoreError::Decode(e.to_string())
}

/// Audio decoded before its bitrate is worked out from the packets: long enough for a
/// variable-rate stream to settle, short enough that the status bar has it soon.
const MEASURE_SECS: f64 = 4.0;

/// What the playing stream is, for the status bar: codec, the bitrate the server declares
/// (ICY `icy-br`), else the one measured from its packets, sample rate and channels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StreamFormat {
	pub codec: String,
	pub bitrate_kbps: Option<u32>,
	pub sample_rate: u32,
	pub channels: u32,
	/// The container is a bare, self-synchronizing codec stream (MPEG
	/// audio, ADTS AAC), so a decoder can start at any chunk of it
	/// without the stream's opening headers: the encoded ring's replay
	/// and Original recording depend on it.
	pub replayable: bool,
}

impl StreamFormat {
	/// "MP3, 128 kbps, 44.1 kHz, stereo" — parts drop out when unknown.
	pub fn describe(&self) -> String {
		let mut out = self.codec.clone();
		if let Some(k) = self.bitrate_kbps {
			out += &format!(", {k} kbps");
		}
		if self.sample_rate > 0 {
			out += &format!(", {}", self.rate_label());
		}
		if let Some(channels) = self.channels_label() {
			out += &format!(", {channels}");
		}
		out
	}

	/// "44.1 kHz".
	pub fn rate_label(&self) -> String {
		format!("{} kHz", trim_rate(self.sample_rate))
	}

	/// "stereo"; `None` when not yet known.
	pub fn channels_label(&self) -> Option<String> {
		match self.channels {
			0 => None,
			1 => Some(patois::t("mono")),
			2 => Some(patois::t("stereo")),
			n => Some(patois::t("{n} channels").replace("{n}", &n.to_string())),
		}
	}
}

fn trim_rate(rate: u32) -> String {
	let s = format!("{:.1}", rate as f64 / 1000.0);
	s.strip_suffix(".0").map(str::to_string).unwrap_or(s)
}

/// The status-bar label for a codec id; unknown ids read as "Audio".
fn codec_label(id: symphonia::core::codecs::audio::AudioCodecId) -> &'static str {
	use symphonia::core::codecs::audio::well_known::*;
	match id {
		CODEC_ID_MP3 => "MP3",
		CODEC_ID_MP2 => "MP2",
		CODEC_ID_AAC => "AAC",
		CODEC_ID_VORBIS => "Vorbis",
		CODEC_ID_OPUS => "Opus",
		CODEC_ID_FLAC => "FLAC",
		CODEC_ID_ALAC => "ALAC",
		CODEC_ID_AC3 => "AC-3",
		CODEC_ID_EAC3 => "E-AC-3",
		CODEC_ID_PCM_S16LE => "PCM",
		_ => "Audio",
	}
}

pub struct Decoder {
	format: Box<dyn FormatReader>,
	codecs: CodecRegistry,
	decoder: Box<dyn AudioDecoder>,
	track_id: u32,
	rate: u32,
	codec: &'static str,
	channels: u32,
	scratch: Vec<f32>,
	first: Vec<f32>,
	source: Option<Arc<Mutex<SourceBytes>>>,
	source_ready: u64,
	/// The first Ogg tags have been read.
	title_read: bool,
	/// Coded bytes and the seconds of audio they made, container overhead excluded.
	packet_bytes: u64,
	packet_secs: f64,
}

/// `Artist - Title` from Vorbis comments, whose keys come in any case; the title alone without an
/// artist, nothing without a title.
fn title_from_tags<'a>(tags: impl Iterator<Item = &'a Tag> + Clone) -> Option<String> {
	let get = |key: &str| {
		tags.clone()
			.find(|t| t.raw.key.eq_ignore_ascii_case(key))
			.map(|t| t.raw.value.to_string())
			.filter(|v| !v.trim().is_empty())
	};
	let title = get("title")?;
	Some(match get("artist") {
		Some(artist) => format!("{artist} - {title}"),
		None => title,
	})
}

impl Decoder {
	pub fn new(reader: Box<dyn Read + Send + Sync>, ext_hint: Option<&str>) -> Result<Decoder> {
		Self::open(reader, ext_hint, false)
	}

	pub(crate) fn with_source(
		reader: Box<dyn Read + Send + Sync>,
		ext_hint: Option<&str>,
	) -> Result<Decoder> {
		Self::open(reader, ext_hint, true)
	}

	fn open(
		mut reader: Box<dyn Read + Send + Sync>,
		ext_hint: Option<&str>,
		track_source: bool,
	) -> Result<Decoder> {
		// One byte read up front tells an empty stream apart from an unrecognised one.
		let mut head = [0u8];
		if reader.read(&mut head)? == 0 {
			return Err(no_data());
		}
		let reader = Read::chain(std::io::Cursor::new(head), reader);
		let source = track_source.then(|| Arc::new(Mutex::new(SourceBytes::default())));
		let reader: Box<dyn Read + Send + Sync> = match &source {
			Some(source) => Box::new(SourceReader {
				reader: Box::new(reader),
				source: source.clone(),
			}),
			None => Box::new(reader),
		};
		let mss = MediaSourceStream::new(Box::new(ReadOnlySource::new(reader)), Default::default());
		let mut hint = Hint::new();
		if let Some(ext) = ext_hint {
			hint.with_extension(ext);
		}
		let format = PROBE
			.probe(
				&hint,
				mss,
				FormatOptions::default(),
				MetadataOptions::default(),
			)
			.map_err(|_| CoreError::Decode(patois::t("Unsupported format")))?;
		let codecs = codecs();
		let (decoder, track_id, codec) = open_track(format.as_ref(), &codecs)?;
		let mut dec = Decoder {
			format,
			codecs,
			decoder,
			track_id,
			rate: 0,
			codec,
			channels: 0,
			scratch: Vec::new(),
			first: Vec::new(),
			source,
			source_ready: 0,
			title_read: false,
			packet_bytes: 0,
			packet_secs: 0.0,
		};
		// Decode one packet now so sample_rate() is right before the caller sizes its resampler.
		let mut first = Vec::new();
		if !dec.next_stereo(&mut first)? {
			return Err(no_data());
		}
		dec.first = first;
		Ok(dec)
	}

	/// Rate of the audio last produced, read from each decoded buffer, so HE-AAC's SBR rate wins over the container's.
	/// It can change after a decoder reset (chained Ogg): re-read it after each `next_stereo`.
	pub fn sample_rate(&self) -> u32 {
		self.rate
	}

	/// The codec label ("MP3", "AAC", …) of the track being decoded.
	pub fn codec(&self) -> &'static str {
		self.codec
	}

	/// The stream can restart at an arbitrary byte: MPEG audio and ADTS
	/// resynchronize per frame, while Ogg, FLAC, MP4 and the rest need
	/// their opening headers, which a mid-ring chunk no longer has.
	pub fn replayable(&self) -> bool {
		use symphonia::core::formats::well_known::*;
		matches!(
			self.format.format_info().format,
			FORMAT_ID_MP1 | FORMAT_ID_MP2 | FORMAT_ID_MP3 | FORMAT_ID_ADTS
		)
	}

	/// A song title newly arrived in the stream's own tags. Ogg has no ICY: Icecast sends each song
	/// as a new chained stream with its Opus or Vorbis comments at the head. Only Ogg, because
	/// tags at the head of a stream in other containers name the encoder as often as the song.
	pub fn take_title(&mut self) -> Option<String> {
		use symphonia::core::formats::well_known::FORMAT_ID_OGG;
		if self.format.format_info().format != FORMAT_ID_OGG {
			return None;
		}
		let mut metadata = self.format.metadata();
		if self.title_read && metadata.is_latest() {
			return None;
		}
		self.title_read = true;
		let revision = metadata.skip_to_latest()?;
		let per_track = revision.per_track.iter().flat_map(|t| t.metadata.tags.iter());
		title_from_tags(revision.media.tags.iter().chain(per_track))
	}

	/// Channel count of the audio last produced; 0 before the first buffer.
	pub fn channels(&self) -> u32 {
		self.channels
	}

	/// The bitrate worked out from the packets decoded so far: HLS and many ICY servers
	/// declare none. `None` until enough audio has passed.
	pub fn measured_kbps(&self) -> Option<u32> {
		(self.packet_secs >= MEASURE_SECS)
			.then(|| (self.packet_bytes as f64 * 8.0 / self.packet_secs / 1000.0).round() as u32)
			.filter(|&kbps| kbps > 0)
	}

	/// Source bytes known to have passed the demuxer's read-ahead buffer.
	pub(crate) fn take_source_bytes(&mut self) -> Vec<u8> {
		let Some(source) = &self.source else {
			return Vec::new();
		};
		let mut source = source.lock();
		let n = (self.source_ready - source.taken) as usize;
		source.taken = self.source_ready;
		source.bytes.drain(..n).collect()
	}

	/// Appends one packet as interleaved stereo at `sample_rate()`; `false` at end of stream.
	pub fn next_stereo(&mut self, out: &mut Vec<f32>) -> Result<bool> {
		if !self.first.is_empty() {
			out.append(&mut self.first);
			return Ok(true);
		}
		let before = self.source.as_ref().map_or(0, |source| source.lock().read);
		let mut unsupported = 0;
		loop {
			let mut packet = match self.format.next_packet() {
				Ok(Some(p)) => p,
				Ok(None) => {
					self.source_ready = self.source.as_ref().map_or(0, |source| source.lock().read);
					return Ok(false);
				}
				Err(Error::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
					self.source_ready = self.source.as_ref().map_or(0, |source| source.lock().read);
					return Ok(false);
				}
				// Chained Ogg (a new logical stream per song on Icecast) needs a fresh decoder.
				Err(Error::ResetRequired) => {
					(self.decoder, self.track_id, self.codec) =
						open_track(self.format.as_ref(), &self.codecs)?;
					continue;
				}
				// Corrupt live data: the demuxer drops the bad header bytes and resyncs.
				Err(Error::DecodeError(_)) => continue,
				// A false ADTS sync can claim unsupported features; a genuinely unsupported
				// stream fails before its first packet, when no audio has been produced yet. A run of
				// them means the stream really changed to something unsupported (chained Ogg).
				Err(Error::Unsupported(_))
					if self.rate != 0 && unsupported < MAX_UNSUPPORTED_RUN =>
				{
					unsupported += 1;
					continue;
				}
				Err(e) => return Err(decode_err(e)),
			};
			if packet.track_id != self.track_id {
				continue;
			}
			// A station's opening ad can be a whole MP3 file whose header gives its length. The
			// demuxer marks all audio after that as padding, which would silence the live stream.
			if self.replayable() {
				packet.trim_end = Default::default();
			}
			let buf = match self.decoder.decode(&packet) {
				Ok(buf) => buf,
				Err(Error::DecodeError(_) | Error::IoError(_)) => continue,
				Err(e) => return Err(decode_err(e)),
			};
			if buf.frames() == 0 {
				continue;
			}
			self.rate = buf.spec().rate();
			self.packet_bytes += packet.data.len() as u64;
			self.packet_secs += buf.frames() as f64 / f64::from(self.rate);
			let channels = buf.spec().channels().count();
			self.channels = channels as u32;
			buf.copy_to_vec_interleaved(&mut self.scratch);
			match channels {
				1 => out.extend(self.scratch.iter().flat_map(|&s| [s, s])),
				2 => out.extend_from_slice(&self.scratch),
				// Planes are in symphonia's canonical order, front left and right first.
				n => out.extend(self.scratch.chunks_exact(n).flat_map(|f| [f[0], f[1]])),
			}
			if self
				.source
				.as_ref()
				.is_some_and(|source| source.lock().read > before)
			{
				// A refill proves all previously read bytes were demuxed;
				// publish them only after this packet's PCM is decoded too.
				self.source_ready = before;
			}
			return Ok(true);
		}
	}
}

fn open_track(
	format: &dyn FormatReader,
	codecs: &CodecRegistry,
) -> Result<(Box<dyn AudioDecoder>, u32, &'static str)> {
	let track = format
		.default_track(TrackType::Audio)
		.ok_or_else(|| CoreError::Decode(patois::t("No audio track")))?;
	let params = track
		.codec_params
		.as_ref()
		.and_then(|p| p.audio())
		.ok_or_else(|| CoreError::Decode(patois::t("No audio track")))?;
	let codec = codec_label(params.codec);
	let decoder = codecs
		.make_audio_decoder(params, &AudioDecoderOptions::default())
		.map_err(decode_err)?;
	Ok((decoder, track.id, codec))
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn tracked_source_waits_for_decoding_and_flushes_exact_bytes_at_eof() {
		let source = std::fs::read(format!(
			"{}/tests/fixtures/tone.mp3",
			env!("CARGO_MANIFEST_DIR")
		))
		.unwrap();
		let mut decoder =
			Decoder::with_source(Box::new(std::io::Cursor::new(source.clone())), Some("mp3"))
				.unwrap();
		let mut captured = Vec::new();
		let mut pcm = Vec::new();
		loop {
			let has_audio = decoder.next_stereo(&mut pcm).unwrap();
			captured.extend(decoder.take_source_bytes());
			if !has_audio {
				break;
			}
			// This five-second CBR fixture must not be released by probe/read-ahead.
			let decoded_ms = pcm.len() as u64 / 2 * 1000 / decoder.sample_rate() as u64;
			assert!(captured.len() <= source.len() * decoded_ms as usize / 5000 + 1024);
		}
		assert_eq!(captured, source);
	}

	#[test]
	fn bitrate_is_measured_from_the_packets() {
		let mut dec = Decoder::new(Box::new(fixture("tone.mp3")), Some("mp3")).unwrap();
		assert_eq!(dec.measured_kbps(), None, "one packet is too little to tell");
		let mut out = Vec::new();
		while dec.next_stereo(&mut out).unwrap() {}
		// Encoded at 64k; gapless trimming at a file's ends can tip it over by one.
		let kbps = dec.measured_kbps().unwrap();
		assert!((64..=65).contains(&kbps), "{kbps}");
	}

	fn fixture(name: &str) -> std::fs::File {
		let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
		std::fs::File::open(path).unwrap()
	}

	fn decode_all(reader: Box<dyn Read + Send + Sync>, ext: &str) -> (u32, Vec<f32>) {
		let mut dec = Decoder::new(reader, Some(ext)).unwrap();
		let mut out = Vec::new();
		while dec.next_stereo(&mut out).unwrap() {}
		(dec.sample_rate(), out)
	}

	fn peak(samples: impl Iterator<Item = f32>) -> f32 {
		samples.fold(0.0, |m, s| m.max(s.abs()))
	}

	#[test]
	fn decodes_each_fixture() {
		// Opus always decodes at 48 kHz whatever the encoder's input rate was.
		for (name, rate) in [
			("tone.mp3", 44100),
			("tone.aac", 44100),
			("tone.opus", 48000),
			("tone.ogg", 44100),
			("tone.flac", 44100),
		] {
			let ext = name.rsplit('.').next().unwrap();
			let (got_rate, out) = decode_all(Box::new(fixture(name)), ext);
			assert_eq!(got_rate, rate, "{name}");
			let frames = (out.len() / 2) as f64;
			let want = 5.0 * rate as f64;
			assert!(
				(frames - want).abs() <= want * 0.02,
				"{name}: {frames} frames"
			);
			assert!(peak(out.into_iter()) > 0.05, "{name}: silent");
		}
	}

	/// How strongly the samples of one channel hold `freq`, against their own total power: 1 is
	/// a pure tone, so a decoder that makes noise of it fails however loud it plays.
	fn tone_purity(samples: &[f32], rate: u32, freq: f32) -> f32 {
		let (mut re, mut im, mut power) = (0.0f32, 0.0f32, 0.0f32);
		for (i, &s) in samples.iter().enumerate() {
			let phase = std::f32::consts::TAU * freq * i as f32 / rate as f32;
			re += s * phase.cos();
			im += s * phase.sin();
			power += s * s;
		}
		2.0 * (re * re + im * im) / (samples.len() as f32 * power.max(f32::MIN_POSITIVE))
	}

	#[test]
	fn decodes_ac3_and_eac3_elementary_streams_to_the_tone_they_hold() {
		for (name, label) in [("tone.ac3", "AC-3"), ("tone.eac3", "E-AC-3")] {
			let dec = Decoder::new(Box::new(fixture(name)), None).unwrap();
			assert_eq!(dec.codec(), label, "{name}, found by its bytes alone");
			assert_eq!(dec.channels(), 2);
			assert!(!dec.replayable(), "{name}: a recording of it stays WAV");
			let (rate, out) = decode_all(Box::new(fixture(name)), "ac3");
			assert_eq!(rate, 48_000, "{name}");
			let frames = (out.len() / 2) as f32;
			assert!((frames - 3.0 * 48_000.0).abs() < 4_000.0, "{name}: {frames} frames");
			// Past the encoder's start-up, in the middle of the tone.
			let left: Vec<f32> = out.iter().step_by(2).copied().skip(9_600).take(96_000).collect();
			let purity = tone_purity(&left, rate, 440.0);
			assert!(purity > 0.99, "{name}: tone purity {purity}");
		}
	}

	#[test]
	fn ac3_downmix_keeps_the_centre_channel() {
		// The tone is on the centre only, as dialogue is: taking the front pair would be silence.
		// The 0.125 sine meets the downmix's centre gain and headroom, about 0.3 in all.
		let (rate, out) = decode_all(Box::new(fixture("center.ac3")), "ac3");
		let tail = &out[out.len() / 4..];
		for (side, channel) in [("left", 0), ("right", 1)] {
			let samples: Vec<f32> = tail.iter().skip(channel).step_by(2).copied().collect();
			assert!(peak(samples.iter().copied()) > 0.02, "{side}");
			let purity = tone_purity(&samples, rate, 440.0);
			assert!(purity > 0.9, "{side}: tone purity {purity}");
		}
	}

	#[test]
	fn chained_opus_reports_each_songs_tags_once() {
		let chain = [
			std::fs::read(format!("{}/tests/fixtures/song1.opus", env!("CARGO_MANIFEST_DIR")))
				.unwrap(),
			std::fs::read(format!("{}/tests/fixtures/song2.opus", env!("CARGO_MANIFEST_DIR")))
				.unwrap(),
		]
		.concat();
		let mut dec = Decoder::new(Box::new(std::io::Cursor::new(chain)), Some("ogg")).unwrap();
		let mut titles = Vec::new();
		let mut pcm = Vec::new();
		titles.extend(dec.take_title());
		while dec.next_stereo(&mut pcm).unwrap() {
			titles.extend(dec.take_title());
			pcm.clear();
		}
		assert_eq!(titles, ["Lucid - End Of Time", "Mara - Second Song"]);
	}

	#[test]
	fn only_ogg_tags_are_titles() {
		let mut dec = Decoder::new(Box::new(fixture("tone.mp3")), Some("mp3")).unwrap();
		let mut pcm = Vec::new();
		dec.next_stereo(&mut pcm).unwrap();
		assert_eq!(dec.take_title(), None);
	}

	#[test]
	fn decodes_mp2() {
		// Layer II has no symphonia decoder; stations serving it (BBC
		// relays among them) were refused as "unsupported audio codec".
		// The fixture is 20 frames of a stereo tone at 48 kHz, encoded
		// with oxideav-mp2's encoder.
		let (rate, out) = decode_all(Box::new(fixture("tone.mp2")), "mp3");
		assert_eq!(rate, 48000);
		assert_eq!(out.len() / 2, 20 * 1152);
		assert!(peak(out.into_iter()) > 0.05, "silent");
	}

	#[test]
	fn decode_mono_to_stereo() {
		let (rate, out) = decode_all(Box::new(fixture("mono22k.mp3")), "mp3");
		assert_eq!(rate, 22050);
		assert!(!out.is_empty());
		assert!(out.as_chunks::<2>().0.iter().all(|[l, r]| l == r));
	}

	#[test]
	fn decode_surround_takes_front_pair() {
		// The fixture has the tone on front left/right only; the other four channels are silent.
		let (rate, out) = decode_all(Box::new(fixture("surround.flac")), "flac");
		assert_eq!(rate, 48000);
		assert_eq!(out.len() / 2, 2 * 48000);
		assert!(peak(out.iter().step_by(2).copied()) > 0.05);
		assert!(peak(out.iter().skip(1).step_by(2).copied()) > 0.05);
	}

	#[test]
	fn audio_after_an_opening_mp3_file_plays() {
		// Its header claims five seconds, as an ad in front of a live stream does.
		let mut data = Vec::new();
		fixture("tone.mp3").read_to_end(&mut data).unwrap();
		assert!(data.windows(4).any(|w| w == b"Info" || w == b"Xing"));
		data.extend_from_within(..);
		let (rate, out) = decode_all(Box::new(std::io::Cursor::new(data)), "mp3");
		assert!(out.len() / 2 > 9 * rate as usize, "{} frames", out.len() / 2);
	}

	#[test]
	fn corrupt_bytes_are_skipped() {
		let mut data = Vec::new();
		fixture("tone.mp3").read_to_end(&mut data).unwrap();
		let mid = data.len() / 2;
		data[mid..mid + 2000].fill(0xAB);
		let (_, out) = decode_all(Box::new(std::io::Cursor::new(data)), "mp3");
		assert!(out.len() / 2 > 4 * 44100);
	}

	#[test]
	fn corrupt_adts_bytes_are_skipped() {
		let mut data = Vec::new();
		fixture("tone.aac").read_to_end(&mut data).unwrap();
		// False ADTS sync words: a forbidden sample rate (demuxer DecodeError), then a valid-looking
		// header claiming 4 raw data blocks (demuxer Unsupported).
		let third = data.len() / 3;
		for (at, pattern) in [
			(third, &[0xFF, 0xF1][..]),
			(2 * third, &[0xFF, 0xF1, 0x50, 0x80, 0x10, 0x1F, 0xFF][..]),
		] {
			for (b, p) in data[at..at + 1400].iter_mut().zip(pattern.iter().cycle()) {
				*b = *p;
			}
		}
		let (_, out) = decode_all(Box::new(std::io::Cursor::new(data)), "aac");
		assert!(out.len() / 2 > 4 * 44100, "{} frames", out.len() / 2);
	}

	#[test]
	fn decoder_reports_codec_channels_and_rate() {
		let dec = Decoder::new(Box::new(fixture("tone.mp3")), Some("mp3")).unwrap();
		assert_eq!(dec.codec(), "MP3");
		assert_eq!(dec.sample_rate(), 44100);
		assert_eq!(dec.channels(), 2);
		assert!(dec.replayable(), "MP3 resynchronizes anywhere");
		let dec = Decoder::new(Box::new(fixture("tone.aac")), Some("aac")).unwrap();
		assert!(dec.replayable(), "ADTS resynchronizes anywhere");
		let dec = Decoder::new(Box::new(fixture("tone.opus")), Some("opus")).unwrap();
		assert_eq!(dec.codec(), "Opus");
		assert!(!dec.replayable(), "Ogg needs its headers");
		let dec = Decoder::new(Box::new(fixture("tone.flac")), Some("flac")).unwrap();
		assert!(!dec.replayable(), "FLAC needs its header");
		let dec = Decoder::new(Box::new(fixture("mono22k.mp3")), Some("mp3")).unwrap();
		assert_eq!(dec.channels(), 1);
	}

	#[test]
	fn format_describe_drops_unknown_parts() {
		let f = StreamFormat {
			codec: "MP3".into(),
			bitrate_kbps: Some(128),
			sample_rate: 44100,
			channels: 2,
			replayable: true,
		};
		assert_eq!(f.describe(), "MP3, 128 kbps, 44.1 kHz, stereo");
		let f = StreamFormat {
			codec: "AAC".into(),
			bitrate_kbps: None,
			sample_rate: 48000,
			channels: 1,
			replayable: true,
		};
		assert_eq!(f.describe(), "AAC, 48 kHz, mono");
		let f = StreamFormat {
			codec: "Audio".into(),
			bitrate_kbps: None,
			sample_rate: 0,
			channels: 0,
			replayable: false,
		};
		assert_eq!(f.describe(), "Audio");
	}

	fn open_piped(data: &'static [u8]) -> Result<Decoder> {
		let (tx, reader) = byte_pipe();
		if !data.is_empty() {
			tx.send(Bytes::from_static(data)).unwrap();
		}
		drop(tx);
		Decoder::new(Box::new(reader), None)
	}

	#[test]
	fn garbage_then_eof_is_an_error() {
		for garbage in [&[0xFF; 100][..], &[0xAB; 100][..]] {
			assert!(matches!(open_piped(garbage), Err(CoreError::Decode(_))));
		}
		let Err(e) = open_piped(b"") else {
			panic!("empty stream opened")
		};
		assert_eq!(e.to_string(), "No data");
	}

	#[test]
	fn decodes_through_byte_pipe() {
		let (tx, reader) = byte_pipe();
		std::thread::spawn(move || {
			let mut data = Vec::new();
			fixture("tone.aac").read_to_end(&mut data).unwrap();
			for chunk in data.chunks(1500) {
				tx.send(Bytes::copy_from_slice(chunk)).unwrap();
			}
		});
		let (rate, out) = decode_all(Box::new(reader), "aac");
		assert_eq!(rate, 44100);
		assert!(out.len() / 2 > 4 * 44100);
	}

	#[test]
	fn byte_reader_eof_on_sender_drop() {
		let (tx, mut reader) = byte_pipe();
		tx.send(Bytes::from_static(b"ab")).unwrap();
		tx.send(Bytes::from_static(b"c")).unwrap();
		drop(tx);
		let mut got = Vec::new();
		reader.read_to_end(&mut got).unwrap();
		assert_eq!(got, b"abc");
	}
}
