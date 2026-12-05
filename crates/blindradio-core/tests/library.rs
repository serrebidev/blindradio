use blindradio_core::library::{CUSTOM, Home, Library, LibraryError};
use blindradio_core::station::{Source, Station};

fn st(id: &str) -> Station {
	Station {
		id: id.into(),
		name: id.to_uppercase(),
		url: format!("http://x/{id}"),
		source: Source::RadioBrowser,
		info: None,
		details: Default::default(),
	}
}

fn ids(v: &[Station]) -> Vec<&str> {
	v.iter().map(|s| s.id.as_str()).collect()
}

/// The same stream as another source lists it: a different id, the same URL.
fn st_url(id: &str, url: &str) -> Station {
	Station {
		id: id.into(),
		name: id.into(),
		url: url.into(),
		source: Source::RadioBrowser,
		info: None,
		details: Default::default(),
	}
}

#[test]
fn edit_replaces_the_info_of_every_copy() {
	let mut l = Library::default();
	let wnyc = Station {
		name: "WNYC Operavore".into(),
		info: Some("Operavore, The United States Of America, AAC+ 47k".into()),
		details: Default::default(),
		..st("wnyc")
	};
	let id = l.create_collection("Mine");
	l.toggle_in_collection(&id, &wnyc);
	l.toggle_favorite(&wnyc);
	l.add_recent(&wnyc);
	assert!(l.update_station("wnyc", "WNYC Operavore", &wnyc.url, Some("Opera")));
	assert_eq!(l.recent[0].info.as_deref(), Some("Opera"));
	assert_eq!(l.favorites[0].info.as_deref(), Some("Opera"));
	assert!(l.update_station("wnyc", "Operavore", &wnyc.url, None));
	let copy = l.collections.iter().find(|c| c.id == id).unwrap();
	assert_eq!(copy.stations[0].name, "Operavore");
	assert_eq!(copy.stations[0].info, None);
	assert_eq!(l.favorites[0].info, None);
}

#[test]
fn replacing_a_station_address_preserves_each_saved_copy_and_rejects_stale_edits() {
	let mut library = Library::default();
	let old = st("city-fm");
	let collection = library.create_collection("Radio");
	let alternate = Station { name: "My City FM".into(), info: Some("Local".into()), ..old.clone() };
	library.toggle_in_collection(&collection, &alternate);
	library.toggle_favorite(&old);
	library.add_recent(&old);
	let new_url = "https://radio.example/live";
	assert!(library.replace_station_url(&old.id, &old.url, new_url));
	assert!(!library.replace_station_url(&old.id, &old.url, "https://stale.example/live"));
	assert_eq!(library.favorites[0], Station { url: new_url.into(), ..old.clone() });
	assert_eq!(library.recent[0], Station { url: new_url.into(), ..old });
	let saved = library.collections.iter().find(|c| c.id == collection).unwrap();
	assert_eq!(saved.stations[0], Station { url: new_url.into(), ..alternate });
}

#[test]
fn favorites_toggle_order_and_move() {
	let mut l = Library::default();
	assert!(l.toggle_favorite(&st("a")));
	assert!(l.toggle_favorite(&st("b")));
	assert!(l.toggle_favorite(&st("c")));
	assert!(l.is_favorite("b"));
	assert_eq!(ids(&l.favorites), ["a", "b", "c"]);
	assert_eq!(l.move_favorite(2, true), 1);
	assert_eq!(ids(&l.favorites), ["a", "c", "b"]);
	assert_eq!(l.move_favorite(0, true), 0);
	assert_eq!(l.move_favorite(2, false), 2);
	assert_eq!(ids(&l.favorites), ["a", "c", "b"]);
	assert!(!l.toggle_favorite(&st("c")));
	assert!(!l.is_favorite("c"));
	l.remove_favorite("a");
	assert_eq!(ids(&l.favorites), ["b"]);
}

#[test]
fn recent_front_dedupe_cap_50() {
	let mut l = Library::default();
	l.add_recent(&st("a"));
	l.add_recent(&st("b"));
	l.add_recent(&st("a"));
	assert_eq!(ids(&l.recent), ["a", "b"]);
	for i in 0..60 {
		l.add_recent(&st(&format!("s{i}")));
	}
	assert_eq!(l.recent.len(), 50);
	assert_eq!(l.recent[0].id, "s59");
	assert_eq!(l.recent[49].id, "s10");
}

#[test]
fn custom_stations_added_and_deleted() {
	let mut l = Library::default();
	let s = l.add_custom("Mine", "http://m");
	assert!(s.id.starts_with("custom:"));
	assert_eq!(s.source, Source::Custom);
	assert_eq!((s.name.as_str(), s.url.as_str()), ("Mine", "http://m"));
	let t = l.add_custom("Two", "http://t");
	assert_ne!(s.id, t.id);
	assert_eq!(
		ids(&l.collections[0].stations),
		[s.id.as_str(), t.id.as_str()]
	);
	// Ruling R1: copies elsewhere stay.
	l.toggle_favorite(&s);
	let col = l.create_collection("Jazz");
	l.toggle_in_collection(&col, &s);
	l.delete_custom(&s.id);
	assert_eq!(ids(&l.collections[0].stations), [t.id.as_str()]);
	assert!(l.is_favorite(&s.id));
	assert_eq!(l.collections_containing(&s.id), [col]);
}

#[test]
fn custom_collection_rules() {
	let mut l = Library::default();
	assert_eq!(l.collections[0].id, CUSTOM);
	assert_eq!(l.collections[0].name, "Custom Stations");
	assert_eq!(
		l.rename_collection(CUSTOM, "x"),
		Err(LibraryError::CustomFixed)
	);
	let a = l.create_collection("A");
	let b = l.create_collection("B");
	l.move_collection(CUSTOM, false);
	l.move_collection(&a, true);
	assert_eq!(l.collections[0].id, CUSTOM);
	assert_eq!(l.collections[1].id, a);
	l.move_collection(&b, true);
	let order: Vec<&str> = l.collections.iter().map(|c| c.id.as_str()).collect();
	assert_eq!(order, [CUSTOM, b.as_str(), a.as_str()]);
	l.move_collection(&b, false);
	assert_eq!(l.collections[2].id, b);
	// Removing from Custom Stations is delete_custom.
	let s = l.add_custom("Mine", "http://m");
	l.remove_from_collection(CUSTOM, &s.id);
	assert!(l.collections[0].stations.is_empty());
}

