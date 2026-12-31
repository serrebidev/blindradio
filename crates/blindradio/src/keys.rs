//! In-app keyboard shortcuts: every key the main window and the
//! dialogs answer to, as data the user can edit (File > Keyboard
//! Shortcuts…). Until this existed the table was a hardcoded match
//! in action.rs and menu items without a key could never gain one;
//! now defaults live here, overrides live in Settings.keys, and the
//! menus print the effective chord. A binding is one chord for one
//! action: actions with several keys (Skip Back on Ctrl+Left and on
//! F6) have several bindings, each its own row.

use std::collections::BTreeMap;

use blindradio_core::settings::Settings;
use blindradio_core::sleep::SLEEP_MINUTES;
use wx_utils::shortcuts::{KeyChord, raw_control_down};
use wxdragon::event::window_events::KeyboardEvent;

use crate::action::Action;
use crate::menus::plain;
use crate::strings as s;

/// Where a binding fires.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Scope {
	/// The main window and dialogs alike.
	Both,
	/// The main window only; dialogs keep the key for their controls.
	MainOnly,
	/// Dialogs only (Escape closes them; the main window ignores it).
	DialogOnly,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum KeyAction {
	PlayPause,
	PlayPauseAlt,
	Play,
	Stop,
	PreviousStation,
	NextStation,
	MoveToPlayingStation,
	HideStations,
	Record,
	RecordPause,
	RecordSongs,
	SaveBuffer,
	WriteCurrentSegment,
	WritePreviousSegment,
	WriteNextSegment,
	WriteAllSegments,
	ScheduledRecordings,
	OpenRecordFolder,
	PreviousSegment,
	NextSegment,
	SeekBack,
	SeekBackAlt,
	SeekForward,
	SeekForwardAlt,
	SeekStart,
	SeekStartAlt,
	GoLive,
	GoLiveAlt,
	GoLiveF8,
	Mute,
	Faster,
	Slower,
	NormalSpeed,
	VolumeUp,
	VolumeDown,
	VolumeUp5,
	VolumeDown5,
	ToggleFavorite,
	AddToCollection,
	SongHistory,
	Sleep15,
	Sleep30,
	Sleep45,
	Sleep60,
	Sleep90,
	Sleep120,
	SleepOff,
	Equalizer,
	FocusVolume,
	OpenSearch,
	OpenBrowse,
	OpenFavorites,
	OpenRecent,
	OpenCollections,
	NewCustomStation,
	CopyUrl,
	CopyStation,
	CutStation,
	PasteStation,
	EditStation,
	StationInfo,
	OpenUrl,
	DetectStreams,
	GetStarter,
	UpdateFolders,
	PlayFavorite1,
	PlayFavorite2,
	PlayFavorite3,
	PlayFavorite4,
	PlayFavorite5,
	PlayFavorite6,
	PlayFavorite7,
	PlayFavorite8,
	PlayFavorite9,
	PlayFavorite10,
	Import,
	ImportAsCollection,
	ImportFolder,
	ImportFolderAsCollection,
	ExportCurrentList,
	ExportToFolder,
	ExportAllPlaylists,
	ExportFavorites,
	FeatureSettings,
	FeatureSettingsAlt,
	GlobalHotkeys,
	KeyboardShortcuts,
	CheckForUpdates,
	Help,
	ViewChangelog,
	GitHubPage,
	ReportIssue,
	About,
	Exit,
	Close,
	PlayRandom,
	TuneReceiver,
	PlayingStationInfo,
}

use KeyAction as K;

impl KeyAction {
	/// Editor order: Playback tab, Stations tab, Recording tab, App tab.
	pub const ALL: [KeyAction; 98] = [
		K::PlayPause,
		K::PlayPauseAlt,
		K::Play,
		K::Stop,
		K::PreviousStation,
		K::NextStation,
		K::MoveToPlayingStation,
		K::HideStations,
		K::Record,
		K::RecordPause,
		K::RecordSongs,
		K::SaveBuffer,
		K::WriteCurrentSegment,
		K::WritePreviousSegment,
		K::WriteNextSegment,
		K::WriteAllSegments,
		K::ScheduledRecordings,
		K::OpenRecordFolder,
		K::PreviousSegment,
		K::NextSegment,
		K::SeekBack,
		K::SeekBackAlt,
		K::SeekForward,
		K::SeekForwardAlt,
		K::SeekStart,
		K::SeekStartAlt,
		K::GoLive,
		K::GoLiveAlt,
		K::GoLiveF8,
		K::Mute,
		K::Faster,
		K::Slower,
		K::NormalSpeed,
		K::VolumeUp,
		K::VolumeDown,
		K::VolumeUp5,
		K::VolumeDown5,
		K::ToggleFavorite,
		K::AddToCollection,
		K::SongHistory,
		K::Sleep15,
		K::Sleep30,
		K::Sleep45,
		K::Sleep60,
		K::Sleep90,
		K::Sleep120,
		K::SleepOff,
		K::Equalizer,
		K::FocusVolume,
		K::OpenSearch,
		K::OpenBrowse,
		K::OpenFavorites,
		K::OpenRecent,
		K::OpenCollections,
		K::NewCustomStation,
		K::CopyUrl,
		K::CopyStation,
		K::CutStation,
		K::PasteStation,
		K::EditStation,
		K::StationInfo,
		K::OpenUrl,
		K::DetectStreams,
		K::GetStarter,
		K::UpdateFolders,
		K::PlayFavorite1,
		K::PlayFavorite2,
		K::PlayFavorite3,
		K::PlayFavorite4,
		K::PlayFavorite5,
		K::PlayFavorite6,
		K::PlayFavorite7,
		K::PlayFavorite8,
		K::PlayFavorite9,
		K::PlayFavorite10,
		K::Import,
		K::ImportAsCollection,
		K::ImportFolder,
		K::ImportFolderAsCollection,
		K::ExportCurrentList,
		K::ExportToFolder,
		K::ExportAllPlaylists,
		K::ExportFavorites,
		K::FeatureSettings,
		K::FeatureSettingsAlt,
		K::GlobalHotkeys,
		K::KeyboardShortcuts,
		K::CheckForUpdates,
		K::Help,
		K::ViewChangelog,
		K::GitHubPage,
		K::ReportIssue,
		K::About,
		K::Exit,
		K::Close,
		// Last: a chord the user already gave something else stays with that.
		K::PlayRandom,
		K::TuneReceiver,
		K::PlayingStationInfo,
	];

