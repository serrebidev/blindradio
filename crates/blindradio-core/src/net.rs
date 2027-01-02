use crate::playlist::{PlaylistKind, parse_asx, parse_m3u, parse_pls, parse_xspf, sniff, xspf_location};
use crate::{CoreError, Result, store};
use futures_util::{StreamExt, stream};
use reqwest::ResponseBuilderExt;
use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::LazyLock;
use std::time::Duration;
use tokio_tungstenite::tungstenite::http;

const MAX_DEPTH: u8 = 3;
const SNIFF_LIMIT: usize = 64 * 1024;
/// A body labeled a playlist is read whole: YouTube's live ones pass 64 KB, and a cut one ends in
/// half an address.
const PLAYLIST_LIMIT: usize = 1024 * 1024;
const SNIFF_DEADLINE: Duration = Duration::from_secs(3);
/// Bytes read from an unlabeled body before judging it: enough for a playlist's first line
/// or three TS packets.
const HEAD_BYTES: usize = 1024;
/// Longest head a SHOUTcast 1 server may send before its audio.
const ICY_HEAD_LIMIT: usize = 16 * 1024;
/// Head start each playlist entry gets before the next one is tried alongside it.
const ENTRY_STAGGER: Duration = Duration::from_millis(500);

static CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| build_client(false, false, false).expect("http client"));
/// Same client on the OS (Linux, Android: OpenSSL) TLS stack, for servers rustls refuses.
static LEGACY: LazyLock<reqwest::Client> = LazyLock::new(|| build_client(true, false, false).expect("http client"));
static PUBLIC: LazyLock<reqwest::Client> = LazyLock::new(|| build_client(false, true, false).expect("http client"));
static PUBLIC_LEGACY: LazyLock<reqwest::Client> = LazyLock::new(|| build_client(true, true, false).expect("http client"));
/// For servers that answer `ICY 200 OK` (SHOUTcast 1). Only `fetch` uses these: they take any
/// reply at all for a good one.
static ICY: LazyLock<reqwest::Client> = LazyLock::new(|| build_client(false, false, true).expect("http client"));
static PUBLIC_ICY: LazyLock<reqwest::Client> = LazyLock::new(|| build_client(false, true, true).expect("http client"));

/// Builds the shared client. The bundled Mozilla roots ride along with the system
/// store: on a machine with no CA certificates installed at all, the platform
/// verifier refuses to build ("No CA certificates were loaded from the system")
/// and the app used to panic before any window opened.
fn build_client(legacy: bool, public_only: bool, icy: bool) -> reqwest::Result<reqwest::Client> {
	let roots = || {
		webpki_root_certs::TLS_SERVER_ROOT_CERTS
			.iter()
			.filter_map(|der| reqwest::Certificate::from_der(der.as_ref()).ok())
	};
	let builder = || {
		let b = reqwest::Client::builder();
		let b = if public_only {
			b.no_proxy()
				.dns_resolver(std::sync::Arc::new(PublicDns))
				.redirect(reqwest::redirect::Policy::custom(|attempt| {
					if attempt.previous().len() >= 10 || crate::page::is_local(attempt.url()) {
						attempt.error("Discovery redirect refused")
					} else {
						attempt.follow()
					}
				}))
		} else {
			b.redirect(reqwest::redirect::Policy::limited(10))
		};
		let b = if icy { b.http09_responses() } else { b };
		(if legacy { b.tls_backend_native() } else { b })
			// Per-request headers from `user_agent_for` override this; it covers any stray request.
			.user_agent(concat!("BlindRadio/", env!("CARGO_PKG_VERSION")))
			// 10 s, not 4: some station servers are slow to finish the TLS
			// handshake (AZPM's, measured), and a stream that connects slowly
			// still plays for hours. Patient players connect where 4 s failed.
			.connect_timeout(Duration::from_secs(10))
	};
	match builder().tls_certs_merge(roots()).build() {
		Ok(client) => Ok(client),
		// If the merged store still will not build, the bundled roots alone are enough.
		Err(_) => builder().tls_certs_only(roots()).build(),
	}
}

struct PublicDns;

