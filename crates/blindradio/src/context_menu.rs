//! The Applications key menu: about the item focused, or `Nothing to do here`.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use blindradio_core::import;
use blindradio_core::library::{CUSTOM, Folder, Library, StationDest};
use blindradio_core::station::Station;
use wx_utils::prompt_text;
use wxdragon::prelude::*;

use crate::action::Action;
use crate::app::App;
use crate::main_window::{dispatch, escape};
use crate::menus::favorite_label;
use crate::strings as s;

/// What the menu is about.
pub enum Target<'a> {
	Station(&'a Station),
	/// `custom` is Custom Stations, which cannot be renamed or deleted.
	Collection {
		custom: bool,
	},
	/// A category, Load More, an empty list.
	Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Item {
	Play,
	/// True when the station is a favorite already: the item removes it.
	Favorite(bool),
	CopyUrl,
	CopyStation,
	CutStation,
	PasteStation,
	/// The folder clipboard, on folder and list rows (Paste Folder
	/// Here on station rows too): see `apply_folder`.
	CopyFolder,
	CutFolder,
	PasteFolder,
	PasteFolderInside,
	/// A folder filed from a directory: read it again.
	UpdateFolder,
	EditStation,
	FindReplacement,
	StationInfo,
	/// The station's page, where it has one.
	Website,
	/// Another station of the same list.
	PlayRandom,
	Export,
	/// Every collection but Custom Stations: id, name, holds the station.
	AddToCollection(Vec<(String, String, bool)>),
	/// The same collections alone, as top-level check items (Add to Collection).
	Collections(Vec<(String, String, bool)>),
	NewCollection,
	/// Every other collection, id and name (Add All to Collection).
	AddAllTo(Vec<(String, String)>),
	/// A directory's folder: every collection but Custom Stations, id and
	/// name, then New Collection (Add to Collection).
	AddFolderTo(Vec<(String, String)>),
	/// Every favorites folder: its path and its display name.
	AddToFavoriteFolder(Vec<(Vec<usize>, String)>),
	/// Every folder of every collection, Custom Stations included:
	/// collection id, folder path, "Collection / Folder" label.
	AddToCollectionFolder(Vec<(String, Vec<usize>, String)>),
	/// Every folder of one collection: its path and its display name.
	MoveToFolder(StationDest, Vec<(Vec<usize>, String)>),
	DeleteCustom,
	Rename,
	Delete,
	/// A new folder inside the collection or folder the menu is on;
	/// the views that offer it own the prompt and the save.
	NewFolder,
}

/// What the user chose.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Choice {
	/// Internal menu choice: open the folder tree for this item.
	PickFolder(usize),
	Play,
	Favorite,
	CopyUrl,
	CopyStation,
	CutStation,
	PasteStation,
	/// The folder clipboard, on folder and list rows (Paste Folder
	/// Here on station rows too): see `apply_folder`.
	CopyFolder,
	CutFolder,
	PasteFolder,
	PasteFolderInside,
	UpdateFolder,
	EditStation,
	FindReplacement,
	StationInfo,
	Website,
	PlayRandom,
	Export,
	/// Into or out of the collection with this id.
	Toggle(String),
	NewCollection,
	/// Every station of the source collection into the collection with this id.
	AddAllTo(String),
	/// Into the favorites folder at this path.
	AddToFavoriteFolder(Vec<usize>),
	/// Into the folder at this path of the collection with this id.
	AddToCollectionFolder(String, Vec<usize>),
	/// Into the folder at this path of the station's own collection.
	MoveToFolder(Vec<usize>),
	DeleteCustom,
	Rename,
	Delete,
	NewFolder,
}

