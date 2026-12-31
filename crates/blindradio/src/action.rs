//! Everything a menu item, button or key can do. Menus, buttons and keys only produce these.

use blindradio_core::settings::Settings;
#[cfg(test)]
use wxdragon::prelude::{
	WXK_DOWN, WXK_ESCAPE, WXK_F1, WXK_F5, WXK_F6, WXK_F7, WXK_F8, WXK_LEFT, WXK_RIGHT, WXK_UP,
};

use crate::keys::Held;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
	/// The station focused in the open list, else the playing one.
	Play,
	PlayPause,
	Stop,
	/// Toggle recording of the playing station.
	Record,
	/// Pause or resume the active recording.
	RecordPause,
	RecordSongs,
	/// Save the time-shift buffer to a WAV file in the recordings folder.
	SaveBuffer,
	/// The buffer's segment at the playhead to its own file.
	WriteCurrentSegment,
	/// The segment before the playhead's to its own file.
	WritePreviousSegment,
	/// The segment after the playhead's to its own file.
	WriteNextSegment,
	/// Every segment in the buffer, each to its own file.
	WriteAllSegments,
	/// The scheduled recordings list dialog.
	ScheduledRecordings,
	/// The recordings folder, in the system's file manager.
	OpenRecordFolder,
	/// Back to the start of this segment or the one before it.
	PreviousSegment,
	/// On to the next segment, or live after the last.
	NextSegment,
	/// One step back in the time-shift buffer.
	SeekBack,
	/// One step forward, never past live.
	SeekForward,
	/// Jump to the oldest audio the buffer still holds.
	SeekStart,
	/// Jump to the live edge.
	GoLive,
	/// Back through the stations played this session (Alt+Left).
	PreviousStation,
	/// Forward through them again (Alt+Right).
	NextStation,
	MoveToPlayingStation,
	/// Any other station of the list shown.
	PlayRandom,
	/// Frequency and mode of the web receiver playing.
	TuneReceiver,
	/// Hide or show the station tree and its filter (Stations menu).
	HideStations,
	ToggleFlatPlaylist,
	Mute,
	/// Time-shift playback speed up, down, back to 1x.
	Faster,
	Slower,
	NormalSpeed,
	VolumeUp,
	VolumeDown,
	VolumeUp5,
	VolumeDown5,
	/// 0 to 100.
	SetVolume(u8),
	ToggleFavorite,
	OpenSearch,
	OpenBrowse,
	OpenFavorites,
	OpenRecent,
	OpenCollections,
	NewCustomStation,
	CopyUrl,
	SongHistory,
	AddToCollection,
	Import,
	ImportAsCollection,
	/// A directory of playlists, each file a folder.
	ImportFolder,
	ImportFolderAsCollection,
	ExportCurrentList,
	/// The current list as a directory, a file per top folder.
	ExportToFolder,
	ExportAllPlaylists,
	ExportFavorites,
	/// Minutes.
	Sleep(u32),
	SleepOff,
	Equalizer,
	/// 0-based: Alt+1 is 0, Alt+0 is 9.
	PlayFavorite(usize),
	/// `None` is the default device.
	SetDevice(Option<String>),
	/// File > Global Hotkeys…: the chord editor.
	GlobalHotkeys,
	/// File > Keyboard Shortcuts…: the in-app chord editor.
	KeyboardShortcuts,
	/// Playback feature settings dialog.
	FeatureSettings,
	/// Per-station overrides dialog (context menu).
	EditStation,
	/// The read-only facts about a station (context menu).
	StationInfo,
	/// The same for the station playing, wherever the focus is.
	PlayingStationInfo,
	OpenUrl,
	/// File > Detect Audio Stream on Page…
	DetectStreams,
	CopyStation,
	CutStation,
	PasteStation,
	/// Help > Check for Updates.
	CheckForUpdates,
	Help,
	/// Help > View Changelog: the embedded release history, in the browser.
	ViewChangelog,
	/// Help > Go to BlindRadio GitHub Page.
	GitHubPage,
	/// Help > Report an Issue on GitHub.
	ReportIssue,
	About,
	/// Fetch the SerrebiRadio starter list again.
	GetStarter,
	/// Update every folder filed from a directory.
	UpdateFolders,
	Exit,
	/// Alt+V: focus the volume slider.
	FocusVolume,
	/// Escape: close the open dialog.
	Close,
}