	/// The editor tab: 0 Playback, 1 Stations, 2 Recording, 3 App.
	pub fn tab(self) -> usize {
		match self {
			K::Record
			| K::RecordPause
			| K::RecordSongs
			| K::SaveBuffer
			| K::WriteCurrentSegment
			| K::WritePreviousSegment
			| K::WriteNextSegment
			| K::WriteAllSegments
			| K::ScheduledRecordings
			| K::OpenRecordFolder => 2,
			K::OpenSearch
			| K::OpenBrowse
			| K::OpenFavorites
			| K::OpenRecent
			| K::OpenCollections
			| K::MoveToPlayingStation
			| K::PlayRandom
			| K::HideStations
			| K::NewCustomStation
			| K::CopyUrl
			| K::CopyStation
			| K::CutStation
			| K::PasteStation
			| K::EditStation
			| K::StationInfo
			| K::OpenUrl
			| K::DetectStreams
			| K::GetStarter
			| K::UpdateFolders
			| K::PlayFavorite1
			| K::PlayFavorite2
			| K::PlayFavorite3
			| K::PlayFavorite4
			| K::PlayFavorite5
			| K::PlayFavorite6
			| K::PlayFavorite7
			| K::PlayFavorite8
			| K::PlayFavorite9
			| K::PlayFavorite10 => 1,
			K::Import
			| K::ImportAsCollection
			| K::ImportFolder
			| K::ImportFolderAsCollection
			| K::ExportCurrentList
			| K::ExportToFolder
			| K::ExportAllPlaylists
			| K::ExportFavorites
			| K::FeatureSettings
			| K::FeatureSettingsAlt
			| K::GlobalHotkeys
			| K::KeyboardShortcuts
			| K::CheckForUpdates
			| K::Help
			| K::ViewChangelog
			| K::GitHubPage
			| K::ReportIssue
			| K::About
			| K::Exit
			| K::Close => 3,
			_ => 0,
		}
	}