/// The menu's items, or the message said instead of a menu.
/// `has_clip` is a station sitting on the clipboard: Paste joins the
/// menu of a held station (it lands in that station's folder).
pub fn items_for(
	target: &Target,
	lib: &Library,
	has_clip: bool,
) -> Result<Vec<Item>, String> {
	match target {
		Target::Station(st) => {
			let mut items = vec![
				Item::Play,
				Item::Favorite(lib.is_favorite_station(st)),
				Item::CopyUrl,
				Item::StationInfo,
				Item::CopyStation,
				Item::Export,
				Item::AddToCollection(
					lib.collections
						.iter()
						.filter(|c| c.id != CUSTOM)
						.map(|c| (c.id.clone(), c.name.clone(), c.contains_station(st)))
						.collect(),
				),
			];
			// Only a held station can be edited: a directory or network
			// station exists nowhere in the library to save the change to.
			if lib.holds_station(&st.id) {
				items.insert(3, Item::EditStation);
				// Cut and Paste need a home to take from / land beside.
				items.insert(6, Item::CutStation);
				if has_clip {
					items.insert(7, Item::PasteStation);
				}
				items.insert(4, Item::FindReplacement);
			}
			if website(st).is_some() {
				let at = items.iter().position(|i| *i == Item::StationInfo).map_or(items.len(), |i| i + 1);
				items.insert(at, Item::Website);
			}
			push_folder_menus(lib, &mut items);
			// Imported stations get `custom:` ids too, so only Custom Stations membership counts.
			let custom = lib
				.collections
				.iter()
				.find(|c| c.id == CUSTOM)
				.is_some_and(|c| c.contains_id(&st.id));
			if custom {
				items.push(Item::DeleteCustom);
			}
			Ok(items)
		}
		Target::Collection { custom: false } => {
			let mut items = vec![Item::NewFolder];
			// Paste lands at the collection's own level, beside its
			// folders: a station need not live in a subfolder.
			if has_clip {
				items.push(Item::PasteStation);
			}
			items.extend([Item::Rename, Item::Delete, Item::Export]);
			Ok(items)
		}
		// Custom Stations cannot be renamed, but it deletes and exports.
		Target::Collection { custom: true } => {
			let mut items = vec![Item::NewFolder];
			if has_clip {
				items.push(Item::PasteStation);
			}
			items.extend([Item::Delete, Item::Export]);
			Ok(items)
		}
		Target::Other => Err(s::nothing_to_do()),
	}
}

/// The station's page, when a browser can open it.
pub fn website(station: &Station) -> Option<&str> {
	station.details.homepage.as_deref().filter(|url| crate::help::is_web(url))
}

/// Add to Favorites Folder and Add to Collection Folder, when such folders exist.
fn push_folder_menus(lib: &Library, items: &mut Vec<Item>) {
	if !lib.fav_folders.is_empty() {
		items.push(Item::AddToFavoriteFolder(fav_folder_list(lib)));
	}
	let collection_folders = lib.collection_folder_list();
	if !collection_folders.is_empty() {
		items.push(Item::AddToCollectionFolder(collection_folders));
	}
}

/// The menu of a directory's folder: where the whole folder can be filed.
pub fn folder_items(lib: &Library) -> Vec<Item> {
	let mut items = vec![
		Item::Favorite(false),
		Item::AddFolderTo(
			lib.collections
				.iter()
				.filter(|c| c.id != CUSTOM)
				.map(|c| (c.id.clone(), c.name.clone()))
				.collect(),
		),
	];
	push_folder_menus(lib, &mut items);
	items
}

/// Every favorites folder with its path, parents first, names joined.
pub fn fav_folder_list(lib: &Library) -> Vec<(Vec<usize>, String)> {
	fn walk(
		folders: &[blindradio_core::library::Folder],
		base: &[usize],
		names: &str,
		out: &mut Vec<(Vec<usize>, String)>,
	) {
		for (i, f) in folders.iter().enumerate() {
			let mut path = base.to_vec();
			path.push(i);
			let label = if names.is_empty() {
				f.name.clone()
			} else {
				format!("{names} / {}", f.name)
			};
			out.push((path.clone(), label.clone()));
			walk(&f.folders, &path, &label, out);
		}
	}
	let mut out = Vec::new();
	walk(&lib.fav_folders, &[], "", &mut out);
	out
}

const FIRST_ID: Id = ID_HIGHEST + 5000;
const PLAYING_INFO_ID: Id = FIRST_ID - 1;