/// The app-wide key table, now the user's data: `keys::lookup` over
/// Settings.keys and the defaults in keys.rs. `main_window` is false
/// inside dialogs, where the main-window-only keys fall through to
/// the focused control.
pub fn app_key(
	settings: &Settings,
	code: i32,
	held: impl Into<Held>,
	alt: bool,
	shift: bool,
	main_window: bool,
) -> Option<Action> {
	crate::keys::lookup(settings, code, held, alt, shift, main_window)
}

/// The text-editing chords: copy, cut and paste inside a text field. The
/// app key table maps the same chords to station clipboard actions, so a
/// char hook must pass these to the control whenever a text field has
/// focus, or pasting a URL into a dialog answers "Nothing to paste" and
/// the text never lands (the Edit Station bug, twice shipped).
pub fn is_text_edit_chord(code: i32, held: impl Into<Held>, alt: bool, shift: bool) -> bool {
	let held: Held = held.into();
	if !(held.ctrl && !held.raw && !alt && !shift) {
		return false;
	}
	let letter = u8::try_from(code).ok().map(char::from);
	matches!(letter, Some('C' | 'X' | 'V'))
}

/// Plain Space is Play/Pause only on a list, a tree or the volume slider. Everywhere else it
/// keeps its own job: typing a space, pressing the focused button, ticking a check box.
pub fn space_stays_native(
	code: i32,
	held: impl Into<Held>,
	alt: bool,
	shift: bool,
	on_list: bool,
) -> bool {
	const WXK_NUMPAD_SPACE: i32 = 368;
	let held: Held = held.into();
	(code == ' ' as i32 || code == WXK_NUMPAD_SPACE) && !(held.any() || alt || shift || on_list)
}

#[cfg(test)]
mod tests {
	use super::*;

	/// The old signature over a fresh install's defaults.
	fn app_key(code: i32, ctrl: bool, alt: bool, shift: bool, main: bool) -> Option<Action> {
		super::app_key(&Settings::default(), code, ctrl, alt, shift, main)
	}

	fn key(c: char) -> i32 {
		c as i32
	}

	#[test]
	fn text_edit_chords_are_the_clipboard_trio() {
		for c in ['C', 'X', 'V'] {
			assert!(is_text_edit_chord(key(c), true, false, false), "{c}");
		}
		// Not editing chords: the app actions keep them.
		assert!(!is_text_edit_chord(key('U'), true, false, false), "copy URL");
		assert!(!is_text_edit_chord(key('V'), true, true, false), "alt held");
		assert!(!is_text_edit_chord(key('V'), true, false, true), "shift held");
		assert!(!is_text_edit_chord(key('V'), false, false, false), "plain V");
		assert!(!is_text_edit_chord(WXK_LEFT, true, false, false));
	}

	#[test]
	fn alt_arrows_walk_played_stations() {
		assert_eq!(
			app_key(WXK_LEFT, false, true, false, true),
			Some(Action::PreviousStation)
		);
		assert_eq!(
			app_key(WXK_RIGHT, false, true, false, true),
			Some(Action::NextStation)
		);
		assert_eq!(
			app_key(WXK_LEFT, false, true, false, false),
			None,
			"main window only"
		);
	}

