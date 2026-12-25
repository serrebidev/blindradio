//! What a page's player loads when it runs: the page opens in the Chrome or Edge already on this
//! computer, hidden, muted and with a throwaway profile, and its media requests are read over the
//! browser's DevTools socket. For players that build their address by script.
//!
//! Idea and flags from StreamSift (MIT, Andre Louis).

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use reqwest::Url;
use serde_json::{Value, json};
use tokio::process::{Child, Command};
use tokio::time::{sleep, timeout};

use super::{Candidate, Rank, is_web};
use crate::receiver::{message, say, upgrade};

/// All of it: the browser's start, the page's, and a few presses of its Play button.
const DEADLINE: Duration = Duration::from_secs(20);
/// A page that has not played by itself this long after opening gets its Play button pressed,
/// then its next one after as long again.
const PRESS_EVERY: Duration = Duration::from_secs(3);
/// A player can start with an ad and then its station: listening goes on this long after a find.
const SETTLES: Duration = Duration::from_secs(4);

/// Plays what the page holds and presses its `N`th button that reads like Play. Links to app
/// stores say "play" too.
const PRESS: &str = r#"(() => {
	document.querySelectorAll('audio, video').forEach(m => m.play && m.play().catch(() => {}));
	const words = /\b(play|listen|live|escuchar|ecouter|écouter|ouvir|lyssna|spela|hören|ascolta|słuchaj)\b|play(?!list|store)/i;
	const found = [...document.querySelectorAll('button, [role=button], a, input[type=button], [class*=play i], [id*=play i]')]
		.filter(e => e.offsetWidth && !/apple|google|store|amazon/i.test(e.href || '')
			&& words.test([e.innerText, e.value, e.title, e.id, e.getAttribute('aria-label'), e.getAttribute('class')].join(' ')));
	if (found[N]) found[N].click();
})()"#;

#[cfg(windows)]
fn installed() -> Option<PathBuf> {
	["ProgramFiles", "ProgramFiles(x86)", "LocalAppData"].iter()
		.filter_map(std::env::var_os)
		.flat_map(|dir| {
			[r"Google\Chrome\Application\chrome.exe", r"Microsoft\Edge\Application\msedge.exe"]
				.map(|exe| Path::new(&dir).join(exe))
		})
		.find(|exe| exe.is_file())
}

#[cfg(target_os = "macos")]
fn installed() -> Option<PathBuf> {
	["/Applications/Google Chrome.app/Contents/MacOS/Google Chrome", "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge"]
		.iter()
		.map(PathBuf::from)
		.find(|exe| exe.is_file())
}

/// A snap's browser has its own `/tmp`, where our profile is not.
#[cfg(all(unix, not(target_os = "macos")))]
fn installed() -> Option<PathBuf> {
	let path = std::env::var_os("PATH")?;
	["google-chrome-stable", "google-chrome", "chromium", "microsoft-edge-stable"].iter()
		.flat_map(|name| std::env::split_paths(&path).map(move |dir| dir.join(name)))
		.find(|exe| exe.canonicalize().is_ok_and(|real| real.is_file() && !real.starts_with("/snap") && !real.ends_with("snap")))
}

/// The running browser and its profile; both go when this is dropped, however the search ends.
struct Hidden {
	browser: Child,
	profile: PathBuf,
}

impl Hidden {
	fn start(exe: &Path) -> std::io::Result<Hidden> {
		let profile = std::env::temp_dir().join(format!("blindradio-browser-{}", uuid::Uuid::new_v4()));
		let mut command = Command::new(exe);
		command
			.args(["--headless=new", "--remote-debugging-port=0", "--mute-audio", "--no-first-run"])
			.args(["--no-default-browser-check", "--disable-extensions", "--disable-sync"])
			.args(["--disable-background-networking", "--disable-component-update", "--use-mock-keychain"])
			.args(["--password-store=basic", "--autoplay-policy=no-user-gesture-required"])
			// A player in a frame from another site stays in the page's own process, where one
			// socket hears it.
			.args(["--disable-site-isolation-trials", "--disable-features=IsolateOrigins,site-per-process"])
			.arg(format!("--user-data-dir={}", profile.display()))
			.arg("about:blank")
			// The AppImage's libraries are not the browser's.
			.env_remove("LD_LIBRARY_PATH")
			.stdin(Stdio::null())
			.stdout(Stdio::null())
			.stderr(Stdio::null())
			.kill_on_drop(true);
		#[cfg(windows)]
		command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
		Ok(Hidden { browser: command.spawn()?, profile })
	}
}

impl Drop for Hidden {
	fn drop(&mut self) {
		let _ = self.browser.start_kill();
		let profile = std::mem::take(&mut self.profile);
		// Its files stay locked until its last process is gone.
		std::thread::spawn(move || {
			for _ in 0..40 {
				std::thread::sleep(Duration::from_millis(250));
				if std::fs::remove_dir_all(&profile).is_ok() || !profile.exists() {
					return;
				}
			}
		});
	}
}

/// The addresses a page plays from. Empty without a browser.
pub(super) async fn played(page: &Url) -> Vec<Candidate> {
	let mut heard = Heard::default();
	if let Some(hidden) = installed().and_then(|exe| Hidden::start(&exe).ok()) {
		// What was heard before the deadline counts.
		let _ = timeout(DEADLINE, watch(&hidden.profile, page, &mut heard)).await;
	}
	heard.found.into_iter()
		.map(|url| Candidate::new(url, Rank::Element, None))
		.collect()
}