impl reqwest::dns::Resolve for PublicDns {
	fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
		Box::pin(async move {
			let addresses: Vec<_> = tokio::net::lookup_host((name.as_str(), 0)).await?
				.filter(|address| !crate::page::is_local_ip(address.ip()))
				.collect();
			if addresses.is_empty() {
				return Err(std::io::Error::other("Discovery requires a public address").into());
			}
			Ok(Box::new(addresses.into_iter()) as reqwest::dns::Addrs)
		})
	}
}

/// For resources fetched because a public scan advertised them, including redirects and DNS.
pub(crate) fn public_client() -> reqwest::Client {
	PUBLIC.clone()
}

/// SomaFM stream hosts (`ice<digits>.somafm.com`) drop any user agent containing "blindradio"
/// (any case) with an empty reply, so they get a hyphenated name; everything else gets the real one.
pub fn user_agent_for(url: &str) -> &'static str {
	let soma_stream = reqwest::Url::parse(url)
		.ok()
		.and_then(|u| u.host_str().map(str::to_ascii_lowercase))
		.and_then(|h| h.strip_suffix(".somafm.com").map(str::to_owned))
		.and_then(|h| h.strip_prefix("ice").map(str::to_owned))
		.is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()));
	if soma_stream {
		concat!("Blind-Radio/", env!("CARGO_PKG_VERSION"))
	} else {
		concat!("BlindRadio/", env!("CARGO_PKG_VERSION"))
	}
}

/// One process-wide client; cloning shares the connection pool.
pub fn client() -> reqwest::Client {
	CLIENT.clone()
}

pub enum Opened {
	Audio {
		response: reqwest::Response,
		final_url: String,
		/// Body bytes already read to judge an unlabeled stream; they come before the response's.
		head: bytes::Bytes,
	},
	Hls {
		playlist_url: String,
		/// The playlist body already read, so the HLS reader starts without fetching it again.
		playlist: String,
	},
	/// A radio shared on the web, by its own page.
	Receiver(Box<crate::receiver::Page>),
}

pub(crate) fn http_err(e: reqwest::Error) -> CoreError {
	if e.is_redirect() {
		CoreError::Http(patois::t("Too many redirects"))
	} else {
		CoreError::Http(patois::t("Unreachable"))
	}
}

pub(crate) fn not_a_stream() -> CoreError {
	CoreError::Playlist(patois::t("Not a stream"))
}

/// Strips what a copy from a web page and chat can put in front of an
/// address: a BOM, zero-width, bidi or quote characters. A web address
/// starts with a letter, so anything ahead of the first ASCII letter is
/// not the address either way.
pub(crate) fn clean_url(url: &str) -> String {
	url.trim()
		.trim_start_matches(|c: char| !c.is_ascii_alphabetic())
		.trim_end()
		.to_string()
}

/// The plain-HTTP twin of an HTTPS URL.
fn http_twin(url: &str) -> Option<String> {
	url.strip_prefix("https://")
		.map(|rest| format!("http://{rest}"))
}

/// Whether the server answered with something that does not read as HTTP.
fn is_not_http(e: &reqwest::Error) -> bool {
	std::iter::successors(std::error::Error::source(e), |e| e.source())
		.any(|e| e.downcast_ref::<hyper::Error>().is_some_and(hyper::Error::is_parse))
}

/// Opens a stream address. A SHOUTcast 1 server answers `ICY 200 OK`, which is no HTTP version,
/// so hyper refuses it: such a request is sent again in a way that can read it.
async fn fetch(
	client: &reqwest::Client,
	url: &str,
	public_only: bool,
) -> std::result::Result<reqwest::Response, reqwest::Error> {
	match get(client, url).await {
		Err(e) if is_not_http(&e) => {
			let client = if public_only { &*PUBLIC_ICY } else { &*ICY };
			match get(client, url).await {
				Ok(response) if response.version() == reqwest::Version::HTTP_09 => icy_response(response).await.ok_or(e),
				_ => Err(e),
			}
		}
		other => other,
	}
}