	/// The name settings.json stores.
	pub fn id(self) -> &'static str {
		match self {
			K::PlayPause => "play_pause",
			K::PlayPauseAlt => "play_pause_alt",
			K::Play => "play",
			K::Stop => "stop",
			K::PlayRandom => "play_random",
			K::TuneReceiver => "tune_receiver",
			K::PlayingStationInfo => "playing_station_info",
			K::PreviousStation => "previous_station",
			K::MoveToPlayingStation => "move_to_playing_station",
			K::HideStations => "hide_stations",
			K::NextStation => "next_station",
			K::Record => "record",
			K::RecordPause => "record_pause",
			K::RecordSongs => "record_songs",
			K::SaveBuffer => "save_buffer",
			K::WriteCurrentSegment => "write_current_segment",
			K::WritePreviousSegment => "write_previous_segment",
			K::WriteNextSegment => "write_next_segment",
			K::WriteAllSegments => "write_all_segments",
			K::ScheduledRecordings => "scheduled_recordings",
			K::OpenRecordFolder => "open_record_folder",
			K::PreviousSegment => "previous_segment",
			K::NextSegment => "next_segment",
			K::SeekBack => "seek_back",
			K::SeekBackAlt => "seek_back_alt",
			K::SeekForward => "seek_forward",
			K::SeekForwardAlt => "seek_forward_alt",
			K::SeekStart => "seek_start",
			K::SeekStartAlt => "seek_start_alt",
			K::GoLive => "go_live",
			K::GoLiveAlt => "go_live_alt",
			K::GoLiveF8 => "go_live_f8",
			K::Mute => "mute",
			K::Faster => "faster",
			K::Slower => "slower",
			K::NormalSpeed => "normal_speed",
			K::VolumeUp => "volume_up",
			K::VolumeDown => "volume_down",
			K::VolumeUp5 => "volume_up_5",
			K::VolumeDown5 => "volume_down_5",
			K::ToggleFavorite => "toggle_favorite",
			K::AddToCollection => "add_to_collection",
			K::SongHistory => "song_history",
			K::Sleep15 => "sleep_15",
			K::Sleep30 => "sleep_30",
			K::Sleep45 => "sleep_45",
			K::Sleep60 => "sleep_60",
			K::Sleep90 => "sleep_90",
			K::Sleep120 => "sleep_120",
			K::SleepOff => "sleep_off",
			K::Equalizer => "equalizer",
			K::FocusVolume => "focus_volume",
			K::OpenSearch => "open_search",
			K::OpenBrowse => "open_browse",
			K::OpenFavorites => "open_favorites",
			K::OpenRecent => "open_recent",
			K::OpenCollections => "open_collections",
			K::NewCustomStation => "new_custom_station",
			K::CopyUrl => "copy_url",
			K::CopyStation => "copy_station",
			K::CutStation => "cut_station",
			K::PasteStation => "paste_station",
			K::EditStation => "edit_station",
			K::StationInfo => "station_info",
			K::OpenUrl => "open_url",
			K::DetectStreams => "detect_streams",
			K::GetStarter => "get_starter",
			K::UpdateFolders => "update_folders",
			K::PlayFavorite1 => "play_favorite_1",
			K::PlayFavorite2 => "play_favorite_2",
			K::PlayFavorite3 => "play_favorite_3",
			K::PlayFavorite4 => "play_favorite_4",
			K::PlayFavorite5 => "play_favorite_5",
			K::PlayFavorite6 => "play_favorite_6",
			K::PlayFavorite7 => "play_favorite_7",
			K::PlayFavorite8 => "play_favorite_8",
			K::PlayFavorite9 => "play_favorite_9",
			K::PlayFavorite10 => "play_favorite_10",
			K::Import => "import",
			K::ExportCurrentList => "export_current_list",
			K::ExportAllPlaylists => "export_all_playlists",
			K::ExportFavorites => "export_favorites",
			K::ImportAsCollection => "import_as_collection",
			K::ImportFolder => "import_folder",
			K::ImportFolderAsCollection => "import_folder_as_collection",
			K::ExportToFolder => "export_to_folder",
			K::FeatureSettings => "feature_settings",
			K::FeatureSettingsAlt => "feature_settings_alt",
			K::GlobalHotkeys => "global_hotkeys",
			K::KeyboardShortcuts => "keyboard_shortcuts",
			K::CheckForUpdates => "check_for_updates",
			K::Help => "help",
			K::ViewChangelog => "view_changelog",
			K::GitHubPage => "github_page",
			K::ReportIssue => "report_issue",
			K::About => "about",
			K::Exit => "exit",
			K::Close => "close",
		}
	}

	/// The row name in the editor.
	pub fn label(self) -> String {
		let alt = |base: &str| format!("{}{}", plain(base), s::kb_alternate());
		let sleep = |i: usize| format!("{}: {}", plain(&s::sleep_timer()), plain(&s::sleep_items()[i]));
		let favorite = |n: usize| format!("{} {n}", s::kb_play_favorite());
		match self {
			K::PlayPause => plain(&s::play_pause()),
			K::PlayPauseAlt => alt(&s::play_pause()),
			K::Play => s::play().to_string(),
			K::Stop => plain(&s::stop_menu()),
			K::PlayRandom => plain(&s::play_random()),
			K::TuneReceiver => plain(&s::tune_receiver()),
			K::PlayingStationInfo => plain(&s::playing_station_info()),
			K::PreviousStation => plain(&s::previous_station()),
			K::MoveToPlayingStation => plain(&s::move_to_playing_station()),
			K::HideStations => plain(&s::hide_stations()),
			K::NextStation => plain(&s::next_station()),
			K::Record => plain(&s::record()),
			K::RecordPause => plain(&s::record_pause()),
			K::RecordSongs => plain(&s::record_songs()),
			K::SaveBuffer => plain(&s::save_buffer()),
			K::WriteCurrentSegment => plain(&s::write_current_segment()),
			K::WritePreviousSegment => plain(&s::write_previous_segment()),
			K::WriteNextSegment => plain(&s::write_next_segment()),
			K::WriteAllSegments => plain(&s::write_all_segments()),
			K::OpenRecordFolder => plain(&s::open_record_folder()),
			K::ScheduledRecordings => plain(&s::scheduled_recordings()),
			K::PreviousSegment => plain(&s::previous_segment()),
			K::NextSegment => plain(&s::next_segment()),
			K::SeekBack => plain(&s::skip_back()),
			K::SeekBackAlt => alt(&s::skip_back()),
			K::SeekForward => plain(&s::skip_forward()),
			K::SeekForwardAlt => alt(&s::skip_forward()),
			K::SeekStart => plain(&s::jump_start()),
			K::SeekStartAlt => alt(&s::jump_start()),
			K::GoLive => plain(&s::go_live()),
			K::GoLiveAlt | K::GoLiveF8 => alt(&s::go_live()),
			K::Mute => plain(&s::mute_menu()),
			K::Faster => plain(&s::faster()),
			K::Slower => plain(&s::slower()),
			K::NormalSpeed => plain(&s::normal_speed()),
			K::VolumeUp => plain(&s::volume_up()),
			K::VolumeDown => plain(&s::volume_down()),
			K::VolumeUp5 => plain(&s::volume_up_5()),
			K::VolumeDown5 => plain(&s::volume_down_5()),
			K::ToggleFavorite => plain(&s::add_to_favorites()),
			K::AddToCollection => plain(&s::add_to_collection()),
			K::SongHistory => plain(&s::song_history()),
			K::Sleep15 => sleep(0),
			K::Sleep30 => sleep(1),
			K::Sleep45 => sleep(2),
			K::Sleep60 => sleep(3),
			K::Sleep90 => sleep(4),
			K::Sleep120 => sleep(5),
			K::SleepOff => format!("{}: {}", plain(&s::sleep_timer()), plain(&s::sleep_off())),
			K::Equalizer => plain(&s::equalizer()),
			K::FocusVolume => s::kb_focus_volume().to_string(),
			K::OpenSearch => plain(&s::search()),
			K::OpenBrowse => plain(&s::browse()),
			K::OpenFavorites => plain(&s::favorites()),
			K::OpenRecent => plain(&s::recent()),
			K::OpenCollections => plain(&s::collections()),
			K::NewCustomStation => plain(&s::add_custom()),
			K::CopyUrl => plain(&s::copy_url()),
			K::CopyStation => plain(&s::copy_station_item()),
			K::CutStation => plain(&s::cut_station_item()),
			K::PasteStation => plain(&s::paste_station_item()),
			K::EditStation => plain(&s::edit_station_item()),
			K::StationInfo => plain(&s::station_info_item()),
			K::OpenUrl => plain(&s::open_url()),
			K::DetectStreams => plain(&s::detect_streams()),
			K::GetStarter => plain(&s::get_starter()),
			K::UpdateFolders => plain(&s::update_folders()),
			K::PlayFavorite1 => favorite(1),
			K::PlayFavorite2 => favorite(2),
			K::PlayFavorite3 => favorite(3),
			K::PlayFavorite4 => favorite(4),
			K::PlayFavorite5 => favorite(5),
			K::PlayFavorite6 => favorite(6),
			K::PlayFavorite7 => favorite(7),
			K::PlayFavorite8 => favorite(8),
			K::PlayFavorite9 => favorite(9),
			K::PlayFavorite10 => favorite(10),
			K::Import => plain(&s::import()),
			K::ExportCurrentList => plain(&s::export_current_list()),
			K::ExportAllPlaylists => plain(&s::export_all_playlists()),
			K::ExportFavorites => plain(&s::export_favorites()),
			K::ImportAsCollection => plain(&s::import_as_collection()),
			K::ImportFolder => plain(&s::import_folder()),
			K::ImportFolderAsCollection => plain(&s::import_folder_as_collection()),
			K::ExportToFolder => plain(&s::export_to_folder()),
			K::FeatureSettings => plain(&s::feature_settings()),
			K::FeatureSettingsAlt => alt(&s::feature_settings()),
			K::GlobalHotkeys => plain(&s::global_hotkeys()),
			K::KeyboardShortcuts => plain(&s::keyboard_shortcuts()),
			K::CheckForUpdates => plain(&s::check_updates()),
			K::Help => plain(&s::user_guide()),
			K::ViewChangelog => plain(&s::view_changelog()),
			K::GitHubPage => plain(&s::github_page()),
			K::ReportIssue => plain(&s::report_issue()),
			K::About => plain(&s::about()),
			K::Exit => plain(&s::exit()),
			K::Close => s::kb_close_dialog().to_string(),
		}
	}

	/// The chord a fresh install binds; `None` is deliberately unbound.
	pub fn default_chord(self) -> Option<&'static str> {
		Some(match self {
			K::PlayPause => "Ctrl+P",
			K::PlayPauseAlt => "Space",
			K::Stop => "Ctrl+S",
			K::TuneReceiver => "Ctrl+Shift+T",
			K::PreviousStation => "Alt+Left",
			K::NextStation => "Alt+Right",
			K::Record => "Ctrl+R",
			K::RecordPause => "Ctrl+Shift+R",
			K::SeekBack => "Ctrl+Left",
			K::SeekBackAlt => "F6",
			K::SeekForward => "Ctrl+Right",
			K::SeekForwardAlt => "F7",
			K::SeekStart => "Ctrl+Shift+Left",
			K::SeekStartAlt => "F5",
			K::GoLive => "Ctrl+J",
			K::GoLiveAlt => "Ctrl+Shift+Right",
			K::GoLiveF8 => "F8",
			K::PreviousSegment => "Shift+F6",
			K::NextSegment => "Shift+F7",
			K::WriteAllSegments => "Ctrl+F5",
			K::WritePreviousSegment => "Ctrl+F6",
			K::WriteNextSegment => "Ctrl+F7",
			K::WriteCurrentSegment => "Ctrl+F8",
			K::Mute => "Ctrl+M",
			K::Faster => "Alt+Up",
			K::Slower => "Alt+Down",
			K::NormalSpeed => "Alt+Home",
			K::VolumeUp => "Ctrl+Up",
			K::VolumeDown => "Ctrl+Down",
			K::VolumeUp5 => "Ctrl+Shift+Up",
			K::VolumeDown5 => "Ctrl+Shift+Down",
			K::ToggleFavorite => "Ctrl+D",
			K::AddToCollection => "Ctrl+Shift+L",
			K::SongHistory => "Ctrl+Y",
			K::Sleep15 => "Ctrl+1",
			K::Sleep30 => "Ctrl+2",
			K::Sleep45 => "Ctrl+3",
			K::Sleep60 => "Ctrl+4",
			K::Sleep90 => "Ctrl+5",
			K::Sleep120 => "Ctrl+6",
			K::SleepOff => "Ctrl+0",
			K::Equalizer => "Ctrl+E",
			K::FocusVolume => "Alt+V",
			K::OpenSearch => "Ctrl+F",
			K::OpenBrowse => "Ctrl+G",
			K::OpenFavorites => "Ctrl+B",
			K::OpenRecent => "Ctrl+H",
			K::OpenCollections => "Ctrl+L",
			K::NewCustomStation => "Ctrl+N",
			K::CopyUrl => "Ctrl+U",
			K::CopyStation => "Ctrl+C",
			K::CutStation => "Ctrl+X",
			K::PasteStation => "Ctrl+V",
			K::Import => "Ctrl+I",
			K::ImportAsCollection => "Ctrl+Shift+I",
			K::FeatureSettings => "Ctrl+,",
			K::FeatureSettingsAlt => "Ctrl+T",
			K::Help => "F1",
			K::Close => "Escape",
			K::PlayFavorite1 => "Alt+1",
			K::PlayFavorite2 => "Alt+2",
			K::PlayFavorite3 => "Alt+3",
			K::PlayFavorite4 => "Alt+4",
			K::PlayFavorite5 => "Alt+5",
			K::PlayFavorite6 => "Alt+6",
			K::PlayFavorite7 => "Alt+7",
			K::PlayFavorite8 => "Alt+8",
			K::PlayFavorite9 => "Alt+9",
			K::PlayFavorite10 => "Alt+0",
			_ => return None,
		})
	}

	/// What pressing the key does.
	pub fn action(self) -> Action {
		match self {
			K::PlayPause | K::PlayPauseAlt => Action::PlayPause,
			K::Play => Action::Play,
			K::Stop => Action::Stop,
			K::PlayRandom => Action::PlayRandom,
			K::TuneReceiver => Action::TuneReceiver,
			K::PlayingStationInfo => Action::PlayingStationInfo,
			K::PreviousStation => Action::PreviousStation,
			K::MoveToPlayingStation => Action::MoveToPlayingStation,
			K::HideStations => Action::HideStations,
			K::NextStation => Action::NextStation,
			K::Record => Action::Record,
			K::RecordPause => Action::RecordPause,
			K::RecordSongs => Action::RecordSongs,
			K::SaveBuffer => Action::SaveBuffer,
			K::WriteCurrentSegment => Action::WriteCurrentSegment,
			K::WritePreviousSegment => Action::WritePreviousSegment,
			K::WriteNextSegment => Action::WriteNextSegment,
			K::WriteAllSegments => Action::WriteAllSegments,
			K::ScheduledRecordings => Action::ScheduledRecordings,
			K::OpenRecordFolder => Action::OpenRecordFolder,
			K::PreviousSegment => Action::PreviousSegment,
			K::NextSegment => Action::NextSegment,
			K::SeekBack | K::SeekBackAlt => Action::SeekBack,
			K::SeekForward | K::SeekForwardAlt => Action::SeekForward,
			K::SeekStart | K::SeekStartAlt => Action::SeekStart,
			K::GoLive | K::GoLiveAlt | K::GoLiveF8 => Action::GoLive,
			K::Mute => Action::Mute,
			K::Faster => Action::Faster,
			K::Slower => Action::Slower,
			K::NormalSpeed => Action::NormalSpeed,
			K::VolumeUp => Action::VolumeUp,
			K::VolumeDown => Action::VolumeDown,
			K::VolumeUp5 => Action::VolumeUp5,
			K::VolumeDown5 => Action::VolumeDown5,
			K::ToggleFavorite => Action::ToggleFavorite,
			K::AddToCollection => Action::AddToCollection,
			K::SongHistory => Action::SongHistory,
			K::Sleep15 => Action::Sleep(SLEEP_MINUTES[0]),
			K::Sleep30 => Action::Sleep(SLEEP_MINUTES[1]),
			K::Sleep45 => Action::Sleep(SLEEP_MINUTES[2]),
			K::Sleep60 => Action::Sleep(SLEEP_MINUTES[3]),
			K::Sleep90 => Action::Sleep(SLEEP_MINUTES[4]),
			K::Sleep120 => Action::Sleep(SLEEP_MINUTES[5]),
			K::SleepOff => Action::SleepOff,
			K::Equalizer => Action::Equalizer,
			K::FocusVolume => Action::FocusVolume,
			K::OpenSearch => Action::OpenSearch,
			K::OpenBrowse => Action::OpenBrowse,
			K::OpenFavorites => Action::OpenFavorites,
			K::OpenRecent => Action::OpenRecent,
			K::OpenCollections => Action::OpenCollections,
			K::NewCustomStation => Action::NewCustomStation,
			K::CopyUrl => Action::CopyUrl,
			K::CopyStation => Action::CopyStation,
			K::CutStation => Action::CutStation,
			K::PasteStation => Action::PasteStation,
			K::EditStation => Action::EditStation,
			K::StationInfo => Action::StationInfo,
			K::OpenUrl => Action::OpenUrl,
			K::DetectStreams => Action::DetectStreams,
			K::GetStarter => Action::GetStarter,
			K::UpdateFolders => Action::UpdateFolders,
			K::PlayFavorite1 => Action::PlayFavorite(0),
			K::PlayFavorite2 => Action::PlayFavorite(1),
			K::PlayFavorite3 => Action::PlayFavorite(2),
			K::PlayFavorite4 => Action::PlayFavorite(3),
			K::PlayFavorite5 => Action::PlayFavorite(4),
			K::PlayFavorite6 => Action::PlayFavorite(5),
			K::PlayFavorite7 => Action::PlayFavorite(6),
			K::PlayFavorite8 => Action::PlayFavorite(7),
			K::PlayFavorite9 => Action::PlayFavorite(8),
			K::PlayFavorite10 => Action::PlayFavorite(9),
			K::Import => Action::Import,
			K::ExportCurrentList => Action::ExportCurrentList,
			K::ExportAllPlaylists => Action::ExportAllPlaylists,
			K::ExportFavorites => Action::ExportFavorites,
			K::ImportAsCollection => Action::ImportAsCollection,
			K::ImportFolder => Action::ImportFolder,
			K::ImportFolderAsCollection => Action::ImportFolderAsCollection,
			K::ExportToFolder => Action::ExportToFolder,
			K::FeatureSettings | K::FeatureSettingsAlt => Action::FeatureSettings,
			K::GlobalHotkeys => Action::GlobalHotkeys,
			K::KeyboardShortcuts => Action::KeyboardShortcuts,
			K::CheckForUpdates => Action::CheckForUpdates,
			K::Help => Action::Help,
			K::ViewChangelog => Action::ViewChangelog,
			K::GitHubPage => Action::GitHubPage,
			K::ReportIssue => Action::ReportIssue,
			K::About => Action::About,
			K::Exit => Action::Exit,
			K::Close => Action::Close,
		}
	}

	pub fn scope(self) -> Scope {
		match self {
			K::PreviousStation
			| K::NextStation
			| K::MoveToPlayingStation
			| K::PlayRandom
			| K::HideStations
			| K::AddToCollection
			| K::FocusVolume
			| K::Faster
			| K::Slower
			| K::NormalSpeed
			| K::Import
			| K::ImportAsCollection
			| K::ImportFolder
			| K::ImportFolderAsCollection
			| K::ExportCurrentList
			| K::ExportToFolder
			| K::ExportAllPlaylists
			| K::ExportFavorites
			| K::PlayFavorite1
			| K::PlayFavorite2
			| K::PlayFavorite3
			| K::PlayFavorite4
			| K::PlayFavorite5
			| K::PlayFavorite6
			| K::PlayFavorite7
			| K::PlayFavorite8
			| K::PlayFavorite9
			| K::PlayFavorite10 => Scope::MainOnly,
			K::Close => Scope::DialogOnly,
			_ => Scope::Both,
		}
	}
}

