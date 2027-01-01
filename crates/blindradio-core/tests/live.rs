//! Real stations over the network: `cargo test -p blindradio-core --test live -- --ignored`.

use std::sync::mpsc;
use std::time::{Duration, Instant};

use blindradio_core::Engine;
use blindradio_core::decode::Decoder;
use blindradio_core::net::{Opened, open};
use blindradio_core::station::Station;
use blindradio_core::stream::{StationStream, StreamEvent, start};

const FIRST_AUDIO: Duration = Duration::from_secs(3);

fn engine() -> Engine {
	// Saved on drop; a scratch path keeps the app's real cache out of it.
	Engine::new(
		&std::env::temp_dir().join("blindradio-no-such-dir/cache.json"),
		48_000,
	)
	.unwrap()
}

fn dev_stations() -> Vec<Station> {
	let json = std::fs::read(concat!(
		env!("CARGO_MANIFEST_DIR"),
		"/examples/stations.json"
	))
	.unwrap();
	serde_json::from_slice(&json).unwrap()
}

/// Starts `station` and waits for its first audio; `Err` holds the reason it did not come.
fn first_audio(engine: &Engine, station: &Station) -> Result<(StationStream, Duration), String> {
	let (tx, rx) = mpsc::channel();
	let started = Instant::now();
	let stream = start(
		station,
		&engine.ctx,
		Box::new(move |event| {
			let _ = tx.send(event);
		}),
	);
	loop {
		let left = FIRST_AUDIO.saturating_sub(started.elapsed());
		match rx.recv_timeout(left) {
			Ok(StreamEvent::FirstAudio) => return Ok((stream, started.elapsed())),
			Ok(StreamEvent::Failed(reason)) => return Err(reason),
			Ok(_) => {}
			Err(_) => return Err("no audio in 3 s".into()),
		}
	}
}

#[test]
#[ignore = "network"]
fn each_dev_station_produces_audio() {
	let engine = engine();
	let mut failed = Vec::new();
	for station in dev_stations() {
		match first_audio(&engine, &station) {
			Ok((_, took)) => println!("{} {} ms", station.name, took.as_millis()),
			Err(reason) => failed.push(format!("{}: {reason}", station.name)),
		}
	}
	assert!(failed.is_empty(), "{failed:#?}");
}

/// Through the real path, helpers included: `url` must be live now. May download about 62 MB.
fn live_page_plays(url: &str) {
	let engine = engine();
	let station: Station =
		serde_json::from_value(serde_json::json!({"id": "x", "name": "x", "url": url})).unwrap();
	let (tx, rx) = mpsc::channel();
	let _stream = start(
		&station,
		&engine.ctx,
		Box::new(move |event| {
			let _ = tx.send(event);
		}),
	);
	let started = Instant::now();
	while started.elapsed() < Duration::from_secs(300) {
		match rx.recv_timeout(Duration::from_secs(1)) {
			Ok(StreamEvent::FirstAudio) => {
				println!("{url} first audio {} ms", started.elapsed().as_millis());
				return;
			}
			Ok(StreamEvent::Failed(reason)) => panic!("{url}: {reason}"),
			Ok(StreamEvent::Title(title)) => println!("title {title:?}"),
			_ => {}
		}
	}
	panic!("{url}: no audio");
}

#[test]
#[ignore = "network"]
fn radio_record_priority_stations_play() {
	let network = blindradio_core::sources::networks::networks()
		.iter()
		.find(|network| network.slug == "radio-record")
		.unwrap();
	for slug in ["fut", "progr", "tm"] {
		let station = network.stations.iter().find(|s| s.slug == slug).unwrap();
		live_page_plays(&station.url);
	}
}

/// BBC Persian's YouTube stream, on the air around the clock.
#[test]
#[ignore = "network"]
fn a_youtube_live_link_plays() {
	live_page_plays("https://www.youtube.com/watch?v=bLAJZTSl2_Y");
}

#[test]
#[ignore = "network"]
fn reported_youtube_live_link_plays() {
	live_page_plays("https://www.youtube.com/watch?v=_raDh9nyXVo");
}