#[test]
fn places_name_a_folder_or_the_collection_itself() {
	let mut l = Library::default();
	let a = l.create_collection("A");
	let b = l.create_collection("B");
	let c = l.collection_mut(&b).unwrap();
	c.add_folder(&[], "One");
	c.add_folder(&[], "Two");

	assert_eq!(l.move_at(&b, &[1], true), Some(vec![0]), "a folder");
	assert_eq!(l.collections[2].folders[0].name, "Two");
	assert_eq!(l.move_at(&b, &[0], true), None, "already first");
	assert_eq!(l.move_at(&b, &[], true), Some(Vec::new()), "a collection");
	assert_eq!(l.collections[1].id, b);
	assert_eq!(l.move_at(&b, &[], true), None, "never above Custom Stations");
	assert_eq!(l.move_at(CUSTOM, &[], false), None, "Custom Stations stays");

	assert!(l.rename_at(&b, &[0], "Second"));
	assert_eq!(l.collections[1].folders[0].name, "Second");
	assert!(l.rename_at(&a, &[], "First"));
	assert_eq!(l.collections[2].name, "First");
	assert!(!l.rename_at(CUSTOM, &[], "Mine"), "Custom Stations is fixed");

	assert!(l.remove_at(&b, &[0]));
	assert_eq!(l.collections[1].folders.len(), 1);
	assert!(!l.remove_at(&b, &[5]), "no such folder");
	assert!(l.remove_at(&b, &[]));
	assert!(!l.collections.iter().any(|c| c.id == b));
}

#[test]
fn custom_stations_deletes_and_comes_back_when_used() {
	let dir = tempfile::tempdir().unwrap();
	let mut l = Library::default();
	let a = l.create_collection("A");
	let b = l.create_collection("B");
	l.add_custom("Mine", "http://m");
	assert!(l.remove_at(CUSTOM, &[]), "stations and all");
	assert!(!l.has_custom());
	l.save(dir.path()).unwrap();
	let mut l = Library::load(dir.path());
	assert!(!l.has_custom(), "stays gone after a restart");
	assert_eq!(l.collections[0].id, a);
	assert!(l.move_collection(&b, true), "the first list moves now");
	assert_eq!(l.collections[0].id, b);
	l.add_custom("Again", "http://a");
	assert_eq!(l.collections[0].id, CUSTOM, "back, first");
	assert_eq!(l.collections[0].stations.len(), 1);
}

#[test]
fn custom_stations_change_only_through_add_and_delete() {
	let mut l = Library::default();
	let s = l.add_custom("Mine", "http://m");
	assert!(!l.toggle_in_collection(CUSTOM, &st("a")));
	assert!(!l.toggle_in_collection(CUSTOM, &s));
	let a = l.create_collection("A");
	l.toggle_in_collection(&a, &st("b"));
	assert_eq!(l.add_all_to_collection(&a, CUSTOM), 0);
	assert_eq!(ids(&l.collections[0].stations), [s.id.as_str()]);
}

#[test]
fn collection_create_reuses_name_case_insensitive() {
	let mut l = Library::default();
	let a = l.create_collection("Jazz");
	assert!(a.starts_with("col:"));
	assert_eq!(l.create_collection("jAZZ"), a);
	assert_eq!(l.create_collection("custom stations"), CUSTOM);
	assert_eq!(l.collections.len(), 2);
	l.rename_collection(&a, "Blues").unwrap();
	assert_eq!(l.collections[1].name, "Blues");
}

#[test]
fn toggle_and_remove_in_collection() {
	let mut l = Library::default();
	let c = l.create_collection("C");
	assert!(l.toggle_in_collection(&c, &st("a")));
	assert!(l.toggle_in_collection(&c, &st("b")));
	assert!(l.toggle_in_collection(&c, &st("d")));
	assert_eq!(l.move_in_collection(&c, 2, true), 1);
	assert_eq!(l.move_in_collection(&c, 0, true), 0);
	assert_eq!(ids(&l.collections[1].stations), ["a", "d", "b"]);
	assert!(!l.toggle_in_collection(&c, &st("a")));
	l.remove_from_collection(&c, "d");
	assert_eq!(ids(&l.collections[1].stations), ["b"]);
}

#[test]
fn delete_collection_keeps_stations_elsewhere() {
	let mut l = Library::default();
	let c = l.create_collection("C");
	l.toggle_in_collection(&c, &st("a"));
	l.toggle_favorite(&st("a"));
	l.delete_collection(&c).unwrap();
	assert!(l.is_favorite("a"));
	assert_eq!(l.collections.len(), 1);
	assert_eq!(l.delete_collection(&c), Err(LibraryError::NoCollection));
}

#[test]
fn add_all_skips_existing_and_counts() {
	let mut l = Library::default();
	let a = l.create_collection("A");
	let b = l.create_collection("B");
	for id in ["1", "2", "3"] {
		l.toggle_in_collection(&a, &st(id));
	}
	l.toggle_in_collection(&b, &st("2"));
	assert_eq!(l.add_all_to_collection(&a, &b), 2);
	assert_eq!(ids(&l.collections[2].stations), ["2", "1", "3"]);
	assert_eq!(l.add_all_to_collection(&a, &b), 0);
}

#[test]
fn collections_containing_station() {
	let mut l = Library::default();
	let a = l.create_collection("A");
	let b = l.create_collection("B");
	l.toggle_in_collection(&a, &st("x"));
	l.toggle_in_collection(&b, &st("x"));
	l.toggle_in_collection(&b, &st("y"));
	assert_eq!(l.collections_containing("x"), [a, b.clone()]);
	assert_eq!(l.collections_containing("y"), [b]);
	assert!(l.collections_containing("z").is_empty());
}

