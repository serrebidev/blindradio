mod common;

use blindradio_core::net::client;
use blindradio_core::page::detect;
use common::{Route, serve};

fn stream(path: &str) -> Route {
	Route::Stream {
		path: path.into(),
		content_type: "audio/mpeg".into(),
		data: include_bytes!("fixtures/tone.mp3").to_vec(),
		metaint: None,
		titles: vec![],
		burst: 4096,
		bytes_per_sec: 0,
		close_after: Some(8192),
	}
}

fn text(path: &str, content_type: &str, body: &str) -> Route {
	Route::Static {
		path: path.into(),
		content_type: content_type.into(),
		body: body.as_bytes().to_vec(),
	}
}

#[tokio::test]
async fn finds_the_streams_of_a_page_its_frame_and_its_script_and_only_those() {
	let page = r#"<html><head><title>Jazz Radio</title></head><body>
		<audio src="/live"></audio>
		<a href="/hi.mp3">High quality</a>
		<a href="/stream-info">About the stream</a>
		<a href="/gone.mp3">Dead link</a>
		<iframe src="/player"></iframe>
		<script src="/app.js"></script>
		</body></html>"#;
	let s = serve(vec![
		text("/page", "text/html", page),
		text("/player", "text/html", r#"<audio src="/framed.aac"></audio>"#),
		text("/app.js", "text/javascript", ""),
		text("/stream-info", "text/html", "<html>Our stream</html>"),
		stream("/live"),
		stream("/hi.mp3"),
		stream("/framed.aac"),
	]);
	let found = detect(&client(), &s.url("/page")).await.unwrap();
	let urls: Vec<&str> = found.iter().map(|st| st.url.as_str()).collect();
	assert_eq!(found.len(), 3, "{urls:?}");
	assert_eq!(found[0].url, s.url("/live"), "an audio element comes first");
	assert_eq!(
		found[0].name, "Jazz Radio - live",
		"the page's name, told apart from the frame's stream"
	);
	assert_eq!(found[0].info.as_deref(), Some("MP3"));
	assert_eq!(found[0].details.homepage.as_deref(), Some(s.url("/page").as_str()));
	assert!(urls.contains(&s.url("/framed.aac").as_str()), "{urls:?}");
	let linked = found.iter().find(|st| st.url == s.url("/hi.mp3")).unwrap();
	assert_eq!(linked.name, "High quality", "a link names its stream");
}

#[tokio::test]
async fn an_address_that_is_a_stream_is_its_own_answer() {
	let s = serve(vec![stream("/live")]);
	let found = detect(&client(), &s.url("/live")).await.unwrap();
	assert_eq!(found.len(), 1);
	assert_eq!(found[0].url, s.url("/live"));
}

#[tokio::test]
async fn checks_actual_audio_instead_of_accepting_audio_headers() {
	let s = serve(vec![
		text("/page", "text/html", r#"<audio src="/fake.mp3"></audio><audio src="/bytes"></audio>"#),
		text("/fake.mp3", "audio/mpeg", "<html>No audio</html>"),
		Route::Static {
			path: "/bytes".into(),
			content_type: "application/octet-stream".into(),
			body: include_bytes!("fixtures/tone.mp3").to_vec(),
		},
	]);
	let found = detect(&client(), &s.url("/page")).await.unwrap();
	assert_eq!(found.len(), 1);
	assert_eq!(found[0].url, s.url("/bytes"));
	assert_eq!(found[0].details.codec.as_deref(), Some("MP3"));
}

#[tokio::test]
async fn hls_must_deliver_decodable_audio() {
	let playlist = "#EXTM3U\n#EXT-X-TARGETDURATION:6\n#EXTINF:6,\nseg.ts\n#EXT-X-ENDLIST\n";
	let s = serve(vec![
		text("/page", "text/html", r#"<audio src="/audio/live.m3u8"></audio><audio src="/bad/live.m3u8"></audio>"#),
		text("/audio/live.m3u8", "application/vnd.apple.mpegurl", playlist),
		text("/bad/live.m3u8", "application/vnd.apple.mpegurl", playlist),
		text("/bad/seg.ts", "video/mp2t", "no audio"),
		Route::Static {
			path: "/audio/seg.ts".into(),
			content_type: "video/mp2t".into(),
			body: include_bytes!("fixtures/hls/seg0.ts").to_vec(),
		},
	]);
	let found = detect(&client(), &s.url("/page")).await.unwrap();
	assert_eq!(found.len(), 1);
	assert_eq!(found[0].url, s.url("/audio/live.m3u8"));
}

#[tokio::test]
async fn verifies_fragmented_mp4_hls_with_its_init_segment() {
	let m3u8 = "application/vnd.apple.mpegurl";
	let playlist = "#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-TARGETDURATION:2\n#EXT-X-MAP:URI=\"init.mp4\"\n#EXTINF:2,\nf0.m4s\n#EXT-X-ENDLIST\n";
	let s = serve(vec![
		text("/live.m3u8", m3u8, playlist),
		Route::Static {
			path: "/init.mp4".into(),
			content_type: "video/mp4".into(),
			body: include_bytes!("fixtures/hls/init.mp4").to_vec(),
		},
		Route::Static {
			path: "/f0.m4s".into(),
			content_type: "video/mp4".into(),
			body: include_bytes!("fixtures/hls/f0.m4s").to_vec(),
		},
	]);
	let found = detect(&client(), &s.url("/live.m3u8")).await.unwrap();
	assert_eq!(found.len(), 1);
	assert_eq!(found[0].details.codec.as_deref(), Some("HLS"));
}

#[tokio::test]
async fn lists_icecast_and_shoutcast_mounts_by_name() {
	let s = serve(vec![
		Route::Headers {
			path: "/".into(),
			content_type: "text/html".into(),
			headers: b"Server: Icecast 2.4.4\r\n".to_vec(),
			body: b"<html><title>Icecast status</title></html>".to_vec(),
		},
		text("/status-json.xsl", "application/json",
			r#"{"icestats":{"source":{"listenurl":"http://unreachable.invalid:9000/jazz","server_name":"Jazz FM","bitrate":128}}}"#),
		text("/statistics", "application/json",
			r#"{"streams":[{"streampath":"/jazz","streamstatus":1,"servertitle":"Smooth Jazz","bitrate":"96"},{"streampath":"/offline","streamstatus":0}]}"#),
		stream("/jazz"),
	]);
	let icecast = detect(&client(), &s.url("/")).await.unwrap();
	assert_eq!(icecast.len(), 1);
	assert_eq!(icecast[0].url, s.url("/jazz"));
	assert_eq!(icecast[0].name, "Jazz FM");
	assert_eq!(icecast[0].details.bitrate_kbps, Some(128));
	let shoutcast = detect(&client(), &s.url("/statistics?json=1")).await.unwrap();
	assert_eq!(shoutcast.len(), 1);
	assert_eq!(shoutcast[0].name, "Smooth Jazz");
	assert_eq!(s.hits("/offline"), 0);
}

#[tokio::test]
async fn lists_every_mount_of_a_large_server() {
	const MOUNTS: usize = 60;
	let sources: Vec<String> = (0..MOUNTS)
		.map(|i| format!(r#"{{"listenurl":"http://unreachable.invalid/m{i}","server_name":"Mount {i}"}}"#))
		.collect();
	let status = format!(r#"{{"icestats":{{"source":[{}]}}}}"#, sources.join(","));
	let mut routes = vec![text("/status-json.xsl", "application/json", &status)];
	routes.extend((0..MOUNTS).map(|i| stream(&format!("/m{i}"))));
	let s = serve(routes);
	let found = detect(&client(), &s.url("/status-json.xsl")).await.unwrap();
	assert_eq!(found.len(), MOUNTS);
}

#[tokio::test]
async fn follows_a_named_relative_xspf_entry() {
	let s = serve(vec![
		text("/page", "text/html", r#"<a href="/lists/radio.xspf">Listen</a>"#),
		text("/lists/radio.xspf", "application/xspf+xml",
			r#"<?xml version="1.0"?><playlist xmlns="http://xspf.org/ns/0/"><trackList>
			<track><location>../jazz</location><title>Jazz &amp; Blues</title></track>
			</trackList></playlist>"#),
		stream("/jazz"),
	]);
	let found = detect(&client(), &s.url("/page")).await.unwrap();
	assert_eq!(found.len(), 1);
	assert_eq!(found[0].url, s.url("/jazz"));
	assert_eq!(found[0].name, "Jazz & Blues");
	assert!(blindradio_core::net::open(&client(), &s.url("/lists/radio.xspf")).await.is_ok());
}

#[tokio::test]
async fn a_page_naming_no_streams_finds_none_and_a_dead_page_says_so() {
	let s = serve(vec![text("/page", "text/html", "<html><title>No</title></html>")]);
	assert!(detect(&client(), &s.url("/page")).await.unwrap().is_empty());
	let dead = detect(&client(), &s.url("/nothing")).await.unwrap_err();
	assert_eq!(dead.to_string(), "HTTP 404");
}

#[tokio::test]
async fn finds_a_scheme_relative_stream_in_a_player_script() {
	let server = serve(vec![
		stream("/live.mp3"),
	]);
	let address = server.url("/live.mp3");
	let script = format!(r#"const stream = "{}";"#, address.trim_start_matches("http:"));
	let server = serve(vec![
		text("/page", "text/html", r#"<script src="/player.js"></script>"#),
		text("/player.js", "text/javascript", &script),
	]);
	let found = detect(&client(), &server.url("/page")).await.unwrap();
	assert_eq!(found.len(), 1);
	assert_eq!(found[0].url, address);
}