/// Pops the menu up on `window` and waits; `None` when it was dismissed. While something plays,
/// every menu also has the playing station's info, whatever row it is on; that is done here.
pub fn popup(app: &Rc<RefCell<App>>, window: &dyn WxWidget, items: &[Item]) -> Option<Choice> {
	// The list of collections alone is a picker, not a menu about a row.
	let playing = app.borrow().tuner.playing().is_some()
		&& !items.iter().any(|item| matches!(item, Item::Collections(_)));
	let mut choices = Vec::new();
	let mut add = |c: Choice| {
		choices.push(c);
		FIRST_ID + choices.len() as Id - 1
	};
	let chosen = Rc::new(Cell::new(None));
	let catch = |menu: &Menu| {
		let chosen = chosen.clone();
		menu.on_selected(move |e| {
			e.event.skip(false);
			chosen.set(Some(e.get_id()));
		});
	};
	let mut menu = Menu::builder().build();
	catch(&menu);
	for (index, item) in items.iter().enumerate() {
		match item {
			Item::Play => {
				menu.append(add(Choice::Play), &s::play_item(), "", ItemKind::Normal);
			}
			Item::Favorite(is) => {
				menu.append(
					add(Choice::Favorite),
					&favorite_label(*is),
					"",
					ItemKind::Normal,
				);
			}
			Item::CopyUrl => {
				menu.append(add(Choice::CopyUrl), &s::copy_url(), "", ItemKind::Normal);
			}
			Item::CopyStation => {
				menu.append(
					add(Choice::CopyStation),
					&s::copy_station_item(),
					"",
					ItemKind::Normal,
				);
			}
			Item::CutStation => {
				menu.append(
					add(Choice::CutStation),
					&s::cut_station_item(),
					"",
					ItemKind::Normal,
				);
			}
			Item::PasteStation => {
				menu.append(
					add(Choice::PasteStation),
					&s::paste_station_item(),
					"",
					ItemKind::Normal,
				);
			}
			Item::CopyFolder => {
				menu.append(add(Choice::CopyFolder), &s::copy_folder_item(), "", ItemKind::Normal);
			}
			Item::CutFolder => {
				menu.append(add(Choice::CutFolder), &s::cut_folder_item(), "", ItemKind::Normal);
			}
			Item::PasteFolder => {
				menu.append(add(Choice::PasteFolder), &s::paste_folder_item(), "", ItemKind::Normal);
			}
			Item::PasteFolderInside => {
				menu.append(
					add(Choice::PasteFolderInside),
					&s::paste_folder_inside_item(),
					"",
					ItemKind::Normal,
				);
			}
			Item::UpdateFolder => {
				menu.append(
					add(Choice::UpdateFolder),
					&s::update_folder_item(),
					"",
					ItemKind::Normal,
				);
			}
			Item::EditStation => {
				menu.append(
					add(Choice::EditStation),
					&s::edit_station_item(),
					"",
					ItemKind::Normal,
				);
			}
			Item::FindReplacement => {
				menu.append(
					add(Choice::FindReplacement),
					&s::find_replacement(),
					"",
					ItemKind::Normal,
				);
			}
			Item::Website => {
				menu.append(add(Choice::Website), &s::open_station_website(), "", ItemKind::Normal);
			}
			Item::PlayRandom => {
				menu.append(add(Choice::PlayRandom), &s::play_random_here(), "", ItemKind::Normal);
			}
			Item::StationInfo => {
				menu.append(
					add(Choice::StationInfo),
					&s::station_info_item(),
					"",
					ItemKind::Normal,
				);
			}
			Item::Export => {
				menu.append(add(Choice::Export), &s::export(), "", ItemKind::Normal);
			}
			Item::NewFolder => {
				menu.append(
					add(Choice::NewFolder),
					&s::new_folder(),
					"",
					ItemKind::Normal,
				);
			}
			Item::AddToCollection(collections) => {
				let sub = Menu::builder().build();
				// wx sends a submenu's choice to the submenu first.
				catch(&sub);
				for (id, name, holds) in collections {
					let item = sub.append(
						add(Choice::Toggle(id.clone())),
						&escape(name),
						"",
						ItemKind::Check,
					);
					if let Some(item) = item {
						item.check(*holds);
					}
				}
				if !collections.is_empty() {
					sub.append_separator();
				}
				sub.append(
					add(Choice::NewCollection),
					&s::new_collection(),
					"",
					ItemKind::Normal,
				);
				menu.append_submenu(sub, &s::add_to_collection_sub(), "");
			}
			Item::Collections(collections) => {
				for (id, name, holds) in collections {
					let item = menu.append(
						add(Choice::Toggle(id.clone())),
						&escape(name),
						"",
						ItemKind::Check,
					);
					if let Some(item) = item {
						item.check(*holds);
					}
				}
				if !collections.is_empty() {
					menu.append_separator();
				}
			}
			Item::NewCollection => {
				menu.append(
					add(Choice::NewCollection),
					&s::new_collection(),
					"",
					ItemKind::Normal,
				);
			}
			Item::AddAllTo(collections) => {
				let sub = Menu::builder().build();
				catch(&sub);
				for (id, name) in collections {
					sub.append(
						add(Choice::AddAllTo(id.clone())),
						&escape(name),
						"",
						ItemKind::Normal,
					);
				}
				menu.append_submenu(sub, &s::add_all_sub(), "");
			}
			Item::AddFolderTo(collections) => {
				let sub = Menu::builder().build();
				catch(&sub);
				for (id, name) in collections {
					sub.append(
						add(Choice::AddAllTo(id.clone())),
						&escape(name),
						"",
						ItemKind::Normal,
					);
				}
				if !collections.is_empty() {
					sub.append_separator();
				}
				sub.append(
					add(Choice::NewCollection),
					&s::new_collection(),
					"",
					ItemKind::Normal,
				);
				menu.append_submenu(sub, &s::add_to_collection_sub(), "");
			}
			Item::AddToFavoriteFolder(_) => {
				menu.append(add(Choice::PickFolder(index)), &s::add_to_fav_folder(), "", ItemKind::Normal);
			}
			Item::AddToCollectionFolder(_) => {
				menu.append(add(Choice::PickFolder(index)), &s::add_to_collection_folder(), "", ItemKind::Normal);
			}
			Item::MoveToFolder(_, _) => {
				menu.append(add(Choice::PickFolder(index)), &s::move_to_folder(), "", ItemKind::Normal);
			}
			Item::DeleteCustom => {
				menu.append(
					add(Choice::DeleteCustom),
					&s::delete_custom(),
					"",
					ItemKind::Normal,
				);
			}
			Item::Rename => {
				menu.append(add(Choice::Rename), &s::rename_item(), "", ItemKind::Normal);
			}
			Item::Delete => {
				menu.append(add(Choice::Delete), &s::delete_item(), "", ItemKind::Normal);
			}
		}
	}
	if playing {
		menu.append(PLAYING_INFO_ID, &s::playing_station_info(), "", ItemKind::Normal);
	}
	open_on_first_item(window);
	// wxMSW dispatches the choice before `popup_menu` returns.
	window.popup_menu(&mut menu, None);
	crate::speech::focus_returning();
	if chosen.get()? == PLAYING_INFO_ID {
		dispatch(app, Action::PlayingStationInfo);
		return None;
	}
	let i = usize::try_from(chosen.get()?.checked_sub(FIRST_ID)?).ok()?;
	let choice = choices.get(i)?.clone();
	if let Choice::PickFolder(index) = choice {
		return pick_folder(app, window, &items[index]);
	}
	Some(choice)
}

