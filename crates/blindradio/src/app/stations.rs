//! Station clipboard and filing: copy, cut, paste, favorites, collections.

use blindradio_core::library::{CUSTOM, FolderPasteError, LibraryError, Refreshed, StationDest};
use blindradio_core::sources::{ADD_CAP, Sort};

use super::*;

/// One folder's directory read: where it is filed, where it came from, what came back.
type FolderRead = (
	StationDest,
	String,
	blindradio_core::Result<(Vec<Station>, Vec<Folder>)>,
);

/// A tree row's place as the library names it.
fn place((id, path): (String, Vec<usize>)) -> StationDest {
	if id == FAVORITES_LIST {
		StationDest::Favorites(path)
	} else {
		StationDest::Collection { id, path }
	}
}

fn paste_place(d: PasteDest) -> StationDest {
	match d {
		PasteDest::Collection(id, path) => StationDest::Collection { id, path },
		PasteDest::Favorites(path) => StationDest::Favorites(path),
	}
}

impl App {
	/// Add to Collection: says which way it went.
	pub fn toggle_in_collection(&mut self, id: &str, station: &Station) {
		let Some(name) = self
			.library
			.collections
			.iter()
			.find(|c| c.id == id)
			.map(|c| c.name.clone())
		else {
			return;
		};
		let added = self.library.toggle_in_collection(id, station);
		let prefix = if added { s::added_to() } else { s::removed_from() };
		self.say(&format!("{prefix}{name}"));
		self.save_library();
		self.refresh_dial();
	}

	/// The list the main tree's focused row stands in. None behind a dialog,
	/// and while the Filter box flattens the tree: its rows show no folders.
	pub(super) fn tree_home(&self) -> Option<PasteDest> {
		if self.dialog_open || !self.dial_filter.is_empty() {
			return None;
		}
		let (id, path) = self
			.win
			.stations
			.selected_home(&self.library, self.settings.main_list.as_deref())?;
		Some(if id == FAVORITES_LIST {
			PasteDest::Favorites(path)
		} else {
			PasteDest::Collection(id, path)
		})
	}

	/// The station Ctrl+C and Ctrl+X act on. `selected` outlives a move onto a main tree
	/// folder, so there the row itself decides; the dialogs empty `selected` on their folders.
	pub(super) fn focused_station(&self) -> Option<Station> {
		if self.dialog_open {
			return self.selected.clone();
		}
		let rows = self.win.stations.stations();
		self.win.stations.current().and_then(|i| rows.get(i).cloned())
	}

	/// Copy or cut a station onto the clipboard. A cut station stays
	/// where it is until Paste takes it out of its home.
	pub fn copy_station(&mut self, station: &Station, cut: bool) {
		// The focused row is the copy meant, when it shows this station: a cut
		// takes that copy out, not the first one filed.
		let rows = self.win.stations.stations();
		let on_row = self
			.win
			.stations
			.current()
			.and_then(|i| rows.get(i))
			.is_some_and(|s| s.id == station.id);
		let focused = self
			.paste_home
			.clone()
			.or_else(|| self.tree_home().filter(|_| on_row));
		let (from_collection, from_favorites, from_path) =
			match PasteDest::for_station(&self.library, &station.id, focused.as_ref()) {
				Some(PasteDest::Collection(id, path)) => (Some(id), false, path),
				Some(PasteDest::Favorites(path)) => (None, true, path),
				None => (None, false, Vec::new()),
			};
		self.station_clip = Some(Clip {
			station: station.clone(),
			cut,
			from_collection,
			from_favorites,
			from_path,
		});
		self.folder_clip = None;
		let prefix = if cut { s::cut_said() } else { s::copied_station() };
		self.say(&format!("{prefix}{}", station.name));
	}

	/// The folder or list row Copy and Cut act on: Browse's, else the main tree's.
	pub(crate) fn focused_folder(&self) -> Option<StationDest> {
		if self.dialog_open {
			return self.dialog_folder.clone();
		}
		self.win.stations.selected_folder().map(place)
	}

