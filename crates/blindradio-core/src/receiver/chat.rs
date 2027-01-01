//! The chats of web receivers, where listeners ask each other to tune. FM-DX Webserver and UberSDR
//! have a socket for it, OpenWebRX+ uses the session's own. Everything sent is public, so nothing
//! goes out but what the listener sends. The protocols are public; the code here is written from
//! how they behave.

use super::*;
use std::sync::atomic::{AtomicU64, Ordering};

/// Messages kept.
const KEPT: usize = 200;
/// Longer ones are cut: anybody can write here.
const LONGEST: usize = 500;
/// The longest every receiver takes. UberSDR counts bytes.
const LIMIT: usize = 250;
/// A receiver sends every message back to all, its writer too. Not by now: it did not take it.
const ANSWER: Duration = Duration::from_secs(10);
/// Before a lost chat is opened again.
const AGAIN: Duration = Duration::from_secs(30);
/// UberSDR does not mark old messages: they are what comes at once.
const REPLAY: Duration = Duration::from_secs(2);
fn not_sent() -> String {
	patois::t("Message not sent")
}

/// Counts on over all receivers, so `news` needs no more than the last number seen.
static NEXT: AtomicU64 = AtomicU64::new(1);
/// What the listener is called on receivers.
static NAME: Mutex<String> = Mutex::new(String::new());

/// The listener's name, for receivers that show who listens. Blank is `BlindRadio`.
pub fn set_name(name: &str) {
	*NAME.lock() = clean(name);
}

/// The name as a KiwiSDR takes it.
pub(super) fn kiwi_name() -> String {
	let name = NAME.lock();
	let name = if name.is_empty() { "BlindRadio" } else { &name };
	percent_encoding::utf8_percent_encode(name, percent_encoding::NON_ALPHANUMERIC).to_string()
}

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
	pub seq: u64,
	/// Blank when the receiver or BlindRadio says it.
	pub name: String,
	pub text: String,
	/// The listener's own, back from the receiver: everybody has it.
	pub own: bool,
	/// Written before the listener came.
	pub old: bool,
	id: Option<i64>,
}

impl Line {
	/// `Ann: Could you tune to 98.5?`
	pub fn label(&self) -> String {
		if self.name.is_empty() { self.text.clone() } else { format!("{}: {}", self.name, self.text) }
	}
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Chat {
	pub lines: Vec<Line>,
	open: bool,
	/// Sent, and not back yet.
	waiting: Option<(String, Instant)>,
}

impl Chat {
	fn add(&mut self, name: &str, text: &str, old: bool, id: Option<i64>) {
		let (name, text) = (clean(name), clean(text));
		if text.is_empty() {
			return;
		}
		let own = !old && !name.is_empty() && self.waiting.take_if(|(sent, _)| *sent == text).is_some();
		self.lines.push(Line { seq: NEXT.fetch_add(1, Ordering::Relaxed), name, text, own, old, id });
		let over = self.lines.len().saturating_sub(KEPT);
		self.lines.drain(..over);
	}

	/// Why the message waiting will not come.
	fn refuse(&mut self, why: &str) {
		self.waiting = None;
		self.add("", why, false, None);
	}

	fn check(&mut self) {
		if self.waiting.as_ref().is_some_and(|(_, at)| at.elapsed() > ANSWER) {
			self.refuse(&not_sent());
		}
	}
}

/// One line, without what a screen reader cannot say.
fn clean(text: &str) -> String {
	let text: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).take(LONGEST).collect();
	text.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(super) struct Post {
	name: String,
	text: String,
}

impl Post {
	pub(super) fn web_rx(&self) -> String {
		json!({"type": "sendmessage", "name": self.name, "text": self.text}).to_string()
	}
}

/// Writes in the chat of the receiver behind this station, for everyone to read.
pub fn write(station_url: &str, name: &str, text: &str) -> Result<()> {
	let (name, text) = (clean(name), clean(text));
	if name.is_empty() {
		return Err(failed(patois::t("Enter your name first")));
	}
	if text.is_empty() {
		return Err(failed(patois::t("Enter a message first")));
	}
	// Only one: a recording of the same station has a session too.
	let sessions = SESSIONS.lock();
	let session = sessions.iter().find(|s| s.station_url == station_url).ok_or_else(|| failed(patois::t("Receiver not connected")))?;
	let mut state = session.state.lock();
	let long = if state.kind == Kind::Uber { text.len() } else { text.chars().count() };
	if long > LIMIT {
		return Err(failed(patois::t("Message too long")));
	}
	let chat = state.chat.as_mut().filter(|c| c.open).ok_or_else(|| failed(patois::t("Chat not connected")))?;
	if chat.waiting.is_some() {
		return Err(failed(patois::t("Still sending the last message")));
	}
	session.posts.send(Post { name, text: text.clone() }).map_err(|_| failed(patois::t("Chat not connected")))?;
	Arc::make_mut(chat).waiting = Some((text, Instant::now()));
	Ok(())
}

/// What was written since `seen`, which moves on. Messages from before the listener came are not news.
pub fn news(station_url: &str, seen: &mut u64) -> Vec<Line> {
	let sessions = SESSIONS.lock();
	let Some(session) = sessions.iter().find(|s| s.station_url == station_url) else {
		return Vec::new();
	};
	let state = session.state.lock();
	let lines = state.chat.iter().flat_map(|c| &c.lines).filter(|l| l.seq > *seen);
	let new: Vec<Line> = lines.filter(|l| !l.old).cloned().collect();
	if let Some(last) = new.last() {
		*seen = last.seq;
	}
	new
}

impl State {
	/// `98.5 MHz`, for asking somebody else to tune there: it can be on a band that is not on now.
	/// `None` when it is no frequency.
	pub fn wish(&self, text: &str) -> Option<String> {
		self.typed(text).map(|hz| format!("{} {}", self.number(hz), self.unit()))
	}