fn pick_folder(app: &Rc<RefCell<App>>, parent: &dyn WxWidget, item: &Item) -> Option<Choice> {
	let (title, allowed) = match item {
		Item::AddToFavoriteFolder(folders) => (
			s::add_to_fav_folder(),
			folders
				.iter()
				.map(|(path, _)| StationDest::Favorites(path.clone()))
				.collect(),
		),
		Item::AddToCollectionFolder(folders) => (
			s::add_to_collection_folder(),
			folders
				.iter()
				.map(|(id, path, _)| StationDest::Collection {
					id: id.clone(),
					path: path.clone(),
				})
				.collect(),
		),
		Item::MoveToFolder(home, folders) => (
			s::move_to_folder(),
			folders
				.iter()
				.map(|(path, _)| match home {
					StationDest::Favorites(_) => StationDest::Favorites(path.clone()),
					StationDest::Collection { id, .. } => StationDest::Collection {
						id: id.clone(),
						path: path.clone(),
					},
				})
				.collect(),
		),
		_ => return None,
	};
	// Release the app borrow before the nested modal pumps timers and other events.
	let lib = app.borrow().library.clone();
	let dest =
		crate::dialogs::destination::choose(parent, &lib, &crate::menus::plain(&title), allowed)?;
	Some(match (item, dest) {
		(
			Item::MoveToFolder(_, _),
			StationDest::Favorites(path) | StationDest::Collection { path, .. },
		) => Choice::MoveToFolder(path),
		(_, StationDest::Favorites(path)) => Choice::AddToFavoriteFolder(path),
		(_, StationDest::Collection { id, path }) => Choice::AddToCollectionFolder(id, path),
	})
}