/// The ordinary response a SHOUTcast 1 reply stands for. Its status line and headers arrive as
/// the start of the body. `None` when the reply is not one.
async fn icy_response(mut response: reqwest::Response) -> Option<reqwest::Response> {
	let deadline = tokio::time::Instant::now() + SNIFF_DEADLINE;
	let mut head = bytes::BytesMut::new();
	let end = loop {
		if let Some(at) = head.windows(4).position(|w| w == b"\r\n\r\n") {
			break at + 4;
		}
		if !head.starts_with(&b"ICY "[..head.len().min(4)]) || head.len() > ICY_HEAD_LIMIT {
			return None;
		}
		head.extend_from_slice(&tokio::time::timeout_at(deadline, response.chunk()).await.ok()?.ok()??);
	};
	let audio = head.split_off(end).freeze();
	let mut lines = head[..].split(|&b| b == b'\n').map(<[u8]>::trim_ascii);
	let status = lines.next()?.strip_prefix(b"ICY ")?.get(..3)?;
	let mut builder = http::Response::builder().status(status).url(response.url().clone());
	for line in lines {
		let Some(at) = line.iter().position(|&b| b == b':') else {
			continue;
		};
		if let (Ok(name), Ok(value)) = (
			http::HeaderName::from_bytes(&line[..at]),
			http::HeaderValue::from_bytes(line[at + 1..].trim_ascii()),
		) {
			builder = builder.header(name, value);
		}
	}
	let body = stream::once(std::future::ready(Ok(audio))).chain(response.bytes_stream());
	Some(builder.body(reqwest::Body::wrap_stream(body)).ok()?.into())
}

/// One GET with the headers every stream open sends.
async fn get(
	client: &reqwest::Client,
	url: &str,
) -> std::result::Result<reqwest::Response, reqwest::Error> {
	client
		.get(url)
		.header("User-Agent", user_agent_for(url))
		.header("Icy-MetaData", "1")
		.header("Accept-Encoding", "identity")
		.send()
		.await
}

fn is_playlist_type(ct: &str) -> bool {
	matches!(
		ct,
		"audio/x-scpls"
			| "audio/x-mpegurl"
			| "audio/mpegurl"
			| "application/vnd.apple.mpegurl"
			| "application/x-mpegurl"
			| "application/xspf+xml"
			// ASX, under the names Windows Media servers give it.
			| "audio/x-ms-wax"
			| "video/x-ms-asf"
			| "video/x-ms-asx"
			| "video/x-ms-wax"
	)
}

fn is_audio(ct: &str, headers: &reqwest::header::HeaderMap) -> bool {
	let icy = headers.keys().any(|k| k.as_str().starts_with("icy-"));
	ct.starts_with("audio/") || ct == "application/ogg" || icy
}

/// Types no stream or playlist is ever served as; anything else unlabeled gets a look at its bytes.
fn is_never_media(ct: &str) -> bool {
	ct.starts_with("image/") || ct.ends_with("json") || ct.ends_with("xml")
}

/// Reads about `HEAD_BYTES` of the body, stopping early at its end or the sniff deadline.
async fn read_head(response: &mut reqwest::Response) -> Result<Vec<u8>> {
	let mut head = Vec::new();
	let deadline = tokio::time::Instant::now() + SNIFF_DEADLINE;
	while head.len() < HEAD_BYTES {
		match tokio::time::timeout_at(deadline, response.chunk()).await {
			Ok(Ok(Some(c))) => head.extend_from_slice(&c),
			Ok(Ok(None)) | Err(_) => break,
			Ok(Err(e)) => return Err(http_err(e)),
		}
	}
	Ok(head)
}

/// Opens `url`, following redirects and playlists. Audio comes back still open
/// so the caller keeps streaming on the same connection.
pub async fn open(client: &reqwest::Client, url: &str) -> Result<Opened> {
	open_at(client, url.to_owned(), 0, false).await
}

pub(crate) async fn open_discovered(url: &str) -> Result<Opened> {
	open_at(&PUBLIC, url.to_owned(), 0, true).await
}