#[test]
fn library_round_trip_and_custom_stays_deleted() {
	let d = tempfile::tempdir().unwrap();
	let mut l = Library::default();
	l.toggle_favorite(&st("a"));
	l.add_recent(&st("b"));
	l.add_custom("Mine", "http://m");
	let c = l.create_collection("C");
	l.toggle_in_collection(&c, &st("a"));
	l.save(d.path()).unwrap();
	assert_eq!(Library::load(d.path()), l);

	let d2 = tempfile::tempdir().unwrap();
	std::fs::write(
		d2.path().join("library.json"),
		r#"{"favorites":[],"recent":[],"collections":[{"id":"col:1","name":"Z","stations":[]}]}"#,
	)
	.unwrap();
	let l2 = Library::load(d2.path());
	assert_eq!(l2.collections.len(), 1, "a deleted Custom Stations stays deleted");
	assert_eq!(l2.collections[0].id, "col:1");

	let d3 = tempfile::tempdir().unwrap();
	assert_eq!(Library::load(d3.path()).collections.len(), 1);
}

#[test]
fn favorites_folders_hold_stations() {
	use blindradio_core::library::Folder;
	let mut l = Library::default();
	l.fav_folders.push(Folder::new("News"));
	l.fav_folders.push(Folder::new("Music"));
	// Add into the Music folder (index 1) and the root.
	assert!(l.add_favorite_to(&[1], &st("song")));
	assert!(l.add_favorite_to(&[], &st("rooted")));
	// Already a favorite anywhere: a second add fails wherever it points.
	assert!(!l.add_favorite_to(&[0], &st("song")));
	assert!(!l.add_favorite_to(&[], &st("song")));
	assert!(l.is_favorite("song"));
	assert_eq!(
		l.all_favorites().iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
		["rooted", "song"]
	);
	// Toggle removes from inside a folder too.
	assert!(!l.toggle_favorite(&st("song")));
	assert!(!l.is_favorite("song"));
	assert_eq!(l.all_favorites().len(), 1);
	// Nested folders work through paths.
	l.fav_folders[0].folders.push(Folder::new("World"));
	assert!(l.add_favorite_to(&[0, 0], &st("world")));
	assert!(l.is_favorite("world"));
	l.remove_favorite("world");
	assert!(!l.is_favorite("world"));
}

#[test]
fn whole_folder_files_and_merges() {
	use blindradio_core::library::{Folder, StationDest};
	let mut l = Library::default();
	let genre = |stations: &[&str], inner: &[&str]| Folder {
		name: "Celine Dion".into(),
		stations: stations.iter().map(|id| st(id)).collect(),
		folders: vec![Folder {
			name: "Live".into(),
			stations: inner.iter().map(|id| st(id)).collect(),
			folders: Vec::new(),
			origin: None,
		}],
		origin: None,
	};
	let fav = StationDest::Favorites(Vec::new());
	assert_eq!(l.add_folder_to(&fav, genre(&["a", "b"], &["c"])), Some(3));
	assert_eq!(l.fav_folders.len(), 1);
	assert_eq!(l.fav_folders[0].folders[0].stations[0].id, "c");
	// A second time merges: no second folder, only what is new arrives.
	assert_eq!(l.add_folder_to(&fav, genre(&["b", "d"], &["c"])), Some(1));
	assert_eq!(l.fav_folders.len(), 1);
	assert_eq!(l.fav_folders[0].stations.len(), 3);

	let jazz = l.create_collection("Jazz");
	let root = StationDest::Collection {
		id: jazz.clone(),
		path: Vec::new(),
	};
	assert_eq!(l.add_folder_to(&root, genre(&["a"], &[])), Some(1));
	let rock = l.collection_mut(&jazz).unwrap().add_folder(&[], "Rock").unwrap();
	let inside = StationDest::Collection {
		id: jazz.clone(),
		path: rock,
	};
	assert_eq!(l.add_folder_to(&inside, genre(&["a"], &[])), Some(1));
	let c = l.collection_mut(&jazz).unwrap();
	assert_eq!(c.folders[1].folders[0].name, "Celine Dion");

	let gone = StationDest::Collection {
		id: jazz,
		path: vec![9],
	};
	assert_eq!(l.add_folder_to(&gone, genre(&["a"], &[])), None);
}

#[test]
fn removal_takes_every_copy() {
	use blindradio_core::library::Folder;
	let leaf = |name: &str| Folder {
		name: name.into(),
		stations: vec![st("a")],
		folders: Vec::new(),
		origin: None,
	};
	let two = || Folder {
		name: "Pop".into(),
		stations: vec![st("a")],
		folders: vec![leaf("One"), leaf("Two")],
		origin: None,
	};
	let mut l = Library::default();
	l.fav_folders.push(two());
	assert!(!l.toggle_favorite(&st("a")), "toggle takes it out");
	assert!(!l.is_favorite("a"), "every copy went, not only the first");
	let id = l.create_collection("C");
	l.collection_mut(&id).unwrap().folders.push(two());
	assert!(!l.toggle_in_collection(&id, &st("a")));
	assert!(!l.collection_mut(&id).unwrap().contains_id("a"));
}

#[test]
fn collection_folders_and_removal() {
	let mut l = Library::default();
	let id = l.create_collection("C");
	let a = l.add_custom("A", "http://a");
	l.toggle_in_collection(&id, &a);
	{
		let c = l.collections.iter_mut().find(|c| c.id == id).unwrap();
		let st = c.stations.remove(0);
		c.child_mut("Sub").stations.push(st);
	}
	let cid = l
		.collections
		.iter()
		.find(|c| c.id == id)
		.unwrap()
		.all_stations()[0]
		.id
		.clone();
	// It lives in Custom Stations (add_custom) and in C's folder.
	assert_eq!(
		l.collections_containing(&cid),
		[blindradio_core::library::CUSTOM.to_string(), id.clone()]
	);
	// Toggling a station that lives in a folder removes it.
	let st = l
		.collections
		.iter()
		.find(|c| c.id == id)
		.unwrap()
		.all_stations()[0]
		.clone();
	assert!(!l.toggle_in_collection(&id, &st));
	let c = l.collections.iter().find(|c| c.id == id).unwrap();
	assert!(c.all_stations().is_empty());
}