/// A Win32 popup menu opens with nothing highlighted. A Down key queued before its loop starts
/// puts it on the first item, like the menu bar; the menu loop takes it, the list never sees it.
#[cfg(windows)]
fn open_on_first_item(window: &dyn WxWidget) {
	const WM_KEYDOWN: u32 = 0x0100;
	const VK_DOWN: usize = 0x28;
	#[link(name = "user32")]
	unsafe extern "system" {
		fn PostMessageW(hwnd: *mut std::ffi::c_void, msg: u32, wparam: usize, lparam: isize)
		-> i32;
	}
	// SAFETY: posting to a live window of this thread; a stale handle only fails the call.
	unsafe {
		PostMessageW(window.get_handle(), WM_KEYDOWN, VK_DOWN, 0);
	}
}

#[cfg(not(windows))]
fn open_on_first_item(_: &dyn WxWidget) {}

/// The Export… flow shared by every menu: a save dialog named after
/// `name`, then the stations (and folders, as M3U groups) written with
/// the same writer the Collections and Favorites windows use.
pub fn export_playlist(
	app: &Rc<RefCell<App>>,
	parent: &dyn WxWidget,
	name: &str,
	stations: &[Station],
	folders: &[Folder],
) {
	if let Some(said) = export_dialog(parent, name, stations, folders) {
		app.borrow_mut().say(&said);
	}
}

/// The save dialog and the write; what to say, None when it was cancelled.
/// For a bridge callback, which holds the app already and says it there.
pub fn export_dialog(
	parent: &dyn WxWidget,
	name: &str,
	stations: &[Station],
	folders: &[Folder],
) -> Option<String> {
	let file = FileDialog::builder(parent)
		.with_message(&crate::menus::plain(&s::export()))
		.with_default_file(&format!("{}{}", name, s::m3u_extension()))
		.with_wildcard(&s::playlists_filter())
		.with_style(FileDialogStyle::Save | FileDialogStyle::OverwritePrompt)
		.build();
	if file.show_modal() != ID_OK {
		return None;
	}
	let path = file.get_path()?;
	let count = stations.len()
		+ folders
			.iter()
			.map(|f| f.all_stations().len())
			.sum::<usize>();
	Some(match import::export_m3u_tree(stations, folders, std::path::Path::new(&path)) {
		Ok(()) => format!("{}{}", s::exported(), count),
		Err(e) => {
			eprintln!("export: {e}");
			s::not_saved().to_owned()
		}
	})
}

/// Asked before a folder or a collection goes: names what goes with it.
pub fn delete_question(name: &str, count: usize) -> String {
	if count > 0 {
		s::delete_with_stations(count).replace("{name}", name)
	} else {
		format!("{}{name}?", s::delete_prefix())
	}
}

/// The folder clipboard items a folder or list row offers: Copy, Cut
/// (`cut`: not Custom Stations itself), and with a folder on the
/// clipboard, Paste Folder Here and Paste Folder Inside. A folder filed
/// from a directory also offers Update from Directory.
pub fn folder_clip_items(app: &App, cut: bool) -> Vec<Item> {
	let mut items = vec![Item::CopyFolder];
	if cut {
		items.push(Item::CutFolder);
	}
	if app.focused_folder_origin().is_some() {
		items.push(Item::UpdateFolder);
	}
	if app.folder_clip.is_some() {
		items.extend([Item::PasteFolder, Item::PasteFolderInside]);
	}
	items
}

/// Runs a folder clipboard choice; false for any other choice.
pub fn apply_folder(app: &Rc<RefCell<App>>, choice: &Choice) -> bool {
	let mut a = app.borrow_mut();
	match choice {
		Choice::CopyFolder => a.copy_folder_here(false),
		Choice::CutFolder => a.copy_folder_here(true),
		Choice::PasteFolder => a.paste_folder_here(),
		Choice::PasteFolderInside => a.paste_folder_inside(),
		Choice::UpdateFolder => {
			if let Some(at) = a.focused_folder() {
				a.update_folders(Some(at), |_| {});
			}
		}
		_ => return false,
	}
	true
}