/// The chord bound to `key`: the user's, else the default. `None` is cleared.
pub fn bound(settings: &Settings, key: KeyAction) -> Option<KeyChord> {
	match settings.keys.get(key.id()) {
		Some(text) => KeyChord::parse(text),
		None => key.default_chord().and_then(KeyChord::parse),
	}
}

/// Which of the two control keys a key event holds. wx calls Command "control" on a Mac, where
/// Control is a key of its own (`raw`). Elsewhere `raw` is never set.
#[derive(Clone, Copy, Debug)]
pub struct Held {
	pub ctrl: bool,
	pub raw: bool,
}

impl Held {
	pub fn of(key: &KeyboardEvent) -> Held {
		Held {
			ctrl: key.control_down(),
			raw: raw_control_down(key.event.get_raw_key_flags()),
		}
	}

	pub fn any(self) -> bool {
		self.ctrl || self.raw
	}
}

impl From<bool> for Held {
	fn from(ctrl: bool) -> Held {
		Held { ctrl, raw: false }
	}
}

/// `KeyChord::matches` takes Control for Command. Where they are `separate` keys (a Mac), each
/// answers only to its own.
fn matches(chord: &KeyChord, code: i32, held: Held, alt: bool, shift: bool, separate: bool) -> bool {
	(!separate || (chord.ctrl, chord.raw_ctrl) == (held.ctrl, held.raw))
		&& chord.matches(code, held.any(), alt, shift)
}