	/// There are others to ask: on UberSDR everybody tunes alone.
	pub fn can_ask(&self) -> bool {
		self.chat.is_some() && self.kind != Kind::Uber
	}
}

impl Registered {
	/// The receiver has a chat. It sends the old messages again, if it keeps them.
	pub(super) fn chat_open(&self) {
		self.0.lock().chat = Some(Arc::new(Chat { open: true, ..Chat::default() }));
	}

	pub(super) fn chat(&self, with: impl FnOnce(&mut Chat)) {
		if let Some(chat) = &mut self.0.lock().chat {
			with(Arc::make_mut(chat));
		}
	}

	pub(super) fn chat_check(&self) {
		let mut state = self.0.lock();
		// Only then: `make_mut` copies what somebody else is reading.
		if let Some(chat) = state.chat.as_mut().filter(|c| c.waiting.is_some()) {
			Arc::make_mut(chat).check();
		}
	}

	/// OpenWebRX+, which has its chat in the session.
	pub(super) fn chat_web_rx(&self, said: &Value) {
		if let Some(text) = said["text"].as_str() {
			self.chat(|c| c.add(said["name"].as_str().unwrap_or_default(), text, false, None));
		}
	}
}

/// Follows a chat with a socket of its own as long as the session lasts. `uber` is the session's id there.
pub(super) async fn follow(
	client: &Client,
	base: &Url,
	session: &Registered,
	mut posts: mpsc::UnboundedReceiver<Post>,
	uber: Option<&str>,
) {
	let path = uber.map_or("chat".into(), |id| format!("ws/dxcluster?user_session_id={id}"));
	let mut met = false;
	loop {
		if let Ok(mut ws) = socket(client, base, &path).await {
			met = true;
			let _ = match uber {
				Some(id) => uber_chat(&mut ws, session, &mut posts, id).await,
				None => fm_dx_chat(&mut ws, session, &mut posts).await,
			};
			session.chat(|c| {
				c.open = false;
				if c.waiting.is_some() {
					c.refuse(&not_sent());
				}
			});
			// Left over from the socket that closed: said to be not sent, so it must not go out later.
			while posts.try_recv().is_ok() {}
		} else if !met {
			// Its owner has none.
			return std::future::pending().await;
		}
		sleep(AGAIN).await;
	}
}

async fn fm_dx_chat(ws: &mut Socket, session: &Registered, posts: &mut mpsc::UnboundedReceiver<Post>) -> Result<()> {
	session.chat_open();
	let mut tick = tokio::time::interval(Duration::from_secs(1));
	loop {
		tokio::select! {
			read = ws.next() => if let Message::Text(text) = message(read)? {
				fm_dx_line(session, &serde_json::from_str(&text).unwrap_or_default());
			},
			Some(post) = posts.recv() => {
				say(ws, json!({"nickname": post.name, "message": post.text}).to_string()).await?;
			}
			_ = tick.tick() => session.chat_check(),
		}
	}
}

/// One message of an FM-DX chat. It also carries its writer's IP address, which is nobody's business.
fn fm_dx_line(session: &Registered, said: &Value) {
	let id = said["id"].as_i64();
	match (said["type"].as_str(), said["nickname"].as_str(), said["message"].as_str()) {
		(Some("clear"), ..) => session.chat(|c| c.lines.clear()),
		(Some("delete"), ..) if id.is_some() => session.chat(|c| c.lines.retain(|l| l.id != id)),
		(_, Some(name), Some(text)) => {
			let name = clean(&crate::sources::radio_browser::unescape(name));
			let name = if name.is_empty() { "?" } else { &name };
			session.chat(|c| c.add(name, text, said["history"] == true, id));
		}
		_ => {}
	}
}

/// A name UberSDR takes: 15 letters, digits and `- _ /`, which cannot be at its ends.
fn uber_name(name: &str, id: &str) -> String {
	let edge = ['-', '_', '/'];
	let name: String = name.chars().filter(|c| c.is_ascii_alphanumeric() || edge.contains(c)).collect();
	let name = name.trim_start_matches(edge);
	let name = name[..name.len().min(15)].trim_end_matches(edge);
	if name.is_empty() { format!("Listener{}", &id[..4]) } else { name.to_owned() }
}

/// Reading takes no name. Joining tells everybody, so that waits for the first message.
async fn uber_chat(
	ws: &mut Socket,
	session: &Registered,
	posts: &mut mpsc::UnboundedReceiver<Post>,
	id: &str,
) -> Result<()> {
	say(ws, r#"{"type":"subscribe_chat"}"#).await?;
	// Now: the old messages come before its answer.
	session.chat_open();
	let join = |name: &str| json!({"type": "chat_set_username", "username": name}).to_string();
	let write = |text: &str| json!({"type": "chat_message", "message": text}).to_string();
	let began = Instant::now();
	let mut tick = tokio::time::interval(Duration::from_secs(1));
	let (mut name, mut joined) = (String::new(), false);
	// The message that waits for the name to be taken.
	let mut held: Option<String> = None;
	loop {
		tokio::select! {
			read = ws.next() => {
				let Message::Text(text) = message(read)? else {
					continue;
				};
				let said: Value = serde_json::from_str(&text).unwrap_or_default();
				let data = &said["data"];
				let who = data["username"].as_str().unwrap_or_default();
				match said["type"].as_str() {
					Some("chat_message") => if let Some(text) = data["message"].as_str() {
						session.chat(|c| c.add(who, text, !joined && began.elapsed() < REPLAY, None));
					},
					Some("chat_user_joined") if who.eq_ignore_ascii_case(&name) => {
						joined = true;
						if let Some(text) = held.take() {
							say(ws, write(&text)).await?;
						}
					}
					// It forgets listeners who were silent for long.
					Some("chat_error") if joined && said["error"] == "username not set" => {
						joined = false;
						session.chat(|c| held = c.waiting.as_ref().map(|(text, _)| text.clone()));
						if held.is_some() {
							say(ws, join(&name)).await?;
						}
					}
					Some("chat_error") => {
						held = None;
						let why = said["error"].as_str().map_or_else(not_sent, str::to_owned);
						session.chat(|c| c.refuse(&why));
					}
					_ => {}
				}
			}
			Some(post) = posts.recv() => {
				let wanted = uber_name(&post.name, id);
				if joined && wanted == name {
					say(ws, write(&post.text)).await?;
				} else {
					(name, joined, held) = (wanted, false, Some(post.text));
					say(ws, join(&name)).await?;
				}
			}
			_ = tick.tick() => {
				session.chat_check();
				// Given up: joining late must not send it after all.
				if held.is_some() {
					session.chat(|c| if c.waiting.is_none() { held = None });
				}
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_message_is_the_listeners_own_only_once_it_is_back() {
		let mut chat = Chat { open: true, ..Chat::default() };
		chat.waiting = Some(("98.5 please".into(), Instant::now()));
		chat.add("Bob", "98.5 please", true, None);
		chat.add("Bob", "hello", false, None);
		chat.add("Ann", " 98.5\n please", false, None);
		chat.add("Bob", "98.5 please", false, None);
		assert_eq!(chat.lines.iter().map(|l| l.own).collect::<Vec<_>>(), [false, false, true, false]);
		assert_eq!(chat.lines[2].label(), "Ann: 98.5 please");
		chat.check();
		assert_eq!(chat.lines.len(), 4, "nothing waits");
		for _ in 0..KEPT {
			chat.add("Bob", &"long".repeat(LONGEST), false, None);
		}
		assert_eq!((chat.lines.len(), chat.lines[0].text.len()), (KEPT, LONGEST));
	}

	#[test]
	fn names_fit_an_uber_sdr() {
		assert_eq!(uber_name("Ann Lee", "abcdef"), "AnnLee");
		assert_eq!(uber_name("-VE6/Ann_of_the_-long name", "abcdef"), "VE6/Ann_of_the");
		assert_eq!(uber_name("Анна", "abcdef"), "Listenerabcd");
	}

	#[test]
	fn a_wish_may_be_on_another_band() {
		let state = State { low_hz: 144_000_000, high_hz: 146_000_000, ..State::new(Kind::OpenWebRx, String::new()) };
		assert_eq!(state.wish("98,5").as_deref(), Some("98.5 MHz"));
		assert_eq!(state.wish("7055 kHz").as_deref(), Some("7.055 MHz"));
		assert_eq!(state.wish("jazz"), None);
	}
}