fn open_at<'a>(
	client: &'a reqwest::Client,
	url: String,
	depth: u8,
	public_only: bool,
) -> Pin<Box<dyn Future<Output = Result<Opened>> + Send + 'a>> {
	Box::pin(async move {
		let url = clean_url(&url);
		// Depth 0 is the station URL itself, so MAX_DEPTH playlist levels mean MAX_DEPTH fetches in all.
		if depth >= MAX_DEPTH {
			return Err(not_a_stream());
		}
		if public_only && !reqwest::Url::parse(&url).is_ok_and(|u| {
			matches!(u.scheme(), "http" | "https") && !crate::page::is_local(&u)
		}) {
			return Err(not_a_stream());
		}
		if let Some(page) = crate::receiver::spy_server(&url) {
			return Ok(Opened::Receiver(Box::new(page)));
		}
		if !public_only && let Some(page) = crate::receiver::known_page(&url) {
			return Ok(Opened::Receiver(Box::new(page)));
		}
		if crate::live::is_page(&url) {
			if public_only {
				return Err(not_a_stream());
			}
			let live = crate::live::lookup(client, &url).await?;
			return open_at(client, live.stream, depth + 1, public_only).await;
		}
		if reqwest::Url::parse(&url).is_ok_and(|u| crate::station_page::is_aparat_lookup(&u)) {
			let response = fetch(client, &url, public_only).await.map_err(http_err)?;
			let status = response.status();
			if !status.is_success() {
				return Err(CoreError::Http(format!("Aparat Sport HTTP {}", status.as_u16())));
			}
			let mut response = response;
			let mut body = Vec::new();
			while let Some(chunk) = response.chunk().await.map_err(http_err)? {
				if chunk.len() > SNIFF_LIMIT - body.len() {
					return Err(not_a_stream());
				}
				body.extend_from_slice(&chunk);
			}
			let body = std::str::from_utf8(&body).map_err(|_| not_a_stream())?;
			let hls = crate::station_page::aparat_hls(body).ok_or_else(not_a_stream)?;
			return open_at(client, hls, depth + 1, public_only).await;
		}
		let url = crate::station_page::tune_url(&url).unwrap_or(url);
		let mut response = match fetch(client, &url, public_only).await {
			Ok(response) => response,
			// Old Icecast boxes (Radio Koszalin's nadaje.com) offer only RSA key exchange, which
			// rustls never speaks; VLC's GnuTLS and the OS stacks still do. Not on a timeout:
			// a handshake that hangs (AZPM) would hang here too, and its HTTP twin plays.
			Err(e) if e.is_connect() && !e.is_timeout() && url.starts_with("https://") => {
				let legacy = if public_only { &*PUBLIC_LEGACY } else { &*LEGACY };
				match fetch(legacy, &url, public_only).await {
					Ok(response) => response,
					Err(_) => match http_twin(&url) {
						Some(twin) => fetch(client, &twin, public_only).await.map_err(http_err)?,
						None => return Err(http_err(e)),
					},
				}
			}
			Err(e) => match (e.is_connect(), http_twin(&url)) {
				// Some stream hosts (Shoutcast boxes, AZPM among them)
				// listen on 443 but their TLS handshake never completes,
				// while the same stream answers on plain HTTP. Players
				// like DVBViewer and VLC fall back; so does this one.
				(true, Some(twin)) => fetch(client, &twin, public_only).await.map_err(http_err)?,
				_ => return Err(http_err(e)),
			},
		};
		let status = response.status();
		if status.as_u16() >= 400 {
			return Err(CoreError::Http(format!("HTTP {}", status.as_u16())));
		}
		let final_url = response.url().to_string();
		let ct = response
			.headers()
			.get("content-type")
			.and_then(|v| v.to_str().ok())
			.map(|v| {
				v.split(';')
					.next()
					.unwrap_or("")
					.trim()
					.to_ascii_lowercase()
			})
			.unwrap_or_default();

		let explicit_playlist = is_playlist_type(&ct)
			|| ct.ends_with("xml") && response.url().path().to_ascii_lowercase().ends_with(".xspf");
		if !explicit_playlist && is_audio(&ct, response.headers()) {
			return Ok(Opened::Audio {
				response,
				final_url,
				head: bytes::Bytes::new(),
			});
		}
		if !explicit_playlist && is_never_media(&ct) {
			return Err(not_a_stream());
		}

		let mut body = Vec::new();
		// video/mp2t, application/octet-stream or no type at all: a playlist if its bytes say so,
		// else a stream for the decoder to judge.
		if !explicit_playlist && !ct.starts_with("text/") {
			body = read_head(&mut response).await?;
			if body.is_empty() {
				return Err(not_a_stream());
			}
			if sniff(&String::from_utf8_lossy(&body)).is_none() {
				return Ok(Opened::Audio {
					response,
					final_url,
					head: body.into(),
				});
			}
		}
		// A slow or endless text body is judged on what arrived by the deadline.
		let deadline = tokio::time::Instant::now() + SNIFF_DEADLINE;
		let limit = if crate::station_page::is_page(&final_url) {
			crate::station_page::MAX_BYTES
		} else if explicit_playlist {
			PLAYLIST_LIMIT
		} else {
			SNIFF_LIMIT
		};
		while body.len() < limit {
			match tokio::time::timeout_at(deadline, response.chunk()).await {
				Ok(Ok(Some(c))) => body.extend_from_slice(&c),
				Ok(Ok(None)) | Err(_) => break,
				Ok(Err(e)) => return Err(http_err(e)),
			}
		}
		let text = String::from_utf8_lossy(&body).into_owned();
		if ct.contains("html")
			&& !public_only
			&& let Some(page) = crate::receiver::detect(&url, response.url(), &text)
		{
			return Ok(Opened::Receiver(Box::new(page)));
		}
		if (ct.contains("html") || text.trim_start().starts_with('<'))
			&& let Some(urls) = crate::station_page::streams(&final_url, &text)
		{
			return open_first(client, urls, depth + 1, public_only).await;
		}
		let entries = match sniff(&text) {
			Some(PlaylistKind::Hls) => {
				return Ok(Opened::Hls {
					playlist_url: final_url,
					playlist: text,
				});
			}
			Some(PlaylistKind::Pls) => parse_pls(&text),
			Some(PlaylistKind::M3u) => parse_m3u(&text),
			Some(PlaylistKind::Xspf) => xspf_entries(response.url(), &text),
			Some(PlaylistKind::Asx) => parse_asx(&text),
			None => return Err(not_a_stream()),
		};
		open_first(
			client,
			entries.into_iter().map(|e| e.url).collect(),
			depth + 1,
			public_only,
		)
		.await
	})
}