/// The key event's action under the user's bindings: the replacement
/// for the old hardcoded app_key table, with the same scope rules.
pub fn lookup(
	settings: &Settings,
	code: i32,
	held: impl Into<Held>,
	alt: bool,
	shift: bool,
	main_window: bool,
) -> Option<Action> {
	let held: Held = held.into();
	for key in KeyAction::ALL {
		match (key.scope(), main_window) {
			(Scope::MainOnly, false) | (Scope::DialogOnly, true) => continue,
			_ => {}
		}
		if bound(settings, key)
			.is_some_and(|chord| matches(&chord, code, held, alt, shift, cfg!(target_os = "macos")))
		{
			return Some(key.action());
		}
	}
	None
}

/// The binding whose chord a menu item prints: for actions with
/// several bindings, the one the menus have always shown (the F-row
/// transport keys, not the Ctrl+arrow twins).
pub fn menu_key(action: &Action) -> Option<KeyAction> {
	Some(match action {
		Action::PlayPause => K::PlayPause,
		Action::Stop => K::Stop,
		Action::PlayRandom => K::PlayRandom,
		Action::TuneReceiver => K::TuneReceiver,
		Action::PlayingStationInfo => K::PlayingStationInfo,
		Action::PreviousStation => K::PreviousStation,
		Action::MoveToPlayingStation => K::MoveToPlayingStation,
		Action::HideStations => K::HideStations,
		Action::NextStation => K::NextStation,
		Action::Record => K::Record,
		Action::RecordPause => K::RecordPause,
		Action::RecordSongs => K::RecordSongs,
		Action::SaveBuffer => K::SaveBuffer,
		Action::WriteCurrentSegment => K::WriteCurrentSegment,
		Action::WritePreviousSegment => K::WritePreviousSegment,
		Action::WriteNextSegment => K::WriteNextSegment,
		Action::WriteAllSegments => K::WriteAllSegments,
		Action::ScheduledRecordings => K::ScheduledRecordings,
		Action::OpenRecordFolder => K::OpenRecordFolder,
		Action::PreviousSegment => K::PreviousSegment,
		Action::NextSegment => K::NextSegment,
		Action::SeekBack => K::SeekBackAlt,
		Action::SeekForward => K::SeekForwardAlt,
		Action::SeekStart => K::SeekStartAlt,
		Action::GoLive => K::GoLiveF8,
		Action::Mute => K::Mute,
		Action::Faster => K::Faster,
		Action::Slower => K::Slower,
		Action::NormalSpeed => K::NormalSpeed,
		Action::VolumeUp => K::VolumeUp,
		Action::VolumeDown => K::VolumeDown,
		Action::VolumeUp5 => K::VolumeUp5,
		Action::VolumeDown5 => K::VolumeDown5,
		Action::ToggleFavorite => K::ToggleFavorite,
		Action::AddToCollection => K::AddToCollection,
		Action::SongHistory => K::SongHistory,
		Action::Sleep(minutes) => match *minutes {
			15 => K::Sleep15,
			30 => K::Sleep30,
			45 => K::Sleep45,
			60 => K::Sleep60,
			90 => K::Sleep90,
			_ => K::Sleep120,
		},
		Action::SleepOff => K::SleepOff,
		Action::Equalizer => K::Equalizer,
		Action::OpenSearch => K::OpenSearch,
		Action::OpenBrowse => K::OpenBrowse,
		Action::OpenFavorites => K::OpenFavorites,
		Action::OpenRecent => K::OpenRecent,
		Action::OpenCollections => K::OpenCollections,
		Action::NewCustomStation => K::NewCustomStation,
		Action::CopyUrl => K::CopyUrl,
		Action::OpenUrl => K::OpenUrl,
		Action::DetectStreams => K::DetectStreams,
		Action::GetStarter => K::GetStarter,
		Action::UpdateFolders => K::UpdateFolders,
		Action::Import => K::Import,
		Action::ExportCurrentList => K::ExportCurrentList,
		Action::ExportAllPlaylists => K::ExportAllPlaylists,
		Action::ExportFavorites => K::ExportFavorites,
		Action::ImportAsCollection => K::ImportAsCollection,
		Action::ImportFolder => K::ImportFolder,
		Action::ImportFolderAsCollection => K::ImportFolderAsCollection,
		Action::ExportToFolder => K::ExportToFolder,
		Action::FeatureSettings => K::FeatureSettings,
		Action::GlobalHotkeys => K::GlobalHotkeys,
		Action::KeyboardShortcuts => K::KeyboardShortcuts,
		Action::CheckForUpdates => K::CheckForUpdates,
		Action::Help => K::Help,
		Action::ViewChangelog => K::ViewChangelog,
		Action::GitHubPage => K::GitHubPage,
		Action::ReportIssue => K::ReportIssue,
		Action::About => K::About,
		Action::Exit => K::Exit,
		_ => return None,
	})
}