/// Runs a station menu choice.
pub fn apply(app: &Rc<RefCell<App>>, parent: &dyn WxWidget, station: &Station, choice: Choice) {
	if apply_folder(app, &choice) {
		return;
	}
	let action = match choice {
		Choice::Play => Action::Play,
		Choice::Favorite => Action::ToggleFavorite,
		Choice::CopyUrl => Action::CopyUrl,
		Choice::CopyStation => return app.borrow_mut().copy_station(station, false),
		Choice::CutStation => return app.borrow_mut().copy_station(station, true),
		Choice::PasteStation => return app.borrow_mut().paste_near(station),
		Choice::EditStation => Action::EditStation,
		Choice::FindReplacement => {
			find_replacement(app, parent, station);
			return;
		}
		Choice::StationInfo => Action::StationInfo,
		Choice::Website => {
			if !website(station).is_some_and(crate::help::open_page) {
				app.borrow_mut().say(&s::no_browser());
			}
			return;
		}
		Choice::Toggle(id) => return app.borrow_mut().toggle_in_collection(&id, station),
		Choice::NewCollection => {
			// Modal: outside the borrow.
			if let Some(name) = prompt_text(parent, s::collection_name(), &s::new_collection_title()) {
				app.borrow_mut().add_to_new_collection(&name, station);
			}
			return;
		}
		Choice::DeleteCustom => {
			// Out of Custom Stations wherever it was chosen: copies in lists and collections stay.
			app.borrow_mut().delete_custom(&station.id);
			return;
		}
		Choice::AddToFavoriteFolder(path) => {
			return app.borrow_mut().add_favorite_to(&path, station);
		}
		Choice::AddToCollectionFolder(id, path) => {
			return app.borrow_mut().add_to_collection_folder(&id, &path, station);
		}
		Choice::Export => {
			return export_playlist(
				app,
				parent,
				&station.name,
				std::slice::from_ref(station),
				&[],
			);
		}
		// List and collection owners handle their own.
		Choice::Rename
		| Choice::PlayRandom
		| Choice::PickFolder(_)
		| Choice::Delete
		| Choice::CopyFolder
		| Choice::CutFolder
		| Choice::PasteFolder
		| Choice::PasteFolderInside
		| Choice::UpdateFolder
		| Choice::NewFolder
		| Choice::AddAllTo(_)
		| Choice::MoveToFolder(_) => return,
	};
	app.borrow_mut().selected = Some(station.clone());
	dispatch(app, action);
}

/// A successful repair gives the owning list the new URL for its local snapshot.
pub fn find_replacement(app: &Rc<RefCell<App>>, parent: &dyn WxWidget, station: &Station) -> Option<String> {
	let (next, repaired) = crate::dialogs::replacement::show(app, parent, station);
	if let Some(next) = next {
		dispatch(app, next);
	}
	repaired
}

#[cfg(test)]
mod tests {
	use super::*;
	use blindradio_core::station::Source;

	fn station(id: &str) -> Station {
		Station {
			id: id.into(),
			name: id.into(),
			url: format!("http://{id}"),
			source: Source::RadioBrowser,
			info: None,
			details: Default::default(),
		}
	}

	#[test]
	fn directory_folder_files_anywhere_but_custom_root() {
		let mut lib = Library::default();
		assert_eq!(
			folder_items(&lib),
			vec![Item::Favorite(false), Item::AddFolderTo(vec![])],
			"no folders yet: no folder menus, New Collection still reachable"
		);
		let jazz = lib.create_collection("Jazz");
		lib.add_custom("Mine", "http://mine");
		lib.collection_mut(&jazz).unwrap().add_folder(&[], "Rock");
		lib.add_fav_folder(&[], "Saved");
		let items = folder_items(&lib);
		assert_eq!(
			items[1],
			Item::AddFolderTo(vec![(jazz.clone(), "Jazz".into())]),
			"Custom Stations is not offered"
		);
		assert_eq!(items[2], Item::AddToFavoriteFolder(vec![(vec![0], "Saved".into())]));
		assert_eq!(
			items[3],
			Item::AddToCollectionFolder(vec![(jazz, vec![0], "Jazz / Rock".into())])
		);
	}