/// Opens playlist entries in order, starting the next one `ENTRY_STAGGER` after the last if
/// nothing has answered yet, so a dead first entry does not spend the whole start budget.
/// The first entry to open wins; dropping the set cancels the rest.
async fn open_first(client: &reqwest::Client, urls: Vec<String>, depth: u8, public_only: bool) -> Result<Opened> {
	let mut urls = urls.into_iter();
	let mut running = tokio::task::JoinSet::new();
	let mut last = not_a_stream();
	loop {
		if let Some(url) = urls.next() {
			let client = client.clone();
			running.spawn(async move { open_at(&client, url, depth, public_only).await });
		}
		let finished = if urls.len() > 0 {
			match tokio::time::timeout(ENTRY_STAGGER, running.join_next()).await {
				Ok(done) => done,
				Err(_) => continue,
			}
		} else {
			running.join_next().await
		};
		match finished {
			Some(Ok(Ok(opened))) => return Ok(opened),
			Some(Ok(Err(e))) => last = e,
			Some(Err(_)) => {}
			None => return Err(last),
		}
	}
}

/// All of a Name Automatically lookup.
const NAME_DEADLINE: Duration = Duration::from_secs(8);
/// TS bytes read looking for the service name; a channel repeats it every couple of seconds.
const NAME_TS_BYTES: usize = 512 * 1024;

/// What a station calls itself, for Name Automatically: its ICY or Icecast name, the title its
/// playlist gives it, the service name in its TS, else a name made from the address. `Err` when
/// nothing answers at all. The user can always edit what this finds.
pub async fn station_name(client: &reqwest::Client, url: &str) -> Result<String> {
	let deadline = if crate::live::is_page(url) {
		crate::live::BUDGET
	} else {
		NAME_DEADLINE
	};
	tokio::time::timeout(deadline, name_at(client, url.to_owned(), 0))
		.await
		.unwrap_or_else(|_| Err(CoreError::Http(patois::t("No data"))))
}

