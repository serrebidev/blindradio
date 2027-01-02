use blindradio_core::sources::networks::{children, networks, search};
use blindradio_core::sources::{Node, SearchQuery};
use blindradio_core::station::Source;
use std::collections::HashSet;

#[test]
fn networks_parse_and_order() {
	let names: Vec<_> = networks().iter().map(|n| n.name.as_str()).collect();
	assert_eq!(
		names,
		[
			"BBC",
			"NPR",
			"CBC",
			"Radio-Canada",
			"ABC Australia",
			"RTÉ",
			"RNZ",
			"KCRW",
			"WNYC",
			"Minnesota Public Radio",
			"SomaFM",
			"Stream Madness",
			"Radio Paradise",
			"NTS",
			"WFMU",
			"181.fm",
			".977",
			"Big R Radio",
			"KEXP",
			"WFUV",
			"Heart",
			"Smooth",
			"Classic FM",
			"Gold",
			"LBC",
			"Radio X",
			"Power Hitz",
			"WHFF",
			"Nightride FM",
			"FRISKY",
			"XLtrax",
			"1.FM",
			"Radio Record",
			"ACB Media",
			"Mushroom FM",
			"Vision Australia Radio",
			"NFBRN",
			"WRBH",
			"AMI Audio",
			"RNIB Connect Radio",
			"Double Tap Live",
			"The Global Voice",
			"Radio Udaan",
			"Treehouse Radio",
			"Dodge Radio",
			"2020 The Beacon",
			"Virgin Radio UK",
			"talkSPORT",
			"Times Radio",
			"Rainwave",
			"Radio Caroline",
			"Party Vibe",
			"Linn Radio",
			"K-LOVE",
			"Air1",
			"Pacifica",
			"Triple M",
			"ARN Australia",
			"NZME",
			"Rova",
			"SABC",
			"American Family Radio",
			"Moody Radio",
			"DKFM",
			"Soho Radio",
			"Rinse FM",
			"Worldwide FM",
			"dublab",
			"Amazing Radio",
			"Boom Radio",
			"8Radio",
			"Bloomberg Radio",
			"C-SPAN Radio",
			"Fox News Radio",
			"ESPN Radio",
			"Al Jazeera English",
			"NHK World Radio",
			"Global",
			"98.6 The Mix",
			"Bananavision",
			"BFBS",
			"CBN Radio",
			"ChristianRock.Net",
			"Community Growth Radio",
			"Cross Rhythms",
			"Easy Radio",
			"Nation Radio",
			"Fun Kids",
			"Lyca Radio",
			"Manx Radio",
			"Radio Romania International",
			"Radio România",
			"Shine.FM",
			"Sunrise Radio Yorkshire",
			"TSN Radio",
			"UrbanRadio.com",
			"WMNF",
			"World Radio Network",
			"WRMI Legends",
			"WWCR",
			"Z88.3",
			"ERR",
			"J1 Radio",
			"RNE",
			"RTHK",
			"Radio France",
			"Sveriges Radio",
			"RAI",
			"Radio 105",
			"Virgin Radio Italia",
			"R101",
			"Radio Monte Carlo",
			"Radio Subasio",
			"United Music",
			"Radio Deejay",
			"Radio Capital",
			"m2o",
			"RTL 102.5",
			"RDS",
			"RSI",
			"Radio Italia",
			"Radio 24",
			"Radio Maria",
			"Radio Vaticana Italia",
			"Radio InBlu2000",
			"ACI Radio",
			"Radio Kiss Kiss",
			"Radio Radicale",
			"Radio Sportiva",
			"LatteMiele",
			"Deutschlandfunk",
			"BR",
			"hr",
			"MDR",
			"NDR",
			"Radio Bremen",
			"rbb",
			"SR",
			"SWR",
			"WDR",
			"Sportschau live – 1. Fußballbundesliga",
			"Sportschau live – 2. Fußballbundesliga",
			"ORF",
			"SRF",
			"RTS",
			"RADIO BOB!",
			"Klassik Radio",
			"sunshine live",
			"80s80s",
			"90s90s",
			"bigFM",
			"Hit Radio FFH",
			"Absolut Radio",
			"Antenne Bayern",
			"Rock Antenne",
			"NPO",
			"Qmusic",
			"Radio 538",
			"Radio 10",
			"Sky Radio",
			"Radio Veronica",
			"SLAM!",
			"KINK",
			"100% NL",
			"Sublime",
			"BNR Nieuwsradio",
			"Groot Nieuws Radio",
			"Grand Prix Radio",
			"VRT",
			"Joe",
			"DR",
			"NRK",
			"Yle",
			"RTP",
			"Český rozhlas",
		]
	);
	let mut ids = HashSet::new();
	for n in networks() {
		assert!(!n.stations.is_empty(), "{} has no stations", n.name);
		for node in children(&format!("net/{}", n.slug)) {
			let Node::Station(s) = node else {
				panic!("not a station in {}", n.name)
			};
			assert!(ids.insert(s.id.clone()), "duplicate id {}", s.id);
			assert!(
				s.url.starts_with("http://") || s.url.starts_with("https://"),
				"{}: {}",
				s.id,
				s.url
			);
		}
	}
}