	/// Where Paste puts a folder from the focused row: on that row's own
	/// level. A folder row's folder lands beside it, a station row's in its
	/// list, and a top row of All Lists makes a list of its own beside it.
	fn folder_target_here(&self) -> Option<FolderTarget> {
		if self.dialog_open {
			return self.folder_dest.clone();
		}
		if !self.dial_filter.is_empty() {
			return None;
		}
		match self.win.stations.selected_folder() {
			Some((id, path)) if path.is_empty() => {
				Some(FolderTarget::NewCollection { after: Some(id) })
			}
			Some((id, mut path)) => {
				path.pop();
				Some(FolderTarget::Into(place((id, path))))
			}
			None => self.tree_home().map(|d| FolderTarget::Into(paste_place(d))),
		}
	}

	/// Copy or Cut on a folder or list row: the folder goes onto the
	/// clipboard with everything under it.
	pub fn copy_folder_here(&mut self, cut: bool) {
		let Some(from) = self.focused_folder() else {
			return self.say(&if cut { s::nothing_to_cut() } else { s::nothing_to_copy() });
		};
		if cut
			&& matches!(&from, StationDest::Collection { id, path } if id == CUSTOM && path.is_empty())
		{
			return self.say(&LibraryError::CustomFixed.to_string());
		}
		let Some(folder) = self.library.folder_snapshot(&from) else {
			return self.say(&if cut { s::nothing_to_cut() } else { s::nothing_to_copy() });
		};
		let prefix = if cut { s::cut_said() } else { s::copied_station() };
		self.say(&format!("{prefix}{}", folder.name));
		self.station_clip = None;
		self.folder_clip = Some(FolderClip { folder, cut, from });
	}

	/// Paste of a folder from the focused row (Ctrl+V, the menus' Paste Folder).
	pub fn paste_folder_here(&mut self) {
		match self.folder_target_here() {
			Some(to) => self.paste_folder(to),
			None => self.say(&s::nowhere_to_paste()),
		}
	}

	/// Paste Folder Inside: into the focused folder or list itself.
	pub fn paste_folder_inside(&mut self) {
		match self.focused_folder() {
			Some(at) => self.paste_folder(FolderTarget::Into(at)),
			None => self.say(&s::nowhere_to_paste()),
		}
	}

	/// The clipboard folder lands at `to`; a cut one leaves its old place.
	pub fn paste_folder(&mut self, to: FolderTarget) {
		let Some(clip) = self.folder_clip.clone() else {
			return self.say(&s::nothing_to_paste());
		};
		let name = clip.folder.name.clone();
		let into = match &to {
			FolderTarget::Into(d) => Some(self.list_name(d)),
			FolderTarget::NewCollection { .. } => None,
		};
		match self.library.paste_folder(clip.folder, &clip.from, clip.cut, &to) {
			Ok(landed) => {
				if clip.cut {
					self.folder_clip = None;
				}
				self.say(&match into {
					Some(into) => format!("{}{name}{}{into}", s::pasted(), s::into()),
					None => format!("{}{name}{}", s::pasted(), s::as_list()),
				});
				self.save_library();
				let home = match landed {
					StationDest::Favorites(path) => (FAVORITES_LIST.to_string(), path),
					StationDest::Collection { id, path } => (id, path),
				};
				self.win.stations.land_on_folder(home);
				self.refresh_dial();
			}
			Err(e) => {
				if e == FolderPasteError::Changed {
					self.folder_clip = None;
				}
				self.say(&e.to_string());
			}
		}
	}

	/// A list's name as Paste says it: the folder's, the collection's, Favorites.
	fn list_name(&self, d: &StationDest) -> String {
		match self.library.folder_snapshot(d) {
			Some(f) => f.name,
			None => s::favorites_list().to_string(),
		}
	}