fn name_at<'a>(
	client: &'a reqwest::Client,
	url: String,
	depth: u8,
) -> Pin<Box<dyn Future<Output = Result<String>> + Send + 'a>> {
	Box::pin(async move {
		if depth >= MAX_DEPTH {
			return Err(not_a_stream());
		}
		if let Some(page) = crate::receiver::spy_server(&url) {
			return Ok(page.name(client).await);
		}
		if crate::live::is_page(&url) {
			return Ok(crate::live::lookup(client, &url).await?.name);
		}
		let url = crate::station_page::tune_url(&url).unwrap_or(url);
		let mut response = fetch(client, &url, false).await.map_err(http_err)?;
		let status = response.status().as_u16();
		if status >= 400 {
			return Err(CoreError::Http(format!("HTTP {status}")));
		}
		let final_url = response.url().to_string();
		for header in ["icy-name", "ice-name", "x-audiocast-name"] {
			let named = response
				.headers()
				.get(header)
				.and_then(|v| usable_name(&decode_text(v.as_bytes())));
			if let Some(name) = named {
				return Ok(name);
			}
		}
		let mut body = read_head(&mut response).await?;
		let is_html = response.headers().get("content-type")
			.and_then(|v| v.to_str().ok()).is_some_and(|ct| ct.contains("html"));
		if is_html && !crate::station_page::is_page(&final_url) {
			while body.len() < SNIFF_LIMIT {
				match response.chunk().await {
					Ok(Some(chunk)) => body.extend_from_slice(&chunk),
					Ok(None) => break,
					Err(e) => return Err(http_err(e)),
				}
			}
			let page = crate::receiver::detect(&url, response.url(), &String::from_utf8_lossy(&body));
			if let Some(page) = page {
				return Ok(page.name(client).await);
			}
		}
		if is_html && crate::station_page::is_page(&final_url) {
			while body.len() < crate::station_page::MAX_BYTES {
				match response.chunk().await {
					Ok(Some(chunk)) => body.extend_from_slice(&chunk),
					Ok(None) => break,
					Err(e) => return Err(http_err(e)),
				}
			}
			let text = String::from_utf8_lossy(&body);
			let urls = crate::station_page::streams(&final_url, &text).unwrap_or_default();
			for url in urls {
				if let Ok(name) = name_at(client, url, depth + 1).await {
					return Ok(name);
				}
			}
			return Err(not_a_stream());
		}
		let mut text = String::from_utf8_lossy(&body).into_owned();
		let kind = sniff(&text);
		if matches!(kind, Some(PlaylistKind::Pls | PlaylistKind::M3u | PlaylistKind::Xspf | PlaylistKind::Asx)) {
			// The head can end inside an entry.
			while body.len() < PLAYLIST_LIMIT {
				match response.chunk().await {
					Ok(Some(chunk)) => body.extend_from_slice(&chunk),
					_ => break,
				}
			}
			text = String::from_utf8_lossy(&body).into_owned();
			let entries = match kind {
				Some(PlaylistKind::Pls) => parse_pls(&text),
				Some(PlaylistKind::Xspf) => xspf_entries(response.url(), &text),
				Some(PlaylistKind::Asx) => parse_asx(&text),
				_ => parse_m3u(&text),
			};
			let first = entries.first().ok_or_else(not_a_stream)?;
			let titled = first.title.as_deref().and_then(usable_name);
			return match titled {
				Some(name) => Ok(strip_rank(&name).to_owned()),
				None => name_at(client, first.url.clone(), depth + 1).await,
			};
		}
		if crate::hls::looks_like_ts(&body) {
			while body.len() < NAME_TS_BYTES {
				if let Some(name) = crate::hls::ts_service_name(&body).as_deref().and_then(usable_name)
				{
					return Ok(name);
				}
				match response.chunk().await {
					Ok(Some(c)) => body.extend_from_slice(&c),
					_ => break,
				}
			}
		}
		Ok(name_from_url(&final_url))
	})
}

fn xspf_entries(base: &reqwest::Url, text: &str) -> Vec<crate::playlist::PlaylistEntry> {
	parse_xspf(text).into_iter().filter_map(|mut entry| {
		entry.url = xspf_location(base, &entry.url)?.into();
		Some(entry)
	}).collect()
}

/// UTF-8, else Latin-1, as old servers send their names.
fn decode_text(bytes: &[u8]) -> String {
	match std::str::from_utf8(bytes) {
		Ok(text) => text.to_owned(),
		Err(_) => bytes.iter().map(|&b| char::from(b)).collect(),
	}
}

/// `None` for an empty name, an address, and the placeholders servers and muxers leave behind.
fn usable_name(name: &str) -> Option<String> {
	let name = name.trim();
	let lower = name.to_ascii_lowercase();
	let default_service = lower
		.strip_prefix("service")
		.is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
	let placeholder = matches!(
		lower.as_str(),
		"" | "-" | "no name" | "noname" | "unnamed" | "unknown" | "unspecified" | "stream" | "n/a"
	);
	let address = lower.starts_with("http://") || lower.starts_with("https://");
	(!(placeholder || default_service || address)).then(|| name.to_owned())
}