#[test]
fn folder_paths_add_rename_remove() {
	let mut lib = Library::default();
	let id = lib.create_collection("Mix");
	let c = lib.collections.iter_mut().find(|c| c.id == id).unwrap();
	let news = c.add_folder(&[], "News").unwrap();
	assert_eq!(news, vec![0]);
	let world = c.add_folder(&news, "World").unwrap();
	assert_eq!(world, vec![0, 0]);
	c.stations_at_mut(&world).unwrap().push(st("w1"));
	assert!(c.rename_folder(&news, "News 2"));
	assert_eq!(c.folder_at_mut(&world).unwrap().name, "World");
	assert_eq!(c.all_stations().len(), 1);
	assert!(c.remove_folder(&news), "removes the subtree");
	assert!(c.all_stations().is_empty());
	assert!(!c.remove_folder(&[9]));

	// Favorites share the same path rules, rooted at the favorites list.
	let music = lib.add_fav_folder(&[], "Music").unwrap();
	lib.fav_stations_at_mut(&music)
		.unwrap()
		.push(st("f1"));
	lib.fav_stations_at_mut(&[]).unwrap().push(st("f0"));
	assert_eq!(lib.all_favorites().len(), 2);
	assert!(lib.rename_fav_folder(&music, "Tunes"));
	assert!(lib.remove_fav_folder(&music));
	assert_eq!(lib.all_favorites().len(), 1, "the root station stays");
}

#[test]
fn station_home_finds_collections_folders_and_favorites() {
	let mut lib = Library::default();
	let jazz = lib.create_collection("Jazz");
	let deep = {
		let c = lib.collection_mut(&jazz).unwrap();
		let folder = c.add_folder(&[], "Deep").unwrap();
		c.stations_at_mut(&folder).unwrap().push(st("in-folder"));
		c.stations_at_mut(&[]).unwrap().push(st("at-root"));
		folder
	};
	assert_eq!(
		lib.station_home("in-folder"),
		Some(Home::Collection {
			id: jazz.clone(),
			path: deep
		})
	);
	assert_eq!(
		lib.station_home("at-root"),
		Some(Home::Collection {
			id: jazz,
			path: Vec::new()
		})
	);
	let music = lib.add_fav_folder(&[], "Music").unwrap();
	lib.fav_stations_at_mut(&music).unwrap().push(st("fav"));
	assert_eq!(
		lib.station_home("fav"),
		Some(Home::Favorite { path: music })
	);
	lib.toggle_favorite(&st("fav-root"));
	assert_eq!(
		lib.station_home("fav-root"),
		Some(Home::Favorite { path: Vec::new() })
	);
	assert_eq!(lib.station_home("nowhere"), None);
}

#[test]
fn folders_move_among_siblings() {
	let mut lib = Library::default();
	let jazz = lib.create_collection("Jazz");
	let c = lib.collection_mut(&jazz).unwrap();
	c.add_folder(&[], "Alpha").unwrap();
	c.add_folder(&[], "Beta").unwrap();
	c.add_folder(&[], "Gamma").unwrap();
	// The middle folder steps up, then back down; the ends refuse.
	assert_eq!(c.move_folder(&[1], true), Some(vec![0]));
	assert_eq!(c.folders[0].name, "Beta");
	assert_eq!(c.move_folder(&[0], true), None);
	assert_eq!(c.move_folder(&[0], false), Some(vec![1]));
	assert_eq!(c.folders[1].name, "Beta");
	assert_eq!(c.move_folder(&[2], false), None);
	// Nested folders move inside their own parent only.
	let parent = c.add_folder(&[], "Parent").unwrap();
	c.add_folder(&parent, "One").unwrap();
	c.add_folder(&parent, "Two").unwrap();
	let two = {
		let mut p = parent.clone();
		p.push(1);
		p
	};
	let landed = c.move_folder(&two, true).unwrap();
	assert_eq!(c.folder_at(&landed).unwrap().name, "Two");
	// Favorites share the same machinery.
	lib.add_fav_folder(&[], "First").unwrap();
	lib.add_fav_folder(&[], "Second").unwrap();
	assert_eq!(lib.move_fav_folder(&[1], true), Some(vec![0]));
	assert_eq!(lib.fav_folders[0].name, "Second");
}

#[test]
fn stations_move_among_their_fellows() {
	let mut lib = Library::default();
	let jazz = lib.create_collection("Jazz");
	let c = lib.collection_mut(&jazz).unwrap();
	for id in ["a", "b", "c"] {
		c.stations_at_mut(&[]).unwrap().push(st(id));
	}
	// The middle station steps up, then back down; the ends refuse.
	assert_eq!(c.move_station(&[], 1, true), Some(0));
	assert_eq!(c.stations[0].id, "b");
	assert_eq!(c.move_station(&[], 0, true), None);
	assert_eq!(c.move_station(&[], 0, false), Some(1));
	assert_eq!(c.stations[1].id, "b");
	assert_eq!(c.move_station(&[], 2, false), None);
	assert_eq!(c.move_station(&[], 9, true), None, "off the end");
	// Stations inside a folder move within that folder only.
	let sub = c.add_folder(&[], "Sub").unwrap();
	for id in ["x", "y"] {
		c.stations_at_mut(&sub).unwrap().push(st(id));
	}
	assert_eq!(c.move_station(&sub, 1, true), Some(0));
	assert_eq!(c.stations_at(&sub).unwrap()[0].id, "y");
	assert_eq!(c.stations[0].id, "a", "the root list is untouched");
}