#[test]
fn curated_network_channels_and_search() {
	for (slug, expected) in [
		(
			"radio-paradise",
			vec![
				"main-mix",
				"mellow-mix",
				"rock-mix",
				"global-mix",
				"beyond",
				"serenity",
				"radio-2050",
				"kfat",
				"sanctuary",
				"velvet",
				"parasoul",
			],
		),
		(
			"nts",
			vec![
				"nts-1",
				"nts-2",
				"poolside",
				"slow-focus",
				"low-key",
				"memory-lane",
				"4-to-the-floor",
				"island-time",
				"the-tube",
				"sheet-music",
				"feelings",
				"expansions",
				"rap-house",
				"labyrinth",
				"sweat",
				"otaku",
				"the-pit",
				"field-recordings",
			],
		),
		(
			"wfmu",
			vec![
				"wfmu",
				"rock-n-soul",
				"give-the-drummer",
				"sheenas-jungle-room",
				"ubuweb-radio",
			],
		),
	] {
		let nodes = children(&format!("net/{slug}"));
		let ids: Vec<_> = nodes
			.iter()
			.map(|node| {
				let Node::Station(station) = node else {
					panic!("not a station")
				};
				assert!(station.url.starts_with("https://"), "{}", station.url);
				station.id.clone()
			})
			.collect();
		let mut expected: Vec<_> = expected
			.iter()
			.map(|station| format!("net:{slug}:{station}"))
			.collect();
		// Membership is the contract here; children come back in name order.
		let mut ids_sorted = ids.clone();
		ids_sorted.sort();
		expected.sort();
		assert_eq!(ids_sorted, expected);
		let names: Vec<String> = nodes
			.iter()
			.map(|node| node.name().to_lowercase())
			.collect();
		let mut names_sorted = names.clone();
		names_sorted.sort();
		assert_eq!(names, names_sorted, "stations in name order");
	}
	for (name, id) in [
		("Main Mix", "net:radio-paradise:main-mix"),
		("NTS 2", "net:nts:nts-2"),
		("Give the Drummer", "net:wfmu:give-the-drummer"),
		("Classic Hits 181", "net:181fm:greatoldies"),
		(".977 Jamz", "net:977:jamz"),
		("Grunge FM", "net:bigr:grunge-fm"),
		("RTÉ Radio 1", "net:rte:radio-1"),
		("RNZ Concert", "net:rnz:concert"),
		("KCRW News 24", "net:kcrw:news-24"),
		("WNYC FM", "net:wnyc:fm"),
		("Amsterdam Trance", "net:1fm:amsterdam-trance"),
	] {
		let found = search(&SearchQuery {
			name: name.into(),
			..Default::default()
		});
		assert!(found.iter().any(|station| station.id == id), "{found:?}");
	}
}