#[test]
#[ignore = "network"]
fn talksport_youtube_detects_and_plays() {
	let url = "https://www.youtube.com/watch?v=uLWEssCrXYc";
	let runtime = tokio::runtime::Runtime::new().unwrap();
	let stations = runtime
		.block_on(blindradio_core::page::detect(&blindradio_core::net::client(), url))
		.unwrap();
	assert_eq!(stations.len(), 1);
	assert_eq!(stations[0].url, url);
	println!("Detected {}", stations[0].name);
	live_page_plays(&stations[0].url);
}

/// The BBC network's own fMP4 audio of the same channel, no helpers involved.
#[test]
#[ignore = "network"]
fn bbc_persian_audio_plays() {
	live_page_plays(
		"https://vs-cmaf-pushb-ww-live.akamaized.net/x=4/i=urn:bbc:pips:service:bbc_persian_tv/t=3840/a=pa4/al=en-GB/ap=main/b=128000/main.fmp4.m3u8",
	);
}

/// Set `BLINDRADIO_TWITCH` to a channel that is live now.
#[test]
#[ignore = "network"]
fn a_twitch_live_link_plays() {
	let channel = std::env::var("BLINDRADIO_TWITCH").expect("BLINDRADIO_TWITCH");
	live_page_plays(&format!("https://www.twitch.tv/{channel}"));
}

/// WNYC bursts about 15 s on connect. Five seconds in, the jump to the buffer's start is five
/// seconds back: the burst is not behind live. Fails if the server stops bursting.
#[test]
#[ignore = "network"]
fn a_connect_burst_is_not_behind_live() {
	use blindradio_core::output::{MixerCmd, MixerCore};
	use blindradio_core::stream::Taps;
	use blindradio_core::timeshift::{ShiftBuffer, ShiftStatus};
	use std::sync::Arc;

	const RATE: u32 = 48_000;
	let engine = engine();
	let mut station = dev_stations().remove(0);
	station.id = "wnyc-burst".into();
	station.url = "http://fm939.wnyc.org/wnycfm".into();
	let buffer = Arc::new(ShiftBuffer::new(RATE, 1));
	let status = Arc::new(ShiftStatus::new());
	engine.ctx.taps.lock().insert(
		station.id.clone(),
		Taps {
			shift: Some(buffer.clone()),
			..Taps::default()
		},
	);
	let (stream, _) = first_audio(&engine, &station).unwrap();
	let mut mixer = MixerCore::new(RATE);
	mixer.handle(MixerCmd::SetActive {
		ring: Some(stream.ring.clone()),
		token: 1,
	});
	mixer.handle(MixerCmd::ShiftAttach {
		buffer: buffer.clone(),
		status: status.clone(),
	});
	// Real time, in 10 ms passes like the audio callback.
	let mut out = vec![0.0; RATE as usize / 100 * 2];
	let mut tick = |mixer: &mut MixerCore, passes: u32| {
		for _ in 0..passes {
			mixer.render(&mut out);
			std::thread::sleep(Duration::from_millis(10));
		}
	};
	let heard_from = Instant::now();
	while stream.ring.len_ms() == 0 && heard_from.elapsed() < FIRST_AUDIO {
		tick(&mut mixer, 1);
	}
	let played_from = Instant::now();
	tick(&mut mixer, 500);
	let played = played_from.elapsed().as_secs_f32();
	let received = buffer.buffered_seconds();
	let depth = status.depth_seconds(&buffer);
	println!("played {played:.1} s, received {received:.1} s, depth {depth:.1} s");
	assert!(received > played + 5.0, "the server no longer bursts: {received}");
	assert!((depth - played).abs() < 1.5, "depth {depth}, played {played}");
	mixer.handle(MixerCmd::ShiftSeek(i32::MIN));
	tick(&mut mixer, 5);
	let behind = status.behind_seconds(&buffer);
	println!("after the jump to the start: {behind:.1} s behind live");
	assert!((behind - played).abs() < 1.5, "behind {behind}, played {played}");
}

#[test]
#[ignore = "network"]
fn gzipped_hls_station_plays() {
	// RTP's CDN gzips this chunklist under any Accept-Encoding; it failed at once before gzip.
	let engine = engine();
	let station = dev_stations()
		.into_iter()
		.find(|s| s.id == "rtp-antena1-hls")
		.unwrap();
	first_audio(&engine, &station).unwrap();
}