#[test]
fn custom_stations_file_where_the_picker_says() {
	let mut lib = Library::default();
	let jazz = lib.create_collection("Jazz");
	lib.collection_mut(&jazz)
		.unwrap()
		.add_folder(&[], "Live")
		.unwrap();
	lib.add_fav_folder(&[], "Morning").unwrap();
	let dests = lib.destinations();
	assert_eq!(dests[0].0, "Custom Stations");
	let in_folder = dests
		.iter()
		.find(|(label, _)| label == "Jazz / Live")
		.map(|(_, d)| d.clone())
		.expect("collection folder offered");
	let filed = lib.add_custom_to("Filed", "http://filed", &in_folder);
	let at = lib
		.collection_mut(&jazz)
		.unwrap()
		.stations_at(&[0])
		.unwrap()
		.to_vec();
	assert_eq!(ids(&at), vec![filed.id.as_str()]);
	let fav = dests
		.iter()
		.find(|(label, _)| label == "Favorites / Morning")
		.map(|(_, d)| d.clone())
		.expect("favorites folder offered");
	let favved = lib.add_custom_to("Favved", "http://favved", &fav);
	assert_eq!(
		ids(lib.fav_stations_at(&[0]).unwrap()),
		vec![favved.id.as_str()]
	);
	// The plain add still lands in Custom Stations, and a station already
	// in a collection cannot be filed into one of its folders again.
	let plain = lib.add_custom("Plain", "http://plain");
	assert!(lib
		.collections
		.iter()
		.find(|c| c.id == CUSTOM)
		.unwrap()
		.contains_id(&plain.id));
	assert!(!lib.add_to_collection_folder(&jazz, &[0], &filed));
	let other = st("other");
	assert!(lib.add_to_collection_folder(&jazz, &[0], &other));
	assert_eq!(lib.collection_folder_list().len(), 1);
}

#[test]
fn favorites_skip_the_same_stream_from_another_source() {
	use blindradio_core::library::Folder;
	let mut l = Library::default();
	// Kaveinthran's report: the same station found in two places (here
	// Radio Browser and TuneIn) carries two ids, so both copies landed.
	let rb = st_url("rb:1", "http://x/stream");
	let tunein = st_url("tunein:9", "http://x/stream");
	assert!(l.add_favorite_to(&[], &rb));
	assert!(
		!l.add_favorite_to(&[], &tunein),
		"the same stream under another id is already a favorite"
	);
	l.fav_folders.push(Folder::new("Music"));
	assert!(
		!l.add_favorite_to(&[0], &tunein),
		"a favorites folder is not a way around it either"
	);
	assert_eq!(l.all_favorites().len(), 1);
	// Toggling the other source's copy takes the favorite out; it
	// does not file a twin.
	assert!(!l.toggle_favorite(&tunein));
	assert!(l.all_favorites().is_empty());
	// A different stream still adds.
	assert!(l.toggle_favorite(&st_url("tunein:9", "http://x/other")));
	assert_eq!(l.all_favorites().len(), 1);
}

#[test]
fn collections_skip_the_same_stream_from_another_source() {
	let mut l = Library::default();
	let c = l.create_collection("C");
	let rb = st_url("rb:1", "http://x/stream");
	let tunein = st_url("tunein:9", "http://x/stream");
	assert!(l.toggle_in_collection(&c, &rb));
	assert!(
		!l.add_to_collection_folder(&c, &[], &tunein),
		"the collection already holds this stream"
	);
	assert_eq!(
		l.collections
			.iter()
			.find(|x| x.id == c)
			.unwrap()
			.all_stations()
			.len(),
		1
	);
	// Toggling the other source's copy removes the held one.
	assert!(!l.toggle_in_collection(&c, &tunein));
	assert!(
		l.collections
			.iter()
			.find(|x| x.id == c)
			.unwrap()
			.all_stations()
			.is_empty()
	);
	// Add All counts only streams the target does not already hold.
	let a = l.create_collection("A");
	let b = l.create_collection("B");
	l.toggle_in_collection(&a, &tunein);
	l.toggle_in_collection(&b, &rb);
	assert_eq!(l.add_all_to_collection(&a, &b), 0);
}

#[test]
fn folder_merge_skips_the_same_stream_from_another_source() {
	use blindradio_core::library::Folder;
	let mut into = Folder {
		name: "Genre".into(),
		stations: vec![st_url("rb:1", "http://x/stream")],
		folders: Vec::new(),
		origin: None,
	};
	let from = Folder {
		name: "Genre".into(),
		stations: vec![
			st_url("tunein:9", "http://x/stream"),
			st_url("tunein:10", "http://x/new"),
		],
		folders: Vec::new(),
		origin: None,
	};
	assert_eq!(into.merge(from), 1, "only the new stream arrives");
	assert_eq!(into.stations.len(), 2);
}

/// Custom Stations holding "Public Radio" (with a station and a subfolder
/// "NPR" of its own) and "Music": the user's lists before the move.
fn public_radio_lib() -> Library {
	use blindradio_core::library::Folder;
	let mut lib = Library::default();
	lib.create_collection("Mine");
	let custom = lib.collection_mut(CUSTOM).unwrap();
	custom.folders = vec![
		Folder {
			name: "Public Radio".into(),
			stations: vec![st("wnyc")],
			folders: vec![Folder {
				name: "NPR".into(),
				stations: vec![st("kexp"), st("kqed")],
				folders: Vec::new(),
				origin: None,
			}],
			origin: None,
		},
		Folder {
			name: "Music".into(),
			stations: vec![st("soma")],
			folders: Vec::new(),
			origin: None,
		},
	];
	lib
}

