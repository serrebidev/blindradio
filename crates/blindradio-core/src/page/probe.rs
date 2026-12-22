use bytes::{Bytes, BytesMut};
use crossbeam_channel::Sender;
use std::future::Future;

use crate::decode::{Decoder, byte_pipe};
use crate::hls::{TsDemux, looks_like_ts};
use crate::net::Opened;
use crate::station::known;
use crate::stream::{Icy, ext_hint, send};

use super::Sound;

const MAX_AUDIO_BYTES: usize = 256 * 1024;

pub(super) async fn opened(
	client: &reqwest::Client,
	opened: Opened,
	allow_local: bool,
) -> Option<Sound> {
	let (response, head) = match opened {
		Opened::Audio { response, head, .. } => (response, head),
		// Its page is proof enough; listening would take one of its few slots.
		Opened::Receiver(page) => {
			return Some(Sound {
				name: Some(page.name(client).await),
				codec: Some(page.kind.label().into()),
				..Sound::default()
			});
		}
		Opened::Hls {
			playlist_url,
			playlist,
		} => {
			decoded(None, |tx| async move {
				let _ = crate::hls::probe(client.clone(), playlist_url, playlist, tx, allow_local)
					.await;
			})
			.await?;
			return Some(Sound {
				codec: Some("HLS".into()),
				..Sound::default()
			});
		}
	};
	let header = |name: &str| {
		response
			.headers()
			.get(name)
			.and_then(|v| v.to_str().ok())
			.and_then(known)
	};
	let kind = header("content-type")
		.unwrap_or_default()
		.to_ascii_lowercase();
	let name = header("icy-name").filter(|n| !n.eq_ignore_ascii_case("no name"));
	let positive = |s: &str| {
		s.split(',')
			.next()?
			.trim()
			.parse::<u32>()
			.ok()
			.filter(|&n| n > 0)
	};
	let bitrate_kbps = header("icy-br").as_deref().and_then(positive);
	let metaint = header("icy-metaint")
		.as_deref()
		.and_then(positive)
		.map(|n| n as usize);
	let is_ts = kind.starts_with("video/mp2t");
	let codec = decoded(ext_hint(&kind), move |tx| {
		audio(response, head, is_ts, metaint, tx)
	})
	.await?;
	Some(Sound {
		name,
		codec: Some(codec.to_string()),
		bitrate_kbps,
	})
}

/// Dropping the pump closes the pipe, including when the caller times out mid-probe.
async fn decoded<T: Future<Output = ()>>(
	hint: Option<&'static str>,
	pump: impl FnOnce(Sender<Bytes>) -> T,
) -> Option<&'static str> {
	let (tx, reader) = byte_pipe();
	let mut decoder = tokio::task::spawn_blocking(move || {
		Some(Decoder::new(Box::new(reader), hint).ok()?.codec())
	});
	tokio::select! {
		result = &mut decoder => result.ok().flatten(),
		() = pump(tx) => decoder.await.ok().flatten(),
	}
}

async fn audio(
	mut response: reqwest::Response,
	first: Bytes,
	is_ts: bool,
	metaint: Option<usize>,
	tx: Sender<Bytes>,
) {
	// Even an unlabelled TS stream can have its sync bytes spread across HTTP chunks.
	let mut lead = BytesMut::from(&first[..first.len().min(MAX_AUDIO_BYTES)]);
	while lead.len() < 564 && !is_ts {
		let Ok(Some(chunk)) = response.chunk().await else {
			break;
		};
		lead.extend_from_slice(&chunk[..chunk.len().min(MAX_AUDIO_BYTES - lead.len())]);
	}
	let mut chunk = lead.freeze();
	let mut ts = (is_ts || looks_like_ts(&chunk)).then(TsDemux::default);
	let mut icy = metaint.map(Icy::new);
	let mut remaining = MAX_AUDIO_BYTES;
	let mut frames = Vec::new();
	let mut titles = Vec::new();
	loop {
		let count = chunk.len().min(remaining);
		chunk.truncate(count);
		remaining -= count;
		if let Some(ts) = &mut ts {
			let audio = ts.feed(&chunk);
			if ts.no_audio() {
				break;
			}
			if !audio.is_empty() {
				frames.push(audio.into());
			}
		} else if let Some(icy) = &mut icy {
			icy.feed(chunk, &mut frames, &mut titles);
			titles.clear();
		} else if !chunk.is_empty() {
			frames.push(chunk);
		}
		for frame in frames.drain(..) {
			if !send(&tx, frame).await {
				return;
			}
		}
		if remaining == 0 {
			break;
		}
		let Ok(Some(next)) = response.chunk().await else {
			break;
		};
		chunk = next;
	}
}