/// What a menu prints after the label for `action` right now. On a Mac wx reads this text, knows
/// only its own names (`Ctrl`, `RawCtrl`, `Alt`) and draws the Mac symbols itself: from `Cmd+P`
/// it made a bare P.
pub fn menu_chord(settings: &Settings, action: &Action) -> String {
	if cfg!(target_os = "macos") {
		chord_of(settings, action).map(|chord| chord.to_shortcut_string())
	} else {
		chord_of(settings, action).map(|chord| chord.to_display_string())
	}
	.unwrap_or_default()
}

/// The chord for `action` as a message says it.
pub fn spoken_chord(settings: &Settings, action: &Action) -> String {
	chord_of(settings, action)
		.map(|chord| chord.to_display_string())
		.unwrap_or_default()
}

fn chord_of(settings: &Settings, action: &Action) -> Option<KeyChord> {
	menu_key(action).and_then(|key| bound(settings, key))
}

/// The editor's copy of the bindings: what the user set, over the defaults.
#[derive(Clone, Default)]
pub struct Model {
	bindings: BTreeMap<String, Option<KeyChord>>,
}

impl Model {
	pub fn from_settings(settings: &Settings) -> Model {
		Model {
			bindings: settings
				.keys
				.iter()
				.map(|(id, text)| (id.clone(), KeyChord::parse(text)))
				.collect(),
		}
	}

