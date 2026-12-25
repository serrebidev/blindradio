//! Web receivers against a small server that speaks their protocols.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use blindradio_core::Engine;
use blindradio_core::receiver::{self, Change, State};
use blindradio_core::station::{Source, Station};
use blindradio_core::stream::{StationStream, start};
use futures_util::{SinkExt, StreamExt};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::Role;

const WAIT: Duration = Duration::from_secs(15);
const FM: &str = r#"<title>Hill - FM-DX Webserver</title><script src="js/3las/3las.js"></script>
	<button class="playbutton"></button><input id="commandinput">
	<div class="stereo-container" role="button"></div>"#;
const KIWI: &str = r#"<script src="kiwisdr.min.js"></script>"#;
const STATUS: &str = "status=active\noffline=no\nname=Hill\nusers=0\nusers_max=4\next_api=4\nbands=0-30000000\nfreq_offset=0\n";

/// What the receiver was told, and the FM frequency it is on.
#[derive(Default)]
struct Told {
	commands: Vec<String>,
	khz: u32,
	mono: bool,
	/// Control connections open now.
	users: u32,
}
type Shared = Arc<Mutex<Told>>;

async fn answer(mut sock: TcpStream, page: &'static str, told: Shared) -> Option<()> {
	let (mut head, mut byte) = (Vec::new(), [0u8]);
	while !head.ends_with(b"\r\n\r\n") {
		sock.read_exact(&mut byte).await.ok()?;
		head.push(byte[0]);
	}
	let head = String::from_utf8(head).ok()?;
	let path = head.split_whitespace().nth(1)?.to_owned();
	let key = head.lines().filter_map(|l| l.split_once(": "))
		.find(|(k, _)| k.eq_ignore_ascii_case("sec-websocket-key")).map(|(_, v)| v.trim());
	let Some(key) = key else {
		let (khz, mono, users) = { let told = told.lock().unwrap(); (told.khz, u8::from(told.mono), told.users + 2) };
		let (kind, body) = match path.as_str() {
			"/api" => ("application/json", format!(r#"{{"freq":"{:.3}","sig":"48.4","ps":" KISS ","rt0":"","rt1":"","stForced":"{mono}","users":{users}}}"#, f64::from(khz) / 1000.0)),
			"/status" => ("text/plain", STATUS.into()),
			_ => ("text/html", page.to_owned()),
		};
		let reply = format!("HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
		return sock.write_all(reply.as_bytes()).await.ok();
	};
	let reply = format!("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {}\r\n\r\n", derive_accept_key(key.as_bytes()));
	sock.write_all(reply.as_bytes()).await.ok()?;
	let mut ws = WebSocketStream::from_raw_socket(sock, Role::Server, None).await;
	let sound = match path.as_str() {
		"/audio" => include_bytes!("fixtures/tone.mp3").to_vec(),
		// Flags, sequence, 540 for -73 dBm, then a tenth of a second of samples.
		_ => [&b"SND"[..], &[0, 0, 0, 0, 0, 2, 28], &[0x10; 2400]].concat(),
	};
	if path.ends_with("/SND") {
		for said in ["MSG badp=0", "MSG audio_rate=12000"] {
			ws.send(Message::binary(said.as_bytes().to_vec())).await.ok()?;
		}
	}
	if path == "/text" {
		told.lock().unwrap().users += 1;
	}
	let mut tick = tokio::time::interval(Duration::from_millis(100));
	loop {
		tokio::select! {
			read = ws.next() => {
				let Some(Ok(text)) = read else {
					if path == "/text" {
						told.lock().unwrap().users -= 1;
					}
					return None;
				};
				let Ok(text) = text.to_text() else { continue };
				let mut told = told.lock().unwrap();
				if let Some(khz) = text.strip_prefix('T').and_then(|t| t.parse().ok()) {
					told.khz = khz;
				}
				told.mono = text == "B1" || told.mono && text != "B0";
				told.commands.push(text.to_owned());
			}
			_ = tick.tick(), if path != "/text" => ws.send(Message::binary(sound.clone())).await.ok()?,
		}
	}
}

fn serve(page: &'static str) -> (String, Shared) {
	let told = Shared::default();
	told.lock().unwrap().khz = 94_300;
	let (tx, rx) = std::sync::mpsc::channel();
	let shared = told.clone();
	std::thread::spawn(move || {
		tokio::runtime::Runtime::new().unwrap().block_on(async move {
			let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
			tx.send(format!("http://{}/", listener.local_addr().unwrap())).unwrap();
			while let Ok((sock, _)) = listener.accept().await {
				tokio::spawn(answer(sock, page, shared.clone()));
			}
		});
	});
	(rx.recv().unwrap(), told)
}

fn play(engine: &Engine, url: &str) -> StationStream {
	let station = Station {
		id: "test".into(),
		name: "Test".into(),
		url: url.into(),
		source: Source::Custom,
		info: None,
		details: Default::default(),
	};
	start(&station, &engine.ctx, Box::new(|_| {}))
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
	let began = Instant::now();
	while !done() {
		assert!(began.elapsed() < WAIT, "{what}");
		std::thread::sleep(Duration::from_millis(20));
	}
}

fn state_is(url: &str, wanted: impl Fn(&State) -> bool) -> bool {
	receiver::state(url).is_some_and(|s| wanted(&s))
}

fn engine() -> Engine {
	Engine::new(&std::env::temp_dir().join("blindradio-no-such-dir/cache.json"), 48_000).unwrap()
}

#[test]
fn fm_dx_plays_and_tunes_only_when_asked() {
	let (url, told) = serve(FM);
	let engine = engine();
	let stream = play(&engine, &url);
	until("the frequency", || state_is(&url, |s| s.hz == 94_300_000 && s.tunable));
	until("sound", || stream.ring.len_ms() > 100);
	let state = receiver::state(&url).unwrap();
	assert_eq!((state.signal, state.station.as_deref()), (Some(48), Some("KISS")));
	assert!(!told.lock().unwrap().commands.iter().any(|c| c.starts_with('T')), "listening tuned it");

	until("the other listeners", || state_is(&url, |s| s.others == Some(2)));
	assert_eq!(told.lock().unwrap().users, 1, "counted as a listener, once");

	assert!(!receiver::tune(&url, 45_000_000, None), "between shortwave and FM");
	assert!(receiver::tune(&url, 94_300_000, None), "already there");
	assert!(receiver::tune(&url, 98_500_000, None));
	until("the new frequency", || state_is(&url, |s| s.hz == 98_500_000 && !s.refused));
	let tunings = || told.lock().unwrap().commands.iter().filter(|c| c.starts_with('T')).cloned().collect::<Vec<_>>();
	assert_eq!(tunings(), ["T98500"], "only what was asked for");
	for khz in 98_600..98_640 {
		assert!(receiver::tune(&url, khz * 1000, None));
	}
	until("the end of a held arrow", || state_is(&url, |s| s.hz == 98_639_000 && !s.waiting));
	assert!(tunings().len() < 8, "a burst gets the listener banned");
	assert_eq!(told.lock().unwrap().users, 1, "still counted after tuning");
	assert!(!receiver::change(&url, Change::Squelch(None)), "nothing of the kind here");
	assert!(receiver::change(&url, Change::Mono(true)));
	until("mono", || state_is(&url, |s| s.mono == Some(true) && !s.refused));
	drop(stream);
	until("the session to end", || receiver::state(&url).is_none());
}

#[test]
fn kiwi_opens_on_the_saved_frequency_and_tunes() {
	let (base, told) = serve(KIWI);
	let url = format!("{base}?f=4625usb");
	let engine = engine();
	let stream = play(&engine, &url);
	until("sound", || stream.ring.len_ms() > 100);
	until("the signal", || state_is(&url, |s| s.describe() == "4625 kHz USB" && s.signal == Some(-73)));
	assert!(receiver::tune(&url, 1_000_000, Some("am")));
	let tuned = "SET mod=am low_cut=-4900 high_cut=4900 freq=1000.000";
	until("the command", || told.lock().unwrap().commands.iter().any(|c| c == tuned));
	assert_eq!(receiver::state(&url).unwrap().link().unwrap(), format!("{base}?f=1000am"));
	assert!(receiver::change(&url, Change::Width(Some(5000))));
	let narrowed = "SET mod=am low_cut=-2500 high_cut=2500 freq=1000.000";
	until("the filter", || told.lock().unwrap().commands.iter().any(|c| c == narrowed));
	drop(stream);

	// Left, then played again: the frequency it was saved on.
	until("the session to end", || receiver::state(&url).is_none());
	told.lock().unwrap().commands.clear();
	let _stream = play(&engine, &url);
	until("the saved frequency", || {
		told.lock().unwrap().commands.iter().any(|c| c.ends_with("freq=4625.000"))
	});
}
