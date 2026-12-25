mod common;

use blindradio_core::replacement::find;
use blindradio_core::sources::{Endpoints, Sources};
use blindradio_core::station::{Details, Source, Station};
use common::{Route, serve};

#[tokio::test]
async fn a_homepage_returns_a_playable_alternative_to_the_saved_address() {
	let audio = |path: &str| Route::Static {
		path: path.into(),
		content_type: "audio/mpeg".into(),
		body: include_bytes!("fixtures/tone.mp3").to_vec(),
	};
	let server = serve(vec![
		Route::Static {
			path: "/city".into(),
			content_type: "text/html".into(),
			body: br#"<a href="/old.mp3">Old stream</a><a href="/new.mp3">City FM</a>"#.to_vec(),
		},
		audio("/old.mp3"),
		audio("/new.mp3"),
	]);
	let station = Station {
		id: "city".into(),
		name: "City FM".into(),
		url: server.url("/old.mp3"),
		source: Source::Custom,
		info: None,
		details: Details { homepage: Some(server.url("/city")), ..Details::default() },
	};
	let sources = std::sync::Arc::new(Sources::new(blindradio_core::net::client(), Endpoints::default()));
	let found = find(&sources, &station).await;
	assert_eq!(found.len(), 1);
	assert_eq!(found[0].url, server.url("/new.mp3"));
	assert_eq!(found[0].id, format!("url:{}", found[0].url));
}