#[test]
fn cut_folder_becomes_its_own_collection_with_everything_under_it() {
	use blindradio_core::library::{FolderTarget, StationDest};
	let mut lib = public_radio_lib();
	let from = StationDest::Collection {
		id: CUSTOM.into(),
		path: vec![0],
	};
	let folder = lib.folder_snapshot(&from).unwrap();
	lib.paste_folder(
		folder,
		&from,
		true,
		&FolderTarget::NewCollection {
			after: Some(CUSTOM.into()),
		},
	)
	.unwrap();
	// Right after Custom Stations, before "Mine".
	let names: Vec<&str> = lib.collections.iter().map(|c| c.name.as_str()).collect();
	assert_eq!(names, ["Custom Stations", "Public Radio", "Mine"]);
	let moved = &lib.collections[1];
	assert_eq!(ids(&moved.stations), ["wnyc"]);
	assert_eq!(moved.folders[0].name, "NPR");
	assert_eq!(ids(&moved.folders[0].stations), ["kexp", "kqed"]);
	let custom = &lib.collections[0];
	assert_eq!(custom.folders.len(), 1, "the cut left Custom Stations");
	assert_eq!(custom.folders[0].name, "Music");
}

#[test]
fn copied_folder_stays_and_collection_cut_into_a_folder_becomes_one() {
	use blindradio_core::library::{FolderTarget, StationDest};
	let mut lib = public_radio_lib();
	let from = StationDest::Collection {
		id: CUSTOM.into(),
		path: vec![1],
	};
	let music = lib.folder_snapshot(&from).unwrap();
	let mine = lib.collections[1].id.clone();
	let into_mine = FolderTarget::Into(StationDest::Collection {
		id: mine.clone(),
		path: Vec::new(),
	});
	lib.paste_folder(music, &from, false, &into_mine).unwrap();
	assert_eq!(lib.collections[0].folders.len(), 2, "a copy leaves the original");
	assert_eq!(lib.collections[1].folders[0].name, "Music");
	// The whole of Mine cut into Custom Stations' Public Radio folder.
	let whole = StationDest::Collection {
		id: mine,
		path: Vec::new(),
	};
	let snapshot = lib.folder_snapshot(&whole).unwrap();
	let into_public = FolderTarget::Into(StationDest::Collection {
		id: CUSTOM.into(),
		path: vec![0],
	});
	lib.paste_folder(snapshot, &whole, true, &into_public).unwrap();
	assert_eq!(lib.collections.len(), 1, "the collection is gone");
	let public = &lib.collections[0].folders[0];
	assert_eq!(public.folders[1].name, "Mine");
	assert_eq!(public.folders[1].folders[0].name, "Music");
}

#[test]
fn folder_paste_refuses_what_would_lose_stations() {
	use blindradio_core::library::{FolderPasteError as E, FolderTarget, StationDest};
	let mut lib = public_radio_lib();
	let public = StationDest::Collection {
		id: CUSTOM.into(),
		path: vec![0],
	};
	let folder = lib.folder_snapshot(&public).unwrap();
	let into = |path: Vec<usize>| {
		FolderTarget::Into(StationDest::Collection {
			id: CUSTOM.into(),
			path,
		})
	};
	let before = lib.clone();
	assert_eq!(
		lib.paste_folder(folder.clone(), &public, true, &into(vec![0, 0])),
		Err(E::IntoItself)
	);
	assert_eq!(
		lib.paste_folder(folder.clone(), &public, true, &into(Vec::new())),
		Err(E::AlreadyThere),
		"back into its own list"
	);
	assert_eq!(
		lib.paste_folder(folder.clone(), &public, true, &into(vec![9])),
		Err(E::Gone)
	);
	let custom = StationDest::Collection {
		id: CUSTOM.into(),
		path: Vec::new(),
	};
	let whole = lib.folder_snapshot(&custom).unwrap();
	let mine = lib.collections[1].id.clone();
	let into_mine = FolderTarget::Into(StationDest::Collection {
		id: mine,
		path: Vec::new(),
	});
	assert_eq!(
		lib.paste_folder(whole, &custom, true, &into_mine),
		Err(E::CustomFixed)
	);
	// The folder changed since the cut: its place no longer names it.
	lib.collection_mut(CUSTOM).unwrap().folders[0].stations.clear();
	let changed = lib.clone();
	assert_eq!(
		lib.paste_folder(folder, &public, true, &into(vec![1])),
		Err(E::Changed)
	);
	assert_eq!(lib, changed, "nothing moved");
	assert_ne!(before, changed);
}

#[test]
fn cut_folder_into_a_later_sibling_lands_there() {
	use blindradio_core::library::{FolderTarget, StationDest, path_after_removal};
	assert_eq!(path_after_removal(&[2, 1], &[0]), [1, 1]);
	assert_eq!(path_after_removal(&[0, 1], &[0, 0]), [0, 0]);
	assert_eq!(path_after_removal(&[0], &[1]), [0]);
	assert_eq!(path_after_removal(&[], &[1]), Vec::<usize>::new());
	let mut lib = public_radio_lib();
	let public = StationDest::Collection {
		id: CUSTOM.into(),
		path: vec![0],
	};
	let folder = lib.folder_snapshot(&public).unwrap();
	// Music is [1] before the cut, [0] after it.
	let into_music = FolderTarget::Into(StationDest::Collection {
		id: CUSTOM.into(),
		path: vec![1],
	});
	let landed = lib.paste_folder(folder, &public, true, &into_music).unwrap();
	assert_eq!(
		landed,
		StationDest::Collection {
			id: CUSTOM.into(),
			path: vec![0, 0],
		}
	);
	let custom = &lib.collections[0];
	assert_eq!(custom.folders.len(), 1);
	assert_eq!(custom.folders[0].name, "Music");
	assert_eq!(custom.folders[0].folders[0].name, "Public Radio");
	assert_eq!(custom.folders[0].folders[0].folders[0].name, "NPR");
}

mod refresh {
	use super::{Source, Station, st};
	use blindradio_core::library::{Folder, Library, Refreshed, StationDest};

	/// A BlindRadio Directory row: numbered by its place in the playlist file.
	fn row(stem: &str, n: usize, name: &str, url: &str) -> Station {
		Station {
			id: format!("brdir:{stem}:{n}"),
			name: name.into(),
			url: url.into(),
			source: Source::Directory,
			info: None,
			details: Default::default(),
		}
	}