	/// Back into settings: a cleared chord is stored empty, which parses to nothing.
	pub fn to_settings(&self) -> BTreeMap<String, String> {
		self.bindings
			.iter()
			.map(|(id, chord)| {
				let text = chord
					.as_ref()
					.map_or_else(String::new, KeyChord::to_shortcut_string);
				(id.clone(), text)
			})
			.collect()
	}
}

impl wx_utils::shortcuts::ShortcutModel for Model {
	type Action = KeyAction;

	fn tabs(&self) -> Vec<String> {
		vec![
			plain(&s::menu_playback()),
			plain(&s::menu_stations()),
			plain(&s::menu_recording()),
			s::kb_tab_app().to_string(),
		]
	}

	fn tab_scope(&self, _tab: usize) -> wx_utils::shortcuts::TabScope {
		// One keymap, three category tabs: they share a mode, so a
		// chord taken under Playback conflicts under Stations too.
		wx_utils::shortcuts::TabScope::Mode(0)
	}

	fn actions(&self, tab: usize) -> Vec<KeyAction> {
		KeyAction::ALL
			.into_iter()
			.filter(|key| key.tab() == tab)
			.collect()
	}

	fn action_name(&self, action: KeyAction) -> String {
		action.label()
	}

	fn chord(&self, _tab: usize, action: KeyAction) -> Option<KeyChord> {
		match self.bindings.get(action.id()) {
			Some(bound) => bound.clone(),
			None => action.default_chord().and_then(KeyChord::parse),
		}
	}

	fn set_chord(&mut self, _tab: usize, action: KeyAction, chord: Option<KeyChord>) {
		self.bindings.insert(action.id().to_string(), chord);
	}

	fn reset_action(&mut self, _tab: usize, action: KeyAction) {
		self.bindings.remove(action.id());
	}