#[test]
fn new_networks_are_complete() {
	for (slug, count) in [
		("181fm", 86),
		("977", 9),
		("bigr", 51),
		("kexp", 1),
		("wfuv", 2),
		("global", 144),
		("heart", 10),
		("smooth", 8),
		("classic-fm", 3),
		("gold", 1),
		("lbc", 2),
		("radio-x", 5),
		("powerhitz", 15),
		("whff", 19),
		("nightride-fm", 8),
		("frisky", 4),
		("xltrax", 1),
		("rte", 5),
		("rnz", 4),
		("kcrw", 5),
		("wnyc", 5),
		("mpr", 22),
		("1fm", 76),
		("radio-record", 120),
		("virgin-radio-uk", 3),
		("talksport", 2),
		("times-radio", 1),
		("rainwave", 5),
		("radio-caroline", 3),
		("party-vibe", 10),
		("linn-radio", 1),
		("k-love", 9),
		("air1", 2),
		("pacifica", 7),
		("triple-m", 39),
		("arn-australia", 21),
		("nzme", 53),
		("rova", 20),
		("sabc", 17),
		("american-family-radio", 2),
		("moody-radio", 7),
		("dkfm", 3),
		("soho-radio", 1),
		("rinse-fm", 4),
		("worldwide-fm", 1),
		("dublab", 1),
		("amazing-radio", 1),
		("boom-radio", 3),
		("8radio", 1),
		("bloomberg-radio", 1),
		("c-span-radio", 1),
		("fox-news-radio", 1),
		("espn-radio", 1),
		("al-jazeera-english", 1),
		("nhk-world-radio", 1),
		("vision-australia-radio", 9),
		("the-global-voice", 2),
		("radio-udaan", 2),
		("dodge-radio", 2),
		("2020-the-beacon", 1),
		("rai", 14),
		("radio-105", 9),
		("virgin-radio-italia", 19),
		("r101", 6),
		("radio-monte-carlo", 20),
		("radio-subasio", 5),
		("united-music", 13),
		("radio-deejay", 11),
		("radio-capital", 6),
		("m2o", 2),
		("rtl-102-5", 9),
		("rds", 4),
		("rsi", 4),
		("radio-italia", 3),
		("radio-24", 1),
		("radio-maria", 1),
		("radio-vaticana-italia", 1),
		("radio-inblu2000", 1),
		("aci-radio", 1),
		("radio-kiss-kiss", 1),
		("radio-radicale", 1),
		("radio-sportiva", 1),
		("lattemiele", 1),
		("deutschlandfunk", 4),
		("br", 10),
		("hr", 8),
		("mdr", 14),
		("ndr", 21),
		("radio-bremen", 4),
		("rbb", 6),
		("sr", 3),
		("swr", 11),
		("wdr", 15),
		("sportschau-liga1", 10),
		("sportschau-liga2", 10),
		("orf", 14),
		("srf", 16),
		("rts", 5),
		("radio-bob", 25),
		("klassik-radio", 15),
		("sunshine-live", 13),
		("80s80s", 15),
		("90s90s", 13),
		("bigfm", 9),
		("hit-radio-ffh", 6),
		("absolut-radio", 9),
		("antenne-bayern", 8),
		("rock-antenne", 11),
		("npo", 15),
		("qmusic", 6),
		("radio-538", 9),
		("radio-10", 8),
		("sky-radio", 8),
		("radio-veronica", 4),
		("slam", 8),
		("kink", 4),
		("100-nl", 4),
		("sublime", 4),
		("bnr-nieuwsradio", 2),
		("groot-nieuws-radio", 3),
		("grand-prix-radio", 2),
		("vrt", 21),
		("joe", 9),
		("dr", 25),
		("nrk", 27),
		("yle", 28),
		("rtp", 13),
		("cesky-rozhlas", 25),
	] {
		let nodes = children(&format!("net/{slug}"));
		assert_eq!(nodes.len(), count, "{slug}");
		for node in nodes {
			let Node::Station(station) = node else {
				panic!("not a station in {slug}")
			};
			assert!(
				station.url.starts_with("http://") || station.url.starts_with("https://"),
				"{}: {}",
				station.id,
				station.url
			);
			assert!(
				station.info.as_deref().is_some_and(|info| !info.is_empty()),
				"{} has no info",
				station.id
			);
		}
	}
}