	fn folder(name: &str, stations: Vec<Station>, folders: Vec<Folder>) -> Folder {
		Folder {
			name: name.into(),
			stations,
			folders,
			origin: None,
		}
	}

	fn names(f: &Folder) -> Vec<String> {
		f.all_stations().into_iter().map(|s| s.name).collect()
	}

	#[test]
	fn new_stations_arrive_in_their_subfolders_old_ones_stay() {
		let mut mine = folder(
			"Persian",
			vec![row("Persian", 0, "A", "http://a")],
			vec![folder("News", vec![row("Persian", 1, "B", "http://b")], vec![])],
		);
		let up = folder(
			"Persian",
			vec![row("Persian", 0, "A", "http://a"), row("Persian", 3, "D", "http://d")],
			vec![folder(
				"News",
				vec![row("Persian", 1, "B", "http://b"), row("Persian", 2, "C", "http://c")],
				vec![],
			)],
		);
		let got = mine.refresh(&up);
		assert_eq!(got, Refreshed { added: 2, updated: 0 });
		assert_eq!(names(&mine), ["A", "D", "B", "C"]);
		assert_eq!(mine.folders[0].stations.len(), 2, "C went into News");
		assert_eq!(mine.refresh(&up), Refreshed::default(), "a second pass changes nothing");
	}

	#[test]
	fn shifted_row_numbers_never_hide_a_new_station_or_share_an_id() {
		let mut mine = folder(
			"Persian",
			vec![row("Persian", 0, "A", "http://a"), row("Persian", 1, "B", "http://b")],
			vec![],
		);
		// A new station went in at the top: every old row moved down one.
		let up = folder(
			"Persian",
			vec![
				row("Persian", 0, "New", "http://new"),
				row("Persian", 1, "A", "http://a"),
				row("Persian", 2, "B", "http://b"),
			],
			vec![],
		);
		assert_eq!(mine.refresh(&up).added, 1);
		assert_eq!(names(&mine), ["A", "B", "New"]);
		let ids: Vec<String> = mine.all_stations().into_iter().map(|s| s.id).collect();
		assert_eq!(&ids[..2], ["brdir:Persian:0", "brdir:Persian:1"], "old ids untouched");
		assert!(ids[2].starts_with("brdir:Persian:0:"), "the new one's id does not repeat");
	}

	#[test]
	fn a_changed_address_follows_the_directory_the_name_and_id_stay() {
		let mut a = st("a");
		a.name = "My Name".into();
		let mut mine = folder("F", vec![a.clone()], vec![]);
		let mut moved = a.clone();
		moved.name = "Their Name".into();
		moved.url = "http://moved".into();
		let got = mine.refresh(&folder("F", vec![moved], vec![]));
		assert_eq!(got, Refreshed { added: 0, updated: 1 });
		assert_eq!(mine.stations[0].id, "a");
		assert_eq!(mine.stations[0].name, "My Name", "the user's name stays");
		assert_eq!(mine.stations[0].url, "http://moved");
		// A row-numbered station is known by its name once its address is gone.
		let mut mine = folder("F", vec![row("P", 0, "Radio", "http://old")], vec![]);
		let up = folder("F", vec![row("P", 5, "Radio", "http://new")], vec![]);
		assert_eq!(mine.refresh(&up), Refreshed { added: 0, updated: 1 });
		assert_eq!(mine.stations[0].url, "http://new");
		assert_eq!(mine.stations[0].id, "brdir:P:0");
	}

	#[test]
	fn what_the_directory_dropped_stays() {
		let mut mine = folder(
			"F",
			vec![st("keep"), st("gone"), Station { source: Source::Custom, ..st("mine") }],
			vec![],
		);
		let up = folder("F", vec![st("keep")], vec![]);
		assert_eq!(mine.refresh(&up), Refreshed::default());
		assert_eq!(mine.stations.len(), 3);
	}

	#[test]
	fn a_stream_listed_twice_does_not_pile_up() {
		let twice = folder(
			"All",
			vec![],
			vec![
				folder("UK", vec![row("UK", 0, "BBC", "http://bbc")], vec![]),
				folder("News", vec![row("News", 0, "BBC", "http://bbc")], vec![]),
			],
		);
		let mut mine = twice.clone();
		assert_eq!(mine.refresh(&twice), Refreshed::default());
		assert_eq!(mine.refresh(&twice), Refreshed::default());
		assert_eq!(mine.all_stations().len(), 2);
	}

	#[test]
	fn two_saved_stations_of_one_name_do_not_take_the_same_address() {
		let mut mine = folder(
			"F",
			vec![row("P", 0, "Radio", "http://old"), row("P", 1, "Radio", "http://new")],
			vec![],
		);
		let up = folder("F", vec![row("P", 0, "Radio", "http://new")], vec![]);
		assert_eq!(mine.refresh(&up), Refreshed::default());
		assert_eq!(mine.stations[0].url, "http://old");
	}

	#[test]
	fn a_folder_that_moved_during_the_read_is_found_again() {
		let mut lib = Library::default();
		let id = lib.create_collection("C");
		let dest = StationDest::Collection { id: id.clone(), path: vec![] };
		let mut linked = folder("Persian", vec![st("a")], vec![]);
		linked.origin = Some("brdir/Persian".into());
		lib.add_folder_to(&dest, folder("Before", vec![st("z")], vec![])).unwrap();
		lib.add_folder_to(&dest, linked).unwrap();
		let read_at = StationDest::Collection { id: id.clone(), path: vec![1] };
		lib.remove_at(&id, &[0]);
		let up = folder("Persian", vec![st("a"), st("b")], vec![]);
		assert_eq!(lib.refresh_folder(&read_at, "brdir/Persian", &up).unwrap().added, 1);
		lib.remove_at(&id, &[0]);
		assert_eq!(lib.refresh_folder(&read_at, "brdir/Persian", &up), None, "gone is gone");
	}