	fn reset_all(&mut self, _tab: usize) {
		self.bindings.clear();
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use wxdragon::prelude::{WXK_DOWN, WXK_ESCAPE, WXK_F5, WXK_LEFT, WXK_RIGHT, WXK_UP};

	fn key(c: char) -> i32 {
		c as i32
	}

	#[test]
	fn every_id_unique_and_tabbed() {
		let mut ids: Vec<&str> = KeyAction::ALL.iter().map(|k| k.id()).collect();
		ids.sort_unstable();
		ids.dedup();
		assert_eq!(ids.len(), KeyAction::ALL.len());
		for tab in 0..4 {
			assert!(
				KeyAction::ALL.iter().any(|k| k.tab() == tab),
				"tab {tab} empty"
			);
		}
		// Recording's own tab, like its menu.
		for key in [
			K::Record,
			K::RecordPause,
			K::RecordSongs,
			K::SaveBuffer,
			K::WriteCurrentSegment,
			K::WritePreviousSegment,
			K::WriteNextSegment,
			K::WriteAllSegments,
			K::ScheduledRecordings,
			K::OpenRecordFolder,
		] {
			assert_eq!(key.tab(), 2, "{}", key.id());
		}
	}

	#[test]
	fn defaults_match_the_old_table() {
		let settings = Settings::default();
		let look = |code, ctrl, alt, shift, main| lookup(&settings, code, ctrl, alt, shift, main);
		assert_eq!(look(key('P'), true, false, false, true), Some(Action::PlayPause));
		for main in [true, false] {
			assert_eq!(look(key(' '), false, false, false, main), Some(Action::PlayPause));
		}
		assert_eq!(look(key(' '), false, false, true, true), None, "Shift+Space is not Space");
		assert_eq!(menu_chord(&settings, &Action::PlayPause), "Ctrl+P", "the menu keeps its key");
		assert_eq!(look(key('R'), true, false, true, true), Some(Action::RecordPause));
		assert_eq!(look(WXK_F5, false, false, false, true), Some(Action::SeekStart));
		assert_eq!(look(WXK_LEFT, true, false, false, true), Some(Action::SeekBack));
		assert_eq!(
			look(WXK_LEFT, true, false, true, true),
			Some(Action::SeekStart)
		);
		assert_eq!(
			look(WXK_RIGHT, true, false, true, false),
			Some(Action::GoLive),
			"go live fires in dialogs too"
		);
		assert_eq!(look(WXK_UP, true, false, false, false), Some(Action::VolumeUp));
		assert_eq!(look(WXK_DOWN, true, false, false, true), Some(Action::VolumeDown));
		assert_eq!(look(WXK_UP, true, false, true, false), Some(Action::VolumeUp5));
		assert_eq!(look(WXK_DOWN, true, false, true, true), Some(Action::VolumeDown5));
		assert_eq!(look(key('1'), true, false, false, true), Some(Action::Sleep(15)));
		assert_eq!(look(key('0'), true, false, false, true), Some(Action::SleepOff));
		assert_eq!(
			look(WXK_LEFT, false, true, false, true),
			Some(Action::PreviousStation)
		);
		assert_eq!(look(WXK_LEFT, false, true, false, false), None, "main only");
		assert_eq!(look(key('3'), false, true, false, true), Some(Action::PlayFavorite(2)));
		assert_eq!(look(key('0'), false, true, false, true), Some(Action::PlayFavorite(9)));
		assert_eq!(look(key('V'), false, true, false, true), Some(Action::FocusVolume));
		assert_eq!(look(WXK_ESCAPE, false, false, false, false), Some(Action::Close));
		assert_eq!(look(WXK_ESCAPE, false, false, false, true), None, "main window");
		assert_eq!(look(key('I'), true, false, false, false), None, "import is main only");
		assert_eq!(look(key('P'), false, false, false, true), None, "plain letters type");
		for main in [true, false] {
			assert_eq!(look(key(','), true, false, false, main), Some(Action::FeatureSettings));
			assert_eq!(look(key('T'), true, false, false, main), Some(Action::FeatureSettings));
		}
	}

	#[test]
	fn control_and_command_are_two_keys_on_a_mac() {
		let command = KeyChord::parse("Ctrl+P").unwrap();
		let control = KeyChord::parse("RawCtrl+P").unwrap();
		let bare = KeyChord::parse("P").unwrap();
		let (cmd, raw) = (Held::from(true), Held { ctrl: false, raw: true });
		let on = |chord: &KeyChord, held, mac| matches(chord, key('P'), held, false, false, mac);
		assert!(on(&command, cmd, true) && !on(&command, raw, true));
		assert!(on(&control, raw, true) && !on(&control, cmd, true));
		assert!(on(&bare, false.into(), true) && !on(&bare, raw, true));
		// One key elsewhere, so a settings file from a Mac still works.
		assert!(on(&control, cmd, false) && on(&command, cmd, false));
	}

	#[test]
	fn user_binding_moves_and_clears() {
		let mut settings = Settings::default();
		settings
			.keys
			.insert(K::SaveBuffer.id().into(), "Ctrl+W".into());
		assert_eq!(
			lookup(&settings, key('W'), true, false, false, true),
			Some(Action::SaveBuffer),
			"a keyless menu action gains a key"
		);
		settings.keys.insert(K::Record.id().into(), String::new());
		assert_eq!(
			lookup(&settings, key('R'), true, false, false, true),
			None,
			"cleared means unbound, not default"
		);
		settings
			.keys
			.insert(K::Record.id().into(), "Ctrl+F9".into());
		assert_eq!(menu_chord(&settings, &Action::Record), "Ctrl+F9");
		assert_eq!(menu_chord(&settings, &Action::SeekBack), "F6");
		settings.keys.remove(K::Record.id());
		assert_eq!(menu_chord(&settings, &Action::Record), "Ctrl+R");
	}

	#[test]
	fn new_menu_actions_can_be_bound_without_stealing_default_keys() {
		for action in [
			K::MoveToPlayingStation,
			K::HideStations,
			K::ExportCurrentList,
			K::ExportAllPlaylists,
			K::ExportFavorites,
		] {
			assert_eq!(action.default_chord(), None);
			let mut settings = Settings::default();
			settings.keys.insert(action.id().into(), "Ctrl+W".into());
			assert_eq!(
				lookup(&settings, key('W'), true, false, false, true),
				Some(action.action())
			);
			assert_eq!(menu_chord(&settings, &action.action()), "Ctrl+W");
			assert_eq!(lookup(&settings, key('W'), true, false, false, false), None);
		}
	}

	#[test]
	fn model_round_trips() {
		let mut settings = Settings::default();
		settings
			.keys
			.insert(K::Play.id().into(), "Ctrl+Shift+P".into());
		let model = Model::from_settings(&settings);
		assert_eq!(
			wx_utils::shortcuts::ShortcutModel::chord(&model, 0, K::Play)
				.map(|c| c.to_shortcut_string()),
			Some("Ctrl+Shift+P".to_string())
		);
		assert_eq!(model.to_settings(), settings.keys);
	}
}