#[test]
#[ignore = "network"]
fn hls_station_with_no_declared_bitrate_gets_a_measured_one() {
	let engine = engine();
	let station = dev_stations()
		.into_iter()
		.find(|s| s.id == "rtp-antena1-hls")
		.unwrap();
	let (tx, rx) = mpsc::channel();
	let _stream = start(
		&station,
		&engine.ctx,
		Box::new(move |event| {
			let _ = tx.send(event);
		}),
	);
	loop {
		match rx.recv_timeout(Duration::from_secs(20)).expect("a bitrate within 20 s") {
			StreamEvent::Format(format) if format.bitrate_kbps.is_some() => {
				println!("{}", format.describe());
				assert!((16..=512).contains(&format.bitrate_kbps.unwrap()));
				return;
			}
			StreamEvent::Failed(reason) => panic!("{reason}"),
			_ => {}
		}
	}
}

#[tokio::test]
#[ignore = "network"]
async fn detects_the_streams_of_real_pages() {
	let client = blindradio_core::net::client();
	let page = "https://somafm.com/groovesalad/";
	let found = blindradio_core::page::detect(&client, page).await.unwrap();
	for st in &found {
		println!("{} | {:?} | {}", st.name, st.info, st.url);
	}
	assert!(!found.is_empty(), "{page}");
}

#[tokio::test]
#[ignore = "network"]
async fn detects_triton_and_securenet_players() {
	let client = blindradio_core::net::client();
	for (page, host) in [
		("https://player.listenlive.co/34701", "playerservices.streamtheworld.com"),
		("https://streamdb9web.securenetsystems.net/cirruscontent/KCCR", "ice7.securenetsystems.net"),
	] {
		let found = blindradio_core::page::detect(&client, page).await.unwrap();
		for st in &found {
			println!("{} | {:?} | {}", st.name, st.info, st.url);
		}
		assert!(found.iter().any(|st| st.url.contains(host)), "{page}");
		assert!(!found.iter().any(|st| st.url.contains("playSessionID")), "{page}");
	}
}

#[tokio::test]
#[ignore = "network"]
async fn detects_iheart_station_sites_and_live_pages() {
	let client = blindradio_core::net::client();
	for (page, stream) in [
		("https://kube933.iheart.com/", "stream.revma.ihrhls.com/zc9346"),
		("https://z100.iheart.com/", "stream.revma.ihrhls.com/zc1469"),
		("https://www.iheart.com/live/z100-1469/", "stream.revma.ihrhls.com/zc1469"),
	] {
		let found = blindradio_core::page::detect(&client, page).await.unwrap();
		for st in &found {
			println!("{} | {:?} | {}", st.name, st.info, st.url);
		}
		assert!(!found.is_empty() && found.iter().all(|st| st.url.contains(stream)), "{page}");
	}
}

#[tokio::test]
#[ignore = "network"]
async fn detects_the_parsa_tv_player_frame() {
	let page = "https://www.parsatv.com/name=Shabakeh-3#irib";
	let found = blindradio_core::page::detect(&blindradio_core::net::client(), page).await.unwrap();
	for station in &found {
		println!("{} | {}", station.name, station.url);
	}
	assert!(found.iter().any(|station| station.details.codec.as_deref() == Some("HLS")));
}

#[tokio::test]
#[ignore = "network"]
async fn opens_directory_station_page_links() {
	use blindradio_core::net::{Opened, client, open};
	let client = client();
	for page in [
		"https://www.radio.net/s/wnyc",
		"https://tunein.com/radio/SerrebiRadio-s357750/",
		"https://zeno.fm/radio/serrebiradio/",
		"https://fr.streema.com/radios/SerrebiRadio.ca",
		"https://liveonlineradio.net/serrebiradio",
	] {
		let opened = tokio::time::timeout(Duration::from_secs(30), open(&client, page))
			.await.expect(page).unwrap_or_else(|e| panic!("{page}: {e}"));
		match opened {
			Opened::Audio { mut response, final_url, head } => {
				assert!(final_url != page, "{page}");
				assert!(!head.is_empty() || tokio::time::timeout(Duration::from_secs(10), response.chunk()).await.unwrap().unwrap().is_some(), "{page}: no audio");
				println!("{page}: {final_url}");
			}
			Opened::Hls { playlist_url, .. } => println!("{page}: {playlist_url}"),
			Opened::Receiver(_) => panic!("{page}: a receiver"),
		}
	}
}