	/// Put the clipboard station at `dest`. A cut station is taken out
	/// of its home first, so pasting it into another folder of its own
	/// collection moves it there.
	pub fn paste_into(&mut self, dest: PasteDest) {
		let Some(clip) = self.station_clip.clone() else {
			return self.say(&s::nothing_to_paste());
		};
		let st = &clip.station;
		let (held, dest_name) = match &dest {
			PasteDest::Collection(id, path) => {
				let Some(c) = self.library.collections.iter().find(|c| &c.id == id) else {
					return self.say(&s::nowhere_to_paste());
				};
				// The destination list itself must exist before
				// anything is taken out of anywhere for a cut.
				let Some(list) = c.stations_at(path) else {
					return self.say(&s::nowhere_to_paste());
				};
				(
					list.iter().any(|x| x.id == st.id || x.url == st.url),
					// The list itself, not the collection around it: a playlist
					// imported into Custom Stations is a folder there.
					c.folder_at(path)
						.map_or_else(|| c.name.clone(), |f| f.name.clone()),
				)
			}
			PasteDest::Favorites(path) => {
				let Some(list) = self.library.fav_stations_at(path) else {
					return self.say(&s::nowhere_to_paste());
				};
				(
					list.iter().any(|x| x.id == st.id || x.url == st.url),
					s::favorites_list().to_string(),
				)
			}
		};
		// A cut pasted back into the very list it was taken from has
		// nowhere to go; that is the one "already in" a cut keeps.
		let same_home = clip.cut
			&& match &dest {
				PasteDest::Collection(id, path) => {
					clip.from_collection.as_deref() == Some(id.as_str())
						&& clip.from_path == *path
				}
				PasteDest::Favorites(path) => clip.from_favorites && clip.from_path == *path,
			};
		if held && (!clip.cut || same_home) {
			return self.say(&format!("{}{}{}", st.name, s::is_already_in(), dest_name));
		}
		if clip.cut {
			// Out of the list it was taken from, specifically: the
			// same station may be filed in other lists too, and
			// those copies are not the cut's to take.
			if let Some(from) = &clip.from_collection
				&& let Some(list) = self
					.library
					.collection_mut(from)
					.and_then(|c| c.stations_at_mut(&clip.from_path))
			{
				list.retain(|x| x.id != st.id);
			}
			if clip.from_favorites
				&& let Some(list) = self.library.fav_stations_at_mut(&clip.from_path)
			{
				list.retain(|x| x.id != st.id);
			}
			self.station_clip = None;
		}
		// A cut whose station already lives at the destination (filed
		// there separately) is done once the source copy is out: the
		// move has landed, and pushing would duplicate it.
		let landed = held
			|| match &dest {
				PasteDest::Collection(id, path) => self
					.library
					.collection_mut(id)
					.and_then(|c| c.stations_at_mut(path))
					.map(|v| v.push(st.clone()))
					.is_some(),
				PasteDest::Favorites(path) => self
					.library
					.fav_stations_at_mut(path)
					.map(|v| v.push(st.clone()))
					.is_some(),
			};
		if !landed {
			return self.say(&s::nowhere_to_paste());
		}
		self.say(&format!(
			"{}{}{}{}",
			s::pasted(),
			st.name,
			s::into(),
			dest_name
		));
		self.save_library();
		self.refresh_dial();
	}

	/// Paste beside `station`: into the folder that holds it, or the
	/// dial's collection when it is held nowhere.
	pub fn paste_near(&mut self, station: &Station) {
		let focused = self.paste_home.clone().or_else(|| self.tree_home());
		let dest =
			match PasteDest::for_station(&self.library, &station.id, focused.as_ref()) {
				Some(dest) => dest,
				None => match dial_collection(&self.library, self.settings.main_list.as_deref()) {
					Some(c) => PasteDest::Collection(c.id.clone(), Vec::new()),
					None => return self.say(&s::nowhere_to_paste()),
				},
			};
		self.paste_into(dest);
	}

	/// New Collection: an existing name is that collection; the station is added, never removed.
	/// Focus landed on a station in a list or tree: it plays when Play On
	/// Move is on, and is only the selection when it is off.
	pub fn focus_station(&mut self, stations: &[Station], index: usize) {
		if self.settings.play_on_move {
			self.tune(stations, index);
		} else if let Some(station) = stations.get(index) {
			self.selected = Some(station.clone());
		}
	}

