//! Web receivers against a small server that speaks their protocols.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use blindradio_core::Engine;
use blindradio_core::receiver::{self, Change, State, chat};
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
const WEB: &str = r#"<div id="openwebrx-frequency-container"></div>"#;
const BANDS: &str = r#"{"receiver":{"name":"Hill"},"sdrs":[{"name":"RTL","profiles":[
	{"name":"2 m","center_freq":145000000,"sample_rate":2000000},
	{"name":"FM","center_freq":98000000,"sample_rate":2400000}]}]}"#;
const KIWI: &str = r#"<script src="kiwisdr.min.js"></script>"#;
const UBER: &str = "<title>Hill | UberSDR</title>";
const STATUS: &str = "status=active\noffline=no\nname=Hill\nusers=0\nusers_max=4\next_api=4\nbands=0-30000000\nfreq_offset=0\n";

/// What the receiver was told, and the FM frequency it is on.
#[derive(Default)]
struct Told {
	commands: Vec<String>,
	khz: u32,
	mono: bool,
	/// Control connections open now.
	users: u32,
	/// Other people on it.
	others: u32,
	/// How often its page was read.
	pages: u32,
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
		let body = head.lines().filter_map(|l| l.split_once(": "))
			.find(|(k, _)| k.eq_ignore_ascii_case("content-length")).and_then(|(_, v)| v.trim().parse().ok());
		// Closing on a body nobody read would lose the answer.
		sock.read_exact(&mut vec![0; body.unwrap_or(0)]).await.ok()?;
		let (khz, mono, users) = { let told = told.lock().unwrap(); (told.khz, u8::from(told.mono), told.users + told.others) };
		let (kind, body) = match path.as_str() {
			"/api" => ("application/json", format!(r#"{{"freq":"{:.3}","sig":"48.4","ps":" KISS ","rt0":"","rt1":"","stForced":"{mono}","users":{users}}}"#, f64::from(khz) / 1000.0)),
			"/status.json" => ("application/json", BANDS.into()),
			"/status" => ("text/plain", STATUS.into()),
			"/connection" => ("application/json", r#"{"allowed":true,"max_session_time":3600}"#.into()),
			"/api/description" => ("application/json", r#"{"chat_enabled":true,"tuning_range":{"min_frequency":10000,"max_frequency":30000000}}"#.into()),
			_ => {
				told.lock().unwrap().pages += 1;
				("text/html", page.to_owned())
			}
		};
		let reply = format!("HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
		return sock.write_all(reply.as_bytes()).await.ok();
	};
	let reply = format!("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {}\r\n\r\n", derive_accept_key(key.as_bytes()));
	sock.write_all(reply.as_bytes()).await.ok()?;
	let mut ws = WebSocketStream::from_raw_socket(sock, Role::Server, None).await;
	let sound = match path.as_str() {
		"/audio" => include_bytes!("fixtures/tone.mp3").to_vec(),
		// Stereo at the high rate, uncompressed.
		"/ws/" => [&[6][..], &[0x10; 4800]].concat(),
		path if path.starts_with("/ws?") => {
			told.lock().unwrap().commands.push(path.to_owned());
			// A tenth of a second at 12 kHz, -73 dBFS, as one unpacked block in a zstd frame.
			let packet = [&b"CP\x02\x02"[..], &[0; 16], &12_000u32.to_le_bytes(), &[1], &(-73f32).to_le_bytes(), &[0; 8], &[0x10; 2400]].concat();
			let size = packet.len() as u32;
			[&[0x28, 0xb5, 0x2f, 0xfd, 0x60][..], &((size - 256) as u16).to_le_bytes(), &(size << 3 | 1).to_le_bytes()[..3], &packet[..]].concat()
		}
		// Flags, sequence, 540 for -73 dBm, then a tenth of a second of samples.
		_ => [&b"SND"[..], &[0, 0, 0, 0, 0, 2, 28], &[0x10; 2400]].concat(),
	};
	if path.ends_with("/SND") {
		for said in ["MSG badp=0", "MSG audio_rate=12000"] {
			ws.send(Message::binary(said.as_bytes().to_vec())).await.ok()?;
		}
	}
	let web = path == "/ws/";
	let on_band = |id: &str, center: u32, span: u32| Message::text(format!(
		r#"{{"type":"config","value":{{"sdr_id":"rtl","profile_id":"{id}","center_freq":{center},"samp_rate":{span},"start_offset_freq":0,"start_mod":"nfm","audio_compression":"none","allow_chat":true}}}}"#
	));
	if web {
		for said in [
			r#"{"type":"profiles","value":[{"id":"rtl|2m","name":"RTL 2 m"},{"id":"rtl|fm","name":"RTL FM"}]}"#,
			r#"{"type":"clients","value":1}"#,
		] {
			ws.send(Message::text(said)).await.ok()?;
		}
		ws.send(on_band("2m", 145_000_000, 2_000_000)).await.ok()?;
	}
	if path == "/text" {
		told.lock().unwrap().users += 1;
	}
	let uber_chat = path.starts_with("/ws/dxcluster?user_session_id=");
	if path == "/chat" {
		for said in [
			r#"{"type":"clientIp","ip":"192.0.2.1"}"#,
			r#"{"nickname":"O&#039;Neil","message":"old news","time":"2026-12-30 10:00","history":true}"#,
		] {
			ws.send(Message::text(said)).await.ok()?;
		}
	}
	let quiet = uber_chat || path == "/text" || path == "/chat";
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
				if web && text.contains("selectprofile") {
					ws.send(on_band("fm", 98_000_000, 2_400_000)).await.ok()?;
					let rds = r#"{"type":"metadata","value":{"mode":"RDS","ps":"KISS","pi":"C123","radiotext":"Hello"}}"#;
					ws.send(Message::text(rds)).await.ok()?;
				}
				let said: serde_json::Value = serde_json::from_str(text).unwrap_or_default();
				let answer = match said["type"].as_str() {
					_ if path == "/chat" => Some(text.to_owned()),
					Some("sendmessage") => Some(format!(r#"{{"type":"chat_message","name":{},"text":{},"color":"red"}}"#, said["name"], said["text"])),
					Some("subscribe_chat") => Some(r#"{"type":"subscription_status","stream":"chat","enabled":true}"#.into()),
					Some("chat_set_username") if said["username"] == "Taken" => Some(r#"{"type":"chat_error","error":"username already taken"}"#.into()),
					Some("chat_set_username") => Some(format!(r#"{{"type":"chat_user_joined","data":{{"username":{}}}}}"#, said["username"])),
					Some("chat_message") => Some(format!(r#"{{"type":"chat_message","data":{{"username":"Ann","message":{}}}}}"#, said["message"])),
					_ => None,
				};
				if uber_chat && text.contains("subscribe_chat") {
					let old = r#"{"type":"chat_message","data":{"username":"Bob","message":"old news"}}"#;
					ws.send(Message::text(old)).await.ok()?;
				}
				if let Some(answer) = answer {
					ws.send(Message::text(answer)).await.ok()?;
				}
				let mut told = told.lock().unwrap();
				if let Some(khz) = text.strip_prefix('T').and_then(|t| t.parse().ok()) {
					told.khz = khz;
				}
				told.mono = text == "B1" || told.mono && text != "B0";
				told.commands.push(text.to_owned());
			}
			_ = tick.tick(), if !quiet => ws.send(Message::binary(sound.clone())).await.ok()?,
		}
	}
}

fn serve(page: &'static str) -> (String, Shared) {
	let told = Shared::default();
	{
		let mut told = told.lock().unwrap();
		(told.khz, told.others) = (94_300, 2);
	}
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
	start(&station, &engine.ctx, Box::new(|event| eprintln!("{event:?}")))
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
fn a_saved_fm_dx_frequency_moves_nobody_else() {
	let (base, told) = serve(FM);
	let url = format!("{base}#freq=98500000");
	let engine = engine();
	let stream = play(&engine, &url);
	until("the frequency", || state_is(&url, |s| s.hz == 94_300_000 && s.tunable));
	std::thread::sleep(Duration::from_millis(1000));
	assert!(!told.lock().unwrap().commands.iter().any(|c| c.starts_with('T')), "others are listening");
	drop(stream);
	until("the session to end", || receiver::state(&url).is_none());
	until("the server to notice", || told.lock().unwrap().users == 0);

	told.lock().unwrap().others = 0;
	// Another connection of our own, on the page itself, is not somebody else.
	let first = play(&engine, &base);
	until("our first connection", || state_is(&base, |s| s.tunable) && told.lock().unwrap().users == 1);
	let stream = play(&engine, &url);
	until("the saved frequency", || state_is(&url, |s| s.hz == 98_500_000 && s.tunable && !s.refused));
	assert_eq!(receiver::state(&url).unwrap().link().unwrap(), url);
	drop((first, stream));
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
	let began = Instant::now();
	while !told.lock().unwrap().commands.iter().any(|c| c.ends_with("freq=4625.000")) {
		let told = told.lock().unwrap();
		assert!(began.elapsed() < WAIT, "the saved frequency: {:?}, {} pages", told.commands, told.pages);
		drop(told);
		std::thread::sleep(Duration::from_millis(20));
	}
	assert_eq!(told.lock().unwrap().pages, 1, "known by then: its page is not read again");
}

#[test]
fn an_uber_sdr_plays_and_tunes() {
	let (base, told) = serve(UBER);
	let url = format!("{base}?freq=7055000&mode=lsb");
	let engine = engine();
	let stream = play(&engine, &url);
	until("sound", || stream.ring.len_ms() > 100);
	until("the signal", || state_is(&url, |s| s.describe() == "7055 kHz LSB" && s.signal == Some(-73)));
	let asked = told.lock().unwrap().commands[0].clone();
	assert!(asked.contains("frequency=7055000&mode=lsb&bandwidthLow=-2700&bandwidthHigh=-50"), "{asked}");
	assert!(receiver::tune(&url, 9_410_000, Some("am")));
	until("the command", || told.lock().unwrap().commands.iter().any(|c| c.contains("\"tune\"") && c.contains("9410000")));
	until("the state", || state_is(&url, |s| s.describe() == "9410 kHz AM"));
	assert_eq!(receiver::state(&url).unwrap().link().unwrap(), format!("{base}?freq=9410000&mode=am"));
	assert!(receiver::change(&url, Change::Edges(-3000, 4000)));
	until("the filter", || told.lock().unwrap().commands.iter().any(|c| c.contains("-3000") && c.contains("4000")));
	told.lock().unwrap().commands.clear();
	for khz in 9500..9540 {
		assert!(receiver::tune(&url, khz * 1000, None));
		std::thread::sleep(Duration::from_millis(5));
	}
	until("the end of a held arrow", || state_is(&url, |s| s.hz == 9_539_000));
	assert!(told.lock().unwrap().commands.iter().filter(|c| c.contains("tune")).count() < 8, "it refuses a burst");
}

#[test]
fn open_web_rx_goes_to_the_band_it_was_picked_for() {
	let (base, told) = serve(WEB);
	let engine = engine();
	let picked = format!("{base}#fm");
	let stream = play(&engine, &picked);
	until("the FM band", || state_is(&picked, |s| s.hz == 98_000_000 && s.mode.is_some_and(|m| m.id == "wfm")));
	until("the station", || state_is(&picked, |s| s.station.as_deref() == Some("KISS")));
	until("sound", || stream.ring.len_ms() > 100);
	let state = receiver::state(&picked).unwrap();
	assert_eq!((state.others, state.band, state.bands.len()), (Some(0), Some(1), 2));
	assert_eq!(state.other_band("145.5").map(|b| b.name.as_str()), Some("RTL 2 m"));
	assert!(!receiver::change(&picked, Change::Band(2)), "it has two");
	drop(stream);

	// The bare address stays on whatever band the radio is on.
	told.lock().unwrap().commands.clear();
	let _stream = play(&engine, &base);
	until("the band it is on", || state_is(&base, |s| s.hz == 145_000_000 && s.others == Some(0)));
	std::thread::sleep(Duration::from_millis(500));
	assert!(!told.lock().unwrap().commands.iter().any(|c| c.contains("selectprofile")));
}

#[test]
fn a_spy_server_plays_and_tunes() {
	use std::io::{Read, Write};
	let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
	let url = format!("sdr://{}", listener.local_addr().unwrap());
	let told = Arc::new(Mutex::new(Vec::<[u32; 2]>::new()));
	let heard = told.clone();
	std::thread::spawn(move || {
		let (mut sock, _) = listener.accept().unwrap();
		let mut out = sock.try_clone().unwrap();
		let reply = |kind: u32, body: &[u8]| {
			let head = [(2 << 24) | 1700, kind, 0, 0, body.len() as u32];
			[&head.map(u32::to_le_bytes).concat()[..], body].concat()
		};
		let words = |w: &[u32]| w.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<_>>();
		out.write_all(&reply(0, &words(&[3, 0, 2_400_000, 0, 8, 0, 0, 24_000_000, 1_700_000_000, 8, 0, 0]))).unwrap();
		out.write_all(&reply(1, &words(&[1, 0, 98_000_000, 98_000_000, 98_000_000, 24_000_000, 1_700_000_000, 24_000_000, 1_700_000_000]))).unwrap();
		std::thread::spawn(move || {
			// A silent carrier.
			while out.write_all(&reply(100, &[200; 30_000])).is_ok() {
				std::thread::sleep(Duration::from_millis(50));
			}
		});
		let mut head = [0u8; 8];
		while sock.read_exact(&mut head).is_ok() {
			let word = |b: &[u8]| u32::from_le_bytes(b[..4].try_into().unwrap());
			let mut body = vec![0; word(&head[4..]) as usize];
			sock.read_exact(&mut body).unwrap();
			if word(&head) == 2 {
				heard.lock().unwrap().push([word(&body), word(&body[4..])]);
			}
		}
	});
	let engine = engine();
	let stream = play(&engine, &url);
	until("sound", || stream.ring.len_ms() > 100);
	until("the frequency", || state_is(&url, |s| s.hz == 98_000_000 && s.signal.is_some()));
	assert!(receiver::tune(&url, 101_100_000, None));
	until("the command", || told.lock().unwrap().contains(&[101, 101_100_000]));
	until("no pilot", || state_is(&url, |s| s.stereo == Some(false)));
}

/// Writes as `name` and waits for the answer: what is spoken.
fn written(url: &str, name: &str, text: &str, seen: &mut u64) -> (String, bool) {
	chat::write(url, name, text).unwrap();
	let mut news = Vec::new();
	until("an answer in the chat", || {
		news.extend(chat::news(url, seen));
		!news.is_empty()
	});
	assert_eq!(news.len(), 1, "{news:?}");
	(news[0].label(), news[0].own)
}

fn chats(page: &'static str) -> (Engine, StationStream, String, Shared) {
	let (url, told) = serve(page);
	let engine = engine();
	let stream = play(&engine, &url);
	until("the chat", || state_is(&url, |s| s.chat.is_some()));
	(engine, stream, url, told)
}

#[test]
fn an_fm_dx_chat_keeps_the_old_messages_quiet_and_sends_only_when_asked() {
	let (_engine, _stream, url, told) = chats(FM);
	until("the old message", || state_is(&url, |s| s.chat.as_ref().is_some_and(|c| c.lines.len() == 1)));
	assert_eq!(receiver::state(&url).unwrap().chat.unwrap().lines[0].label(), "O'Neil: old news");
	let mut seen = 0;
	assert!(chat::news(&url, &mut seen).is_empty(), "nobody wants the history read out");
	assert!(!told.lock().unwrap().commands.iter().any(|c| c.contains("message")), "nothing goes out by itself");
	assert!(chat::write(&url, " ", "hello").is_err(), "nameless");
	assert!(chat::write(&url, "Ann", &"a".repeat(251)).is_err(), "too long");
	assert_eq!(written(&url, "Ann", "98.5 MHz, please?", &mut seen), ("Ann: 98.5 MHz, please?".into(), true));
}

#[test]
fn an_open_web_rx_chat_is_in_the_session() {
	let (_engine, _stream, url, _) = chats(WEB);
	assert_eq!(written(&url, "Ann", "hello", &mut 0), ("Ann: hello".into(), true));
}

#[test]
fn an_uber_sdr_chat_is_joined_with_the_first_message() {
	let (_engine, _stream, url, told) = chats(UBER);
	let count = |what: &str| told.lock().unwrap().commands.iter().filter(|c| c.contains(what)).count();
	until("the old message", || state_is(&url, |s| s.chat.as_ref().is_some_and(|c| c.lines.len() == 1)));
	assert_eq!(count("chat_set_username"), 0, "reading takes no name");
	let mut seen = 0;
	assert!(chat::news(&url, &mut seen).is_empty(), "history is not news");
	assert_eq!(written(&url, "Taken", "hello", &mut seen), ("username already taken".into(), false));
	assert_eq!(count("chat_message"), 0, "a refused name sends nothing");
	assert_eq!(written(&url, "Ann", "hello", &mut seen).0, "Ann: hello");
	assert_eq!(written(&url, "Ann", "again", &mut seen).0, "Ann: again");
	assert_eq!(count("chat_set_username"), 2, "joined once");
}