#[test]
#[ignore = "network"]
fn opus_station_says_what_is_playing() {
	let engine = engine();
	let station = dev_stations()
		.into_iter()
		.find(|s| s.id == "serrebiradio-hd-opus")
		.unwrap();
	let (tx, rx) = mpsc::channel();
	let started = Instant::now();
	let _stream = start(
		&station,
		&engine.ctx,
		Box::new(move |event| {
			let _ = tx.send(event);
		}),
	);
	loop {
		let left = Duration::from_secs(10).saturating_sub(started.elapsed());
		match rx.recv_timeout(left).expect("a title within 10 s") {
			StreamEvent::Title(Some(title)) => {
				println!("{title} after {} ms", started.elapsed().as_millis());
				assert!(title.contains(" - "), "artist and title: {title}");
				return;
			}
			StreamEvent::Failed(reason) => panic!("{reason}"),
			_ => {}
		}
	}
}

#[test]
#[ignore = "network"]
fn he_aac_station_decodes() {
	let engine = engine();
	let station = dev_stations()
		.into_iter()
		.find(|s| s.id == "foxnews-heaac")
		.unwrap();
	first_audio(&engine, &station).unwrap();
	// SBR doubles the 22.05 kHz core rate; a decoder that ignored it would report 22050.
	let bytes = engine.rt.block_on(async {
		let Opened::Audio { mut response, .. } =
			open(&engine.ctx.client, &station.url).await.unwrap()
		else {
			panic!("expected audio");
		};
		let mut bytes = Vec::new();
		while bytes.len() < 64 * 1024 {
			bytes.extend_from_slice(&response.chunk().await.unwrap().unwrap());
		}
		bytes
	});
	let decoder = Decoder::new(Box::new(std::io::Cursor::new(bytes)), Some("aac")).unwrap();
	assert_eq!(decoder.sample_rate(), 44_100);
}

#[test]
#[ignore = "network"]
fn tunein_station_plays() {
	use blindradio_core::sources::Node;
	use blindradio_core::sources::tunein::TuneIn;
	let engine = engine();
	let t = TuneIn::new("https://opml.radiotime.com");
	// Drill from the location root, first folder at each level, until stations show up.
	let station = engine.rt.block_on(async {
		let mut id = "tunein".to_owned();
		for _ in 0..6 {
			let nodes = t.children(&engine.ctx.client, &id).await.unwrap();
			if let Some(Node::Station(s)) = nodes.iter().find(|n| matches!(n, Node::Station(_))) {
				return s.clone();
			}
			id = nodes
				.into_iter()
				.find_map(|n| match n {
					Node::Folder { id, .. } => Some(id),
					_ => None,
				})
				.expect("a folder or station");
		}
		panic!("no station found");
	});
	first_audio(&engine, &station).unwrap();
}

#[tokio::test]
#[ignore = "network"]
async fn live_search_jazz() {
	use blindradio_core::sources::{Endpoints, SearchQuery, Sources};
	use std::collections::HashSet;
	let sources = std::sync::Arc::new(Sources::new(blindradio_core::net::client(), Endpoints::default()));
	let found = sources
		.search(&SearchQuery {
			name: "jazz".into(),
			..Default::default()
		})
		.await;
	let dirs: HashSet<_> = found.iter().map(|s| s.source.label().into_owned()).collect();
	assert!(found.len() >= 20, "{} results", found.len());
	assert!(dirs.len() >= 3, "{dirs:?}");
}

#[tokio::test]
#[ignore = "network"]
async fn live_browse_each_root() {
	use blindradio_core::sources::{Endpoints, Node, Sources};
	let sources = std::sync::Arc::new(Sources::new(blindradio_core::net::client(), Endpoints::default()));
	for root in Sources::roots() {
		let Node::Folder { id, name } = root else {
			panic!("root is not a folder")
		};
		let kids = sources
			.children(&id, blindradio_core::sources::Sort::default())
			.await
			.unwrap_or_else(|e| panic!("{name}: {e}"));
		assert!(!kids.is_empty(), "{name} is empty");
	}
}