	#[test]
	fn only_a_web_page_can_be_opened() {
		let mut st = station("kiwi:1");
		assert_eq!(website(&st), None);
		st.details.homepage = Some("file:///etc/passwd".into());
		assert_eq!(website(&st), None);
		st.details.homepage = Some("HTTPS://kiwi.example/".into());
		let items = items_for(&Target::Station(&st), &Library::default(), false).unwrap();
		assert_eq!(items[3..5], [Item::StationInfo, Item::Website]);
	}

	#[test]
	fn context_menu_items_for() {
		let mut lib = Library::default();
		let jazz = lib.create_collection("Jazz");
		let news = lib.create_collection("News");
		let rb = station("rb:1");
		lib.toggle_in_collection(&news, &rb);
		lib.toggle_favorite(&rb);
		let mine = lib.add_custom("Mine", "http://mine");

		assert_eq!(
			items_for(&Target::Station(&rb), &lib, false),
			Ok(vec![
				Item::Play,
				Item::Favorite(true),
				Item::CopyUrl,
				Item::EditStation,
				Item::FindReplacement,
				Item::StationInfo,
				Item::CopyStation,
				Item::CutStation,
				Item::Export,
				Item::AddToCollection(vec![
					(jazz.clone(), "Jazz".into(), false),
					(news.clone(), "News".into(), true),
				]),
			])
		);
		// A station on the clipboard adds Paste beside a held station.
		assert_eq!(
			items_for(&Target::Station(&rb), &lib, true),
			Ok(vec![
				Item::Play,
				Item::Favorite(true),
				Item::CopyUrl,
				Item::EditStation,
				Item::FindReplacement,
				Item::StationInfo,
				Item::CopyStation,
				Item::CutStation,
				Item::PasteStation,
				Item::Export,
				Item::AddToCollection(vec![
					(jazz.clone(), "Jazz".into(), false),
					(news.clone(), "News".into(), true),
				]),
			])
		);
		// Imported stations carry `custom:` ids but are not in Custom Stations.
		let imported = Station {
			id: "custom:starter".into(),
			..station("Serrebi One")
		};
		assert_eq!(
			items_for(&Target::Station(&imported), &lib, true),
			Ok(vec![
				Item::Play,
				Item::Favorite(false),
				Item::CopyUrl,
				Item::StationInfo,
				Item::CopyStation,
				Item::Export,
				Item::AddToCollection(vec![
					(jazz.clone(), "Jazz".into(), false),
					(news.clone(), "News".into(), false),
				]),
			])
		);
		// Custom Stations is not togglable; own stations can be deleted.
		assert_eq!(
			items_for(&Target::Station(&mine), &lib, false),
			Ok(vec![
				Item::Play,
				Item::Favorite(false),
				Item::CopyUrl,
				Item::EditStation,
				Item::FindReplacement,
				Item::StationInfo,
				Item::CopyStation,
				Item::CutStation,
				Item::Export,
				Item::AddToCollection(vec![
					(jazz, "Jazz".into(), false),
					(news, "News".into(), false),
				]),
				Item::DeleteCustom,
			])
		);
		assert_eq!(
			items_for(&Target::Collection { custom: false }, &lib, false),
			Ok(vec![
				Item::NewFolder,
				Item::Rename,
				Item::Delete,
				Item::Export
			])
		);
		assert_eq!(
			items_for(&Target::Collection { custom: true }, &lib, false),
			Ok(vec![Item::NewFolder, Item::Delete, Item::Export])
		);
		// A station on the clipboard can be pasted at a collection's
		// own level, not only beside another station.
		assert_eq!(
			items_for(&Target::Collection { custom: false }, &lib, true),
			Ok(vec![
				Item::NewFolder,
				Item::PasteStation,
				Item::Rename,
				Item::Delete,
				Item::Export
			])
		);
		assert_eq!(
			items_for(&Target::Collection { custom: true }, &lib, true),
			Ok(vec![Item::NewFolder, Item::PasteStation, Item::Delete, Item::Export])
		);
		assert_eq!(
			items_for(&Target::Other, &lib, false),
			Err("Nothing to do here".to_string())
		);
	}
}
