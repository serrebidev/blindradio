//! Favorites shared between devices through a folder something else keeps in step: Dropbox,
//! Syncthing, a network drive.
//!
//! Every device writes only its own file there, so the folder never has two writers for one file.
//! A file is a log: each favorite this device knows of, or knows was removed, and when that
//! changed. The newest change to a favorite wins. The order of favorites and empty folders stay
//! as each device has them.
//!
//! shortcut: "newest" trusts the devices' clocks; two devices changing one favorite within their
//! clock difference can pick the older change. Removed favorites stay in the log as one line each.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::library::{Folder, Library};
use crate::station::Station;
use crate::{Result, store};

const LOG_FILE: &str = "favorites-sync.json";
const SHARED_PREFIX: &str = "blindradio-favorites-";

/// A favorite: the folder it is in, by name, and its address.
type Key = (Vec<String>, String);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Entry {
	/// Milliseconds since the Unix epoch.
	changed: u64,
	folder: Vec<String>,
	url: String,
	/// `None`: removed.
	station: Option<Station>,
}

impl Entry {
	fn key(&self) -> Key {
		(self.folder.iter().map(|f| f.to_lowercase()).collect(), self.url.clone())
	}
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Log {
	device: String,
	entries: Vec<Entry>,
}

/// What the other devices changed, to `apply` and then `save`. In that order: a log that knows a
/// favorite the library never got would read as a removal the next time.
#[derive(Debug)]
pub struct Merged {
	changes: Vec<Entry>,
	log: Log,
	/// The log as it was read.
	before: Log,
}

fn now() -> u64 {
	SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

fn walk(folder: &[String], stations: &[Station], folders: &[Folder], out: &mut Vec<Entry>) {
	out.extend(stations.iter().filter(|s| !s.url.is_empty()).map(|s| Entry {
		changed: 0,
		folder: folder.to_vec(),
		url: s.url.clone(),
		station: Some(s.clone()),
	}));
	for f in folders {
		let path = [folder, std::slice::from_ref(&f.name)].concat();
		walk(&path, &f.stations, &f.folders, out);
	}
}

/// Notes in `log` what changed here since it was written.
fn note(log: &mut BTreeMap<Key, Entry>, favorites: &[Station], folders: &[Folder], now: u64) {
	let mut here = Vec::new();
	walk(&[], favorites, folders, &mut here);
	// The first of a stream listed twice in one folder speaks for it.
	let mut held: HashMap<Key, Entry> = HashMap::new();
	for entry in here {
		held.entry(entry.key()).or_insert(entry);
	}
	// All gone at once is a lost library more likely than a wish: they come back from the log.
	let lost = held.is_empty() && log.values().filter(|e| e.station.is_some()).count() > 1;
	if !lost {
		for (key, known) in log.iter_mut().filter(|(_, e)| e.station.is_some()) {
			if !held.contains_key(key) {
				(known.station, known.changed) = (None, now.max(known.changed + 1));
			}
		}
	}
	for (key, mut entry) in held {
		let known = log.get(&key);
		if known.is_none_or(|k| k.station != entry.station) {
			entry.changed = known.map_or(now, |k| now.max(k.changed + 1));
			log.insert(key, entry);
		}
	}
}

fn shared_file(folder: &Path, device: &str) -> PathBuf {
	folder.join(format!("{SHARED_PREFIX}{device}.json"))
}

/// Reads what other devices left in `folder` and works out what is new. Changes nothing yet.
pub fn merge(data: &Path, folder: &Path, favorites: &[Station], fav_folders: &[Folder]) -> Result<Merged> {
	let before: Log = store::load(&data.join(LOG_FILE));
	let device = if before.device.is_empty() {
		uuid::Uuid::new_v4().simple().to_string()
	} else {
		before.device.clone()
	};
	let mut log: BTreeMap<Key, Entry> = before.entries.iter().map(|e| (e.key(), e.clone())).collect();
	note(&mut log, favorites, fav_folders, now());
	let mine = log.clone();
	let own = shared_file(folder, &device);
	for file in std::fs::read_dir(folder)?.flatten() {
		let name = file.file_name().to_string_lossy().into_owned();
		if !name.starts_with(SHARED_PREFIX) || !name.ends_with(".json") || file.path() == own {
			continue;
		}
		// Half copied, or not ours: the next round reads it again.
		let Some(theirs) = std::fs::read(file.path()).ok().and_then(|b| serde_json::from_slice::<Log>(&b).ok()) else {
			continue;
		};
		for entry in theirs.entries {
			let key = entry.key();
			if log.get(&key).is_none_or(|known| known.changed < entry.changed) {
				log.insert(key, entry);
			}
		}
	}
	let mut here = Vec::new();
	walk(&[], favorites, fav_folders, &mut here);
	let here: HashMap<Key, Option<Station>> = here.into_iter().rev().map(|e| (e.key(), e.station)).collect();
	let changes = log.iter()
		.filter(|(key, entry)| {
			let new = mine.get(*key) != Some(*entry);
			let lost = entry.station.is_some() && !here.contains_key(*key);
			(new || lost) && here.get(*key).cloned().flatten() != entry.station
		})
		.map(|(_, entry)| entry.clone())
		.collect();
	Ok(Merged { changes, log: Log { device, entries: log.into_values().collect() }, before })
}

impl Merged {
	/// Whether there is anything to `apply`.
	pub fn news(&self) -> bool {
		!self.changes.is_empty()
	}

	pub fn apply(&self, library: &mut Library) {
		for entry in &self.changes {
			let stations = match &entry.station {
				Some(_) => Some(library.favorites_in(&entry.folder)),
				None => library.favorites_found(&entry.folder),
			};
			let Some(stations) = stations else {
				continue;
			};
			let at = stations.iter().position(|s| s.url == entry.url);
			match (&entry.station, at) {
				(Some(station), Some(at)) => stations[at] = station.clone(),
				(Some(station), None) => stations.push(station.clone()),
				(None, Some(_)) => stations.retain(|s| s.url != entry.url),
				(None, None) => {}
			}
		}
	}

	/// Once the library with the changes is saved.
	pub fn save(&self, data: &Path, folder: &Path) -> Result<()> {
		if self.log != self.before {
			store::save(&data.join(LOG_FILE), &self.log)?;
		}
		let shared = shared_file(folder, &self.log.device);
		if self.log != self.before || !shared.exists() {
			store::save(&shared, &self.log)?;
		}
		Ok(())
	}

	/// This device's file in the shared folder.
	pub fn file_name(&self) -> String {
		format!("{SHARED_PREFIX}{}.json", self.log.device)
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn station(name: &str) -> Station {
		Station {
			id: name.into(),
			name: name.into(),
			url: format!("http://x/{name}"),
			source: Default::default(),
			info: None,
			details: Default::default(),
		}
	}

	struct Device {
		data: tempfile::TempDir,
		library: Library,
	}

	impl Device {
		fn new(names: &[&str]) -> Device {
			let library = Library { favorites: names.iter().map(|n| station(n)).collect(), ..Library::default() };
			Device { data: tempfile::tempdir().unwrap(), library }
		}

		fn sync(&mut self, shared: &Path) -> bool {
			// Two changes in one millisecond have no order.
			std::thread::sleep(std::time::Duration::from_millis(3));
			let merged = merge(self.data.path(), shared, &self.library.favorites, &self.library.fav_folders).unwrap();
			merged.apply(&mut self.library);
			merged.save(self.data.path(), shared).unwrap();
			merged.news()
		}

		fn names(&self) -> Vec<String> {
			let mut names: Vec<String> = self.library.all_favorites().into_iter().map(|s| s.name).collect();
			names.sort();
			names
		}
	}

	#[test]
	fn favorites_meet_and_removals_stay_removed() {
		let shared = tempfile::tempdir().unwrap();
		let (mut pc, mut phone) = (Device::new(&["a", "b"]), Device::new(&["b", "c"]));
		pc.sync(shared.path());
		assert!(phone.sync(shared.path()));
		assert!(pc.sync(shared.path()));
		assert_eq!((pc.names(), phone.names()), (vec!["a".into(), "b".into(), "c".into()], phone.names()));
		assert!(!pc.sync(shared.path()) && !phone.sync(shared.path()), "nothing new, nothing done");

		// Each changes something before hearing of the other.
		pc.library.favorites.retain(|s| s.name != "b");
		phone.library.add_fav_folder(&[], "Jazz");
		phone.library.fav_folders[0].stations.push(station("d"));
		pc.sync(shared.path());
		phone.sync(shared.path());
		pc.sync(shared.path());
		assert_eq!(pc.names(), ["a", "c", "d"]);
		assert_eq!(phone.names(), ["a", "c", "d"]);
		assert_eq!((pc.library.fav_folders[0].name.as_str(), pc.library.fav_folders[0].stations.len()), ("Jazz", 1));

		// Added again after a removal.
		phone.library.favorites.push(station("b"));
		phone.sync(shared.path());
		pc.sync(shared.path());
		assert_eq!(pc.names(), ["a", "b", "c", "d"]);
	}

	#[test]
	fn a_lost_library_empties_no_one() {
		let shared = tempfile::tempdir().unwrap();
		let (mut pc, mut phone) = (Device::new(&["a", "b"]), Device::new(&[]));
		pc.sync(shared.path());
		phone.sync(shared.path());
		pc.library.favorites.clear();
		pc.sync(shared.path());
		phone.sync(shared.path());
		assert_eq!((pc.names().len(), phone.names().len()), (2, 2));

		std::fs::write(shared.path().join("blindradio-favorites-x.json"), b"{\"dev").unwrap();
		assert!(!pc.sync(shared.path()), "a half copied file waits");
		assert!(merge(pc.data.path(), &shared.path().join("gone"), &[], &[]).is_err());
	}
}