/// Shoutcast's playlists title a station `(#1 - 104/500) Name`.
fn strip_rank(title: &str) -> &str {
	title
		.strip_prefix("(#")
		.and_then(|rest| rest.split_once(") "))
		.map_or(title, |(_, name)| name.trim())
}

/// The last part of the address that says something, else its host.
fn name_from_url(url: &str) -> String {
	const GENERIC: [&str; 16] = [
		"chunklist", "playlist", "index", "master", "manifest", "stream", "live", "listen", "radio",
		"hls", "audio", "icecast", "shoutcast", "mp3", "aac", "media",
	];
	let Ok(parsed) = reqwest::Url::parse(url) else {
		return url.to_owned();
	};
	let said = parsed.path_segments().and_then(|segments| {
		segments.rev().find_map(|segment| {
			let stem = segment.split('.').next().unwrap_or_default();
			let lower = stem.to_ascii_lowercase();
			let generic = GENERIC.iter().any(|g| lower.starts_with(g));
			(!stem.is_empty() && !generic && !lower.bytes().all(|b| b.is_ascii_digit()))
				.then(|| stem.to_owned())
		})
	});
	match said {
		Some(stem) => percent_encoding::percent_decode_str(&stem)
			.decode_utf8_lossy()
			.replace('_', " "),
		None => parsed
			.host_str()
			.map(|h| h.trim_start_matches("www.").to_owned())
			.unwrap_or_else(|| url.to_owned()),
	}
}

/// Warms the OS resolver cache; failures are irrelevant here.
pub async fn warm_dns(hosts: Vec<String>) {
	for host in hosts {
		let _ = tokio::net::lookup_host((host.as_str(), 80)).await;
	}
}

/// Remembers where a station URL ended up after redirects and playlists, and how far behind
/// real time its server has fallen (`PcmRing::dip_ms`), kept beside it in `dips.json`.
pub struct ResolveCache {
	path: PathBuf,
	map: HashMap<String, String>,
	dips: HashMap<String, u32>,
}

impl ResolveCache {
	pub fn load(path: &Path) -> ResolveCache {
		ResolveCache {
			path: path.to_owned(),
			map: store::load(path),
			dips: store::load(&path.with_file_name(DIPS_FILE)),
		}
	}

	/// What the next ring for `url` starts out knowing of its server's dips.
	pub fn dip(&self, url: &str) -> u32 {
		self.dips.get(url).copied().unwrap_or(0)
	}

	/// Dips the start cushion already covers are not worth a line in the file.
	pub fn put_dip(&mut self, url: &str, ms: u32) {
		if ms > crate::ring::CUSHION_MS {
			self.dips.insert(url.to_owned(), ms);
		} else {
			self.dips.remove(url);
		}
	}

	pub fn get(&self, url: &str) -> Option<String> {
		self.map.get(url).cloned()
	}

	/// A final URL with its own query (a session id or token, as amperwave and DLF hand out) is
	/// not kept: reusing it measured slower than redirecting again (1.4 s against 0.6 s).
	pub fn put(&mut self, url: &str, final_url: &str) {
		// Its stream expires and holds this PC's address in its path, where the query test can't see.
		if crate::live::is_page(url) {
			self.map.remove(url);
			return;
		}
		let query = |u: &str| {
			reqwest::Url::parse(u)
				.ok()
				.and_then(|u| u.query().map(str::to_owned))
		};
		if query(final_url).is_some_and(|q| Some(q) != query(url)) {
			self.map.remove(url);
			return;
		}
		self.map.insert(url.to_owned(), final_url.to_owned());
	}

	pub fn remove(&mut self, url: &str) {
		self.map.remove(url);
	}

	pub fn save(&self) -> Result<()> {
		store::save(&self.path.with_file_name(DIPS_FILE), &self.dips)?;
		store::save(&self.path, &self.map)
	}
}

const DIPS_FILE: &str = "dips.json";

/// Fetches the body of `url`, all within 8 s.
pub async fn get_bytes(client: &reqwest::Client, url: &str) -> Result<bytes::Bytes> {
	get_bytes_within(client, url, Duration::from_secs(8)).await
}