	/// Into a favorites folder; says so when it lands, and says when
	/// the stream is already a favorite under another source's listing.
	pub fn add_favorite_to(&mut self, path: &[usize], station: &Station) {
		if self.library.add_favorite_to(path, station) {
			self.say(&s::added_to_favorites());
			self.save_library();
		} else if self.library.is_favorite_station(station) {
			self.say(&format!(
				"{}{}{}",
				station.name,
				s::is_already_in(),
				s::favorites_list()
			));
		}
	}

	/// Into the list the main window shows, at its end.
	pub fn add_to_main_list(&mut self, station: &Station) {
		let main = self.settings.main_list.as_deref();
		if main == Some(FAVORITES_LIST) {
			self.add_favorite_to(&[], station);
			return self.refresh_dial();
		}
		if let Some(id) = dial_collection(&self.library, main).map(|c| c.id.clone()).filter(|id| id != CUSTOM) {
			return self.add_to_collection_folder(&id, &[], station);
		}
		// All of them at once is no list of its own. Custom Stations is in it, and takes only
		// stations made as custom ones.
		let custom = |lib: &Library| lib.collections.iter().find(|c| c.id == CUSTOM).cloned();
		if let Some(c) = custom(&self.library).filter(|c| c.contains_station(station)) {
			return self.say(&format!("{}{}{}", station.name, s::is_already_in(), c.name));
		}
		self.library.add_custom(&station.name, &station.url);
		if let Some(c) = custom(&self.library) {
			self.say(&format!("{}{}", s::added_to(), c.name));
		}
		self.save_library();
		self.refresh_dial();
	}

	/// Browse and the station menu: file a station into one folder of a
	/// collection (the root-only Add to Collection could not reach them).
	pub fn add_to_collection_folder(&mut self, id: &str, path: &[usize], station: &Station) {
		let Some(name) = self
			.library
			.collections
			.iter()
			.find(|c| c.id == id)
			.map(|c| c.name.clone())
		else {
			return;
		};
		if self.library.add_to_collection_folder(id, path, station) {
			self.say(&format!("{}{name}", s::added_to()));
			self.save_library();
			self.refresh_dial();
		} else if self
			.library
			.collections
			.iter()
			.find(|c| c.id == id)
			.is_some_and(|c| c.contains_station(station))
		{
			self.say(&format!(
				"{}{}{name}",
				station.name,
				s::is_already_in()
			));
		}
	}

	/// Where the focused folder was filed from, if it was filed from a directory.
	pub(crate) fn focused_folder_origin(&self) -> Option<String> {
		self.library.origin_at(&self.focused_folder()?)
	}

	/// Update from Directory: the folder at `only`, or with None every folder
	/// filed from a directory, reads its directory again. New stations arrive
	/// and changed addresses are corrected; nothing leaves. `after` runs once
	/// the library has changed, for a window showing it.
	pub fn update_folders(
		&mut self,
		only: Option<StationDest>,
		after: impl FnOnce(&mut App) + 'static,
	) {
		let jobs = match only {
			Some(at) => match self.library.origin_at(&at) {
				Some(origin) => vec![(at, origin)],
				None => return self.say(&s::not_from_directory()),
			},
			None => self.library.linked_folders(),
		};
		if jobs.is_empty() {
			return self.say(&s::no_directory_folders());
		}
		let one = (jobs.len() == 1).then(|| self.list_name(&jobs[0].0));
		self.say(&format!("{}{}", s::updating(), one.as_deref().unwrap_or("")));
		let sources = self.sources.clone();
		self.bridge.spawn(
			WindowToken::new(),
			async move {
				let mut done = Vec::new();
				for (at, origin) in jobs {
					let got = sources.tree_up_to(&origin, Sort::default(), ADD_CAP).await;
					done.push((at, origin, got));
				}
				done
			},
			move |app: &mut App, done| {
				app.updated_folders(done, one);
				after(app);
			},
		);
	}