	#[test]
	fn app_key_table() {
		let everywhere = [
			('P', Action::PlayPause),
			('S', Action::Stop),
			('R', Action::Record),
			('J', Action::GoLive),
			('M', Action::Mute),
			('D', Action::ToggleFavorite),
			('F', Action::OpenSearch),
			('G', Action::OpenBrowse),
			('B', Action::OpenFavorites),
			('H', Action::OpenRecent),
			('N', Action::NewCustomStation),
			('U', Action::CopyUrl),
			('C', Action::CopyStation),
			('X', Action::CutStation),
			('V', Action::PasteStation),
			('Y', Action::SongHistory),
			('L', Action::OpenCollections),
			('E', Action::Equalizer),
			('T', Action::FeatureSettings),
			('1', Action::Sleep(15)),
			('2', Action::Sleep(30)),
			('3', Action::Sleep(45)),
			('4', Action::Sleep(60)),
			('5', Action::Sleep(90)),
			('6', Action::Sleep(120)),
			('0', Action::SleepOff),
		];
		for main in [true, false] {
			for (c, a) in &everywhere {
				assert_eq!(
					app_key(key(*c), true, false, false, main),
					Some(a.clone()),
					"Ctrl+{c}"
				);
			}
			assert_eq!(
				app_key(WXK_UP, true, false, false, main),
				Some(Action::VolumeUp)
			);
			assert_eq!(
				app_key(WXK_DOWN, true, false, false, main),
				Some(Action::VolumeDown)
			);
			assert_eq!(
				app_key(WXK_LEFT, true, false, false, main),
				Some(Action::SeekBack)
			);
			assert_eq!(
				app_key(WXK_RIGHT, true, false, false, main),
				Some(Action::SeekForward)
			);
			assert_eq!(
				app_key(WXK_LEFT, true, false, true, main),
				Some(Action::SeekStart)
			);
			assert_eq!(
				app_key(WXK_RIGHT, true, false, true, main),
				Some(Action::GoLive)
			);
			assert_eq!(
				app_key(key('R'), true, false, true, main),
				Some(Action::RecordPause)
			);
			assert_eq!(
				app_key(WXK_F1, false, false, false, main),
				Some(Action::Help)
			);
			assert_eq!(
				app_key(WXK_F5, false, false, false, main),
				Some(Action::SeekStart)
			);
			assert_eq!(
				app_key(WXK_F6, false, false, false, main),
				Some(Action::SeekBack)
			);
			assert_eq!(
				app_key(WXK_F7, false, false, false, main),
				Some(Action::SeekForward)
			);
			assert_eq!(
				app_key(WXK_F8, false, false, false, main),
				Some(Action::GoLive)
			);
		}
		assert_eq!(
			app_key(WXK_ESCAPE, false, false, false, false),
			Some(Action::Close)
		);
		assert_eq!(app_key(WXK_ESCAPE, false, false, false, true), None);

		// Main window only.
		assert_eq!(
			app_key(key('I'), true, false, false, true),
			Some(Action::Import)
		);
		assert_eq!(
			app_key(key('I'), true, false, true, true),
			Some(Action::ImportAsCollection)
		);
		assert_eq!(
			app_key(key('L'), true, false, true, true),
			Some(Action::AddToCollection)
		);
		assert_eq!(
			app_key(key('V'), false, true, false, true),
			Some(Action::FocusVolume)
		);
		for d in 1..=9 {
			let c = char::from_digit(d, 10).unwrap();
			assert_eq!(
				app_key(key(c), false, true, false, true),
				Some(Action::PlayFavorite(d as usize - 1)),
				"Alt+{c}"
			);
		}
		assert_eq!(
			app_key(key('0'), false, true, false, true),
			Some(Action::PlayFavorite(9))
		);
		assert_eq!(
			app_key(key('I'), true, false, false, false),
			None,
			"Ctrl+I in a dialog"
		);
		assert_eq!(app_key(key('I'), true, false, true, false), None);
		assert_eq!(app_key(key('L'), true, false, true, false), None);
		assert_eq!(app_key(key('1'), false, true, false, false), None);
		assert_eq!(app_key(key('V'), false, true, false, false), None);

		// Plain letters type; other chords are not ours.
		for main in [true, false] {
			for c in ('A'..='Z').chain('0'..='9') {
				assert_eq!(app_key(key(c), false, false, false, main), None, "{c}");
				assert_eq!(app_key(key(c), false, false, true, main), None, "Shift+{c}");
			}
			assert_eq!(app_key(key('7'), true, false, false, main), None);
			assert_eq!(
				app_key(key('P'), true, true, false, main),
				None,
				"Ctrl+Alt is AltGr"
			);
			assert_eq!(app_key(key('P'), true, false, true, main), None);
			assert_eq!(app_key(WXK_UP, false, false, false, main), None);
		}
	}
}