/// Fetches the body of `url`, all within `deadline`.
pub async fn get_bytes_within(
	client: &reqwest::Client,
	url: &str,
	deadline: Duration,
) -> Result<bytes::Bytes> {
	let response = client
		.get(url)
		.header("User-Agent", user_agent_for(url))
		.timeout(deadline)
		.send()
		.await
		.map_err(http_err)?;
	let status = response.status().as_u16();
	if status >= 400 {
		return Err(CoreError::Http(format!("HTTP {status}")));
	}
	response.bytes().await.map_err(http_err)
}

/// `url` only when it changed since the copy whose ETag is `tag`: None on 304 Not Modified.
/// The body comes with the server's new ETag. A server without ETags sends the whole file.
/// All within `deadline`.
pub async fn get_if_changed(
	client: &reqwest::Client,
	url: &str,
	tag: Option<&str>,
	deadline: Duration,
) -> Result<Option<(bytes::Bytes, Option<String>)>> {
	let mut get = client
		.get(url)
		.header("User-Agent", user_agent_for(url))
		.timeout(deadline);
	if let Some(tag) = tag {
		get = get.header(reqwest::header::IF_NONE_MATCH, tag);
	}
	let response = get.send().await.map_err(http_err)?;
	let status = response.status().as_u16();
	if status == 304 {
		return Ok(None);
	}
	if status >= 400 {
		return Err(CoreError::Http(format!("HTTP {status}")));
	}
	let etag = response
		.headers()
		.get(reqwest::header::ETAG)
		.and_then(|v| v.to_str().ok())
		.map(str::to_owned);
	Ok(Some((response.bytes().await.map_err(http_err)?, etag)))
}

/// Fetches `url` and parses the body as JSON, all within 8 s.
pub async fn get_json<T: serde::de::DeserializeOwned>(
	client: &reqwest::Client,
	url: &str,
) -> Result<T> {
	let body = get_bytes(client, url).await?;
	serde_json::from_slice(&body).map_err(|_| CoreError::Http(patois::t("Bad reply")))
}

#[cfg(test)]
mod tests {
	use super::{http_twin, name_from_url, strip_rank, usable_name};

	#[test]
	fn a_name_can_come_from_the_address() {
		assert_eq!(
			name_from_url("https://radioip.rtp.pt/liveradio/antena180a/chunklist.m3u8"),
			"antena180a"
		);
		assert_eq!(name_from_url("http://x.example/Jazz_FM%20Live.mp3"), "Jazz FM Live");
		assert_eq!(name_from_url("http://www.kuaz.example:8000/stream"), "kuaz.example");
		assert_eq!(name_from_url("http://x.example/live/u/p/123.ts"), "p");
	}

	#[test]
	fn placeholders_are_no_names() {
		for junk in ["", "  ", "-", "no name", "Unnamed", "Service01", "http://x.example/a"] {
			assert_eq!(usable_name(junk), None, "{junk}");
		}
		assert_eq!(usable_name(" Radio One ").as_deref(), Some("Radio One"));
		assert_eq!(usable_name("Service Canada").as_deref(), Some("Service Canada"));
		assert_eq!(strip_rank("(#1 - 104/500) Groove Salad"), "Groove Salad");
		assert_eq!(strip_rank("Groove Salad"), "Groove Salad");
	}

	#[test]
	fn client_builds_with_no_system_certificates() {
		// An empty system store used to fail the build and panic the app before
		// any window opened; the bundled roots must carry it. Linux reads these
		// variables; other platforms use their OS store, which is never empty.
		unsafe {
			std::env::set_var("SSL_CERT_FILE", "/nonexistent/ca.pem");
			std::env::set_var("SSL_CERT_DIR", "/nonexistent");
		}
		let built = super::build_client(false, false, false);
		let legacy = super::build_client(true, false, false);
		unsafe {
			std::env::remove_var("SSL_CERT_FILE");
			std::env::remove_var("SSL_CERT_DIR");
		}
		assert!(built.is_ok());
		assert!(legacy.is_ok());
	}

	#[test]
	fn http_twin_swaps_only_the_scheme() {
		assert_eq!(
			http_twin("https://streaming.azpm.org/kuaz256").as_deref(),
			Some("http://streaming.azpm.org/kuaz256")
		);
		assert_eq!(http_twin("http://example.com/a"), None);
		assert_eq!(http_twin("example.com/a"), None);
	}
}