/// The tab's DevTools address, once the browser is up.
async fn tab(client: &reqwest::Client, profile: &Path) -> Url {
	loop {
		let asked = async {
			let text = std::fs::read_to_string(profile.join("DevToolsActivePort")).ok()?;
			let port: u16 = text.lines().next()?.parse().ok()?;
			let tabs: Value = client.get(format!("http://127.0.0.1:{port}/json/list")).send().await.ok()?.json().await.ok()?;
			let tab = tabs.as_array()?.iter().find(|t| t["type"] == "page")?;
			let path = Url::parse(tab["webSocketDebuggerUrl"].as_str()?).ok()?.path().to_owned();
			Url::parse(&format!("http://127.0.0.1:{port}{path}")).ok()
		};
		match asked.await {
			Some(url) => return url,
			None => sleep(Duration::from_millis(100)).await,
		}
	}
}

async fn watch(profile: &Path, page: &Url, heard: &mut Heard) -> crate::Result<()> {
	// Never through a proxy: it is on this computer.
	let client = reqwest::Client::builder().no_proxy().build().map_err(crate::net::http_err)?;
	let mut socket = upgrade(client.get(tab(&client, profile).await)).await?;
	let mut id = 0;
	let mut order = |method: &str, params: Value| {
		id += 1;
		json!({"id": id, "method": method, "params": params}).to_string()
	};
	for domain in ["Network", "Page", "Runtime"] {
		say(&mut socket, order(&format!("{domain}.enable"), json!({}))).await?;
	}
	say(&mut socket, order("Page.navigate", json!({"url": page.as_str()}))).await?;
	let mut contexts: Vec<i64> = Vec::new();
	let mut pressed = 0;
	let mut press = tokio::time::interval_at(tokio::time::Instant::now() + PRESS_EVERY, PRESS_EVERY);
	loop {
		tokio::select! {
			read = socket.next() => {
				let Ok(said) = serde_json::from_slice::<Value>(&message(read)?.into_data()) else {
					continue;
				};
				let params = &said["params"];
				match said["method"].as_str() {
					Some("Runtime.executionContextCreated") => contexts.extend(params["context"]["id"].as_i64()),
					Some("Runtime.executionContextDestroyed") => {
						contexts.retain(|c| params["executionContextId"].as_i64() != Some(*c));
					}
					Some("Runtime.executionContextsCleared") => contexts.clear(),
					// It would hold the page up.
					Some("Page.javascriptDialogOpening") => {
						say(&mut socket, order("Page.handleJavaScriptDialog", json!({"accept": false}))).await?;
					}
					Some("Network.responseReceived") => heard.take(params),
					_ => {}
				}
			}
			_ = press.tick() => {
				if heard.last.is_some_and(|at| at.elapsed() >= SETTLES) {
					return Ok(());
				}
				if heard.last.is_none() {
					// One context a frame: the player is often in one.
					for context in &contexts {
						say(&mut socket, order("Runtime.evaluate", json!({
							"expression": PRESS.replace('N', &pressed.to_string()),
							"contextId": context,
							"userGesture": true,
						}))).await?;
					}
					pressed += 1;
				}
			}
		}
	}
}

#[derive(Default)]
struct Heard {
	found: Vec<Url>,
	last: Option<Instant>,
}

impl Heard {
	/// Takes in one `Network.responseReceived`.
	fn take(&mut self, params: &Value) {
		let response = &params["response"];
		let Some(url) = response["url"].as_str().and_then(|u| Url::parse(u).ok()).filter(is_web) else {
			return;
		};
		if response["status"].as_u64().is_some_and(|s| s >= 400) {
			return;
		}
		let mime = response["mimeType"].as_str().unwrap_or_default().to_ascii_lowercase();
		let playlist = |u: &Url| u.path().to_ascii_lowercase().ends_with(".m3u8");
		let hls = mime.contains("mpegurl") || playlist(&url);
		// A script that feeds audio to the page fetches it piece by piece. A live stream is one
		// answer without an end; a piece has a length.
		let endless = !response["headers"].as_object().is_some_and(|h| h.keys().any(|k| k.eq_ignore_ascii_case("content-length")));
		let live = params["type"] == "Media" || mime.starts_with("audio/") && endless;
		// The first playlist names the others, and they name the pieces.
		let known = self.found.iter().any(|f| *f == url || playlist(f) && f.host_str() == url.host_str());
		if !known && (hls || live) {
			self.found.push(url);
			self.last = Some(Instant::now());
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn answer(kind: &str, url: &str, mime: &str, length: bool) -> Value {
		let headers = if length { json!({"Content-Length": "900"}) } else { json!({}) };
		json!({"type": kind, "response": {"url": url, "status": 200, "mimeType": mime, "headers": headers}})
	}

	#[test]
	fn only_what_plays_is_heard() {
		let mut heard = Heard::default();
		for a in [
			answer("Script", "https://r.example/player.js", "text/javascript", true),
			answer("Fetch", "https://r.example/click.mp3", "audio/mpeg", true),
			answer("Media", "blob:https://r.example/1", "", false),
			answer("Media", "https://s.example/live", "audio/aac", false),
			answer("Media", "https://s.example/live", "audio/aac", false),
			answer("XHR", "https://h.example/a/master.m3u8", "application/vnd.apple.mpegurl", true),
			answer("XHR", "https://h.example/a/64k.m3u8", "application/vnd.apple.mpegurl", true),
			answer("XHR", "https://h.example/a/1.aac", "audio/aac", false),
		] {
			heard.take(&a);
		}
		let found: Vec<&str> = heard.found.iter().map(Url::as_str).collect();
		assert_eq!(found, ["https://s.example/live", "https://h.example/a/master.m3u8"]);
	}
}