	fn updated_folders(&mut self, done: Vec<FolderRead>, one: Option<String>) {
		let (mut total, mut folders, mut missed) = (Refreshed::default(), 0, 0);
		for (at, origin, got) in done {
			// A directory switched off or down answers with nothing: that is
			// no reason to empty the folder.
			let up = match got {
				Ok((stations, folders)) if !stations.is_empty() || !folders.is_empty() => Folder {
					stations,
					folders,
					..Folder::default()
				},
				Ok(_) => {
					missed += 1;
					continue;
				}
				Err(e) => {
					eprintln!("update {origin}: {e}");
					missed += 1;
					continue;
				}
			};
			match self.library.refresh_folder(&at, &origin, &up) {
				Some(r) => {
					total = total.plus(r);
					folders += 1;
				}
				None => missed += 1,
			}
		}
		self.save_library();
		self.refresh_dial();
		// Nothing was read: "already up to date" would be a guess.
		if folders == 0 {
			let failed = s::directory_not_reached();
			return self.say(&one.map_or(failed.clone(), |name| format!("{name}: {failed}")));
		}
		let counts = if total.any() {
			s::update_counts(total.added, total.updated)
		} else {
			s::up_to_date()
		};
		let tail = if missed > 0 { s::not_reached(missed) } else { String::new() };
		self.say(&match one {
			Some(name) => format!("{name}: {counts}{tail}"),
			None => format!("{}: {counts}{tail}", s::updated_folders(folders)),
		});
	}

	/// Browse: a directory's whole folder lands at `dest`. Says how many
	/// stations arrived, and when `capped` left some of the folder behind.
	pub fn add_folder_to(&mut self, dest: &StationDest, folder: Folder, capped: bool) {
		let Some(n) = self.library.add_folder_to(dest, folder) else {
			return self.say(&s::not_saved());
		};
		let name = self
			.library
			.destinations()
			.into_iter()
			.find(|(_, d)| d == dest)
			.map(|(label, _)| label)
			.unwrap_or_default();
		let tail = if capped { s::stopped_there() } else { String::new() };
		self.say(&format!("{}{n}{}{name}{tail}", s::added(), s::to()));
		self.save_library();
		self.refresh_dial();
	}

	pub fn add_to_new_collection(&mut self, name: &str, station: &Station) {
		let id = self.library.create_collection(name);
		if !self
			.library
			.collections_containing(&station.id)
			.contains(&id)
		{
			self.library.toggle_in_collection(&id, station);
		}
		self.say(&format!("{}{name}", s::added_to()));
		self.save_library();
		self.refresh_dial();
	}

	/// The context menu's Delete Custom Station where the list has no delete of its own.
	pub fn delete_custom(&mut self, id: &str) {
		// Behind a modal the dialog tunes its own replacement.
		let list = &self.win.stations;
		let was_focused = !self.dialog_open
			&& list
				.current()
				.and_then(|i| list.stations().get(i).map(|s| s.id == id))
				.unwrap_or(false);
		self.library.delete_custom(id);
		self.save_library();
		self.refresh_dial();
		if was_focused {
			self.play_focused_replacement(id);
		}
	}

	/// Out of Favorites; the playing station plays on.
	/// Add All to Collection: says how many arrived.
	pub fn add_all(&mut self, from: &str, to: &str) {
		let n = self.library.add_all_to_collection(from, to);
		let name = self
			.library
			.collections
			.iter()
			.find(|c| c.id == to)
			.map(|c| c.name.clone())
			.unwrap_or_default();
		self.save_library();
		self.say(&format!("{}{n}{}{name}", s::added(), s::to()));
	}

	/// Copy Stream URL: the focused station's URL, read back from the clipboard.
	/// In Tune Receiver, the receiver's on the frequency it is on.
	pub(super) fn copy_url(&mut self) {
		let tuned = self.tuner.playing().filter(|_| self.tuning)
			.map(|p| blindradio_core::receiver::state(&p.url).and_then(|r| r.link()).unwrap_or_else(|| p.url.clone()));
		match tuned.or_else(|| self.station_here().map(|st| st.url)) {
			Some(url) => self.copy_text(&url),
			None => self.say(&s::nothing_to_copy()),
		}
	}

	/// Copies and says whether it worked.
	pub fn copy_text(&mut self, text: &str) {
		let ok = clipboard::copy(text);
		self.say(&clipboard::message(ok));
	}
}