#[test]
fn named_single_station_services_are_listed() {
	let roots = blindradio_core::sources::networks::folders();
	for slug in [
		"kexp",
		"wfuv",
		"gold",
		"xltrax",
		"times-radio",
		"linn-radio",
		"treehouse-radio",
		"2020-the-beacon",
	] {
		assert!(
			roots
				.iter()
				.any(|n| matches!(n, Node::Folder { id, .. } if *id == format!("net/{slug}"))),
			"{slug} is hidden"
		);
	}
	let found = search(&SearchQuery {
		name: "KEXP".into(),
		..Default::default()
	});
	assert!(found.iter().any(|s| s.id == "net:kexp:kexp"), "{found:?}");
}

#[test]
fn networks_children_and_ids() {
	let roots = blindradio_core::sources::networks::folders();
	// Single-station networks are not listed unless flagged as named services.
	assert_eq!(
		roots.iter().filter(|n| matches!(n, Node::Folder { id, .. } if id.starts_with("net/"))).count(),
		networks()
			.iter()
			.filter(|n| n.stations.len() > 1 || n.listed)
			.count()
	);
	// Roots come back in name order, BBC among them.
	let root_names: Vec<String> = roots.iter().map(|n| n.name().to_lowercase()).collect();
	let mut root_names_sorted = root_names.clone();
	root_names_sorted.sort();
	assert_eq!(root_names, root_names_sorted, "networks in name order");
	assert!(roots.contains(&Node::Folder {
		id: "net/bbc".into(),
		name: "BBC".into()
	}));
	let bbc = &networks()[0];
	let nodes = children("net/bbc");
	assert_eq!(nodes.len(), bbc.stations.len());
	let Node::Station(first) = &nodes[0] else {
		panic!("{:?}", nodes[0])
	};
	let first_by_name = bbc
		.stations
		.iter()
		.min_by_key(|st| st.name.to_lowercase())
		.expect("bbc has stations");
	assert_eq!(first.id, format!("net:bbc:{}", first_by_name.slug));
	assert_eq!(first.name, first_by_name.name);
	assert_eq!(first.url, first_by_name.url);
	assert_eq!(first.source, Source::Network("BBC".into()));
	assert_eq!(first.info, first_by_name.info);
	assert!(children("net/nope").is_empty());
	assert!(children("rb").is_empty());
}

#[test]
fn networks_search_by_name() {
	let q = |name: &str| SearchQuery {
		name: name.into(),
		country: Some("Nowhere".into()),
		..Default::default()
	};
	let found = search(&q("rAdIo 4"));
	assert!(found.iter().any(|s| s.id == "net:bbc:radio-4"), "{found:?}");
	assert!(
		found
			.iter()
			.all(|s| s.name.to_lowercase().contains("radio 4"))
	);
	assert_eq!(search(&q("Sportschau")).len(), 20);
	let soma = search(&q("groove salad"));
	assert!(
		soma.iter()
			.any(|s| s.source == Source::Network("SomaFM".into())),
		"{soma:?}"
	);
	assert!(search(&q("zzzz no such station")).is_empty());
	assert!(search(&q("  ")).is_empty());
}