	#[test]
	fn a_collection_named_like_its_folder_updates_the_folder() {
		let mut lib = Library::default();
		let id = lib.create_collection("Persian");
		let dest = StationDest::Collection { id: id.clone(), path: vec![] };
		let mut linked = folder("Persian", vec![row("Persian", 0, "A", "http://a")], vec![]);
		linked.origin = Some("brdir/Persian".into());
		lib.add_folder_to(&dest, linked).unwrap();
		let inner = StationDest::Collection { id: id.clone(), path: vec![0] };
		assert_eq!(lib.origin_at(&dest), None, "the collection only holds the folder");
		assert_eq!(lib.linked_folders(), vec![(inner, "brdir/Persian".to_string())]);
	}

	#[test]
	fn a_folder_pasted_as_a_collection_keeps_its_link() {
		let mut lib = Library::default();
		let mut linked = folder("Persian", vec![st("a")], vec![]);
		linked.origin = Some("brdir/Persian".into());
		let id = lib.add_folder_as_collection(linked, None);
		let at = StationDest::Collection { id: id.clone(), path: vec![] };
		assert_eq!(lib.linked_folders(), vec![(at.clone(), "brdir/Persian".to_string())]);
		let up = folder("Persian", vec![st("a"), st("b")], vec![]);
		assert_eq!(lib.refresh_folder(&at, "brdir/Persian", &up).unwrap().added, 1);
		assert_eq!(lib.collection_mut(&id).unwrap().stations.len(), 2);
	}

	#[test]
	fn a_station_moved_to_another_folder_is_not_filed_twice() {
		let mut mine = folder("F", vec![], vec![folder("Mine", vec![st("a")], vec![])]);
		let up = folder("F", vec![st("a")], vec![]);
		assert_eq!(mine.refresh(&up), Refreshed::default());
		assert_eq!(mine.all_stations().len(), 1);
	}

	#[test]
	fn filing_again_after_an_edit_keeps_new_rows_with_the_same_number() {
		let mut lib = Library::default();
		let id = lib.create_collection("C");
		let dest = StationDest::Collection { id, path: vec![] };
		let first = folder("P", vec![row("P", 0, "A", "http://a")], vec![]);
		lib.add_folder_to(&dest, first).unwrap();
		let second = folder("P", vec![row("P", 0, "New", "http://new"), row("P", 1, "A", "http://a")], vec![]);
		assert_eq!(lib.add_folder_to(&dest, second), Some(1), "row 0 is a different station now");
	}

	#[test]
	fn old_folders_of_a_playlist_are_recognised_by_their_stations() {
		let persian = folder("Persian", vec![row("Persian", 0, "A", "http://a")], vec![]);
		assert_eq!(persian.inferred_origin().as_deref(), Some("brdir/Persian"));
		let spaced = folder("public radio", vec![row("Public Radio", 2, "A", "http://a")], vec![]);
		assert_eq!(spaced.inferred_origin().as_deref(), Some("brdir/Public%20Radio"));
		let dashed = folder(
			"Jazz Blues",
			vec![Station { id: "recommended:jazz-blues:4".into(), source: Source::Recommended, ..st("x") }],
			vec![],
		);
		assert_eq!(dashed.inferred_origin().as_deref(), Some("recommended/jazz-blues"));
		let renamed = folder("Mine", vec![row("Persian", 0, "A", "http://a")], vec![]);
		assert_eq!(renamed.inferred_origin(), None, "a folder the user named is not guessed at");
		let own_added = folder("Persian", vec![row("Persian", 0, "A", "http://a"), st("rb")], vec![]);
		assert_eq!(own_added.inferred_origin().as_deref(), Some("brdir/Persian"), "the user's own station");
		let updated = folder("Persian", vec![row("Persian", 0, "A:x", "http://a")], vec![]);
		assert_eq!(updated.inferred_origin().as_deref(), Some("brdir/Persian"));
		let mixed = folder("Persian", vec![row("Persian", 0, "A", "http://a"), row("UK", 0, "B", "http://b")], vec![]);
		assert_eq!(mixed.inferred_origin(), None, "two playlists");
		assert_eq!(Folder::new("Empty").inferred_origin(), None);
	}

	#[test]
	fn refreshing_a_folder_links_it_and_the_link_survives_saving() {
		let mut lib = Library::default();
		let id = lib.create_collection("C");
		let dest = StationDest::Collection { id: id.clone(), path: vec![] };
		let mut jazz = folder("Jazz", vec![st("a")], vec![]);
		jazz.origin = Some("rb/tag/jazz".into());
		lib.add_folder_to(&dest, jazz).unwrap();
		let at = StationDest::Collection { id: id.clone(), path: vec![0] };
		let up = folder("Jazz", vec![st("a"), st("b")], vec![]);
		let got = lib.refresh_folder(&at, "rb/tag/jazz", &up).unwrap();
		assert_eq!(got.added, 1);
		assert_eq!(lib.origin_at(&at).as_deref(), Some("rb/tag/jazz"));
		assert_eq!(lib.linked_folders(), vec![(at.clone(), "rb/tag/jazz".to_string())]);
		let json = serde_json::to_string(&lib).unwrap();
		let back: Library = serde_json::from_str(&json).unwrap();
		assert_eq!(back.origin_at(&at).as_deref(), Some("rb/tag/jazz"));
		assert!(!serde_json::to_string(&Folder::new("x")).unwrap().contains("origin"));
	}

	#[test]
	fn a_linked_folder_covers_the_folders_inside_it() {
		let mut lib = Library::default();
		let id = lib.create_collection("C");
		let dest = StationDest::Collection { id: id.clone(), path: vec![] };
		let mut outer = folder("All", vec![], vec![folder("Persian", vec![row("Persian", 0, "A", "http://a")], vec![])]);
		outer.origin = Some("brdir".into());
		lib.add_folder_to(&dest, outer).unwrap();
		let got = lib.linked_folders();
		assert_eq!(got.len(), 1);
		assert_eq!(got[0].1, "brdir");
	}
}
