//! The main window: the Stations dial, now playing, the playback buttons, Volume and the message
//! line.

use std::cell::RefCell;
use std::rc::Rc;

use blindradio_core::station::{Source, Station};
use wx_utils::confirm;
use wxdragon::event::{Event, EventType, WxEvtHandler};
use wxdragon::prelude::*;

use crate::action::{Action, app_key};
use crate::app::App;
use crate::dial_tree::{DialHooks, DialTree};
use crate::dialogs;
use crate::help;
use crate::menus;
use crate::strings as s;

const POLL_MS: i32 = 50;

#[derive(Clone)]
pub struct MainWindow {
	pub frame: Frame,
	/// Holds every control: Hide Stations lays it out again.
	pub panel: Panel,
	pub filter_label: StaticText,
	/// The dial: the SerrebiRadio collection, or the collection last played from.
	pub stations: DialTree,
	/// Narrows the tree to matching stations; typing in the tree itself
	/// jumps by first letters instead.
	pub filter: TextCtrl,
	/// `Stopped`, `<station>` or `<song> - <station>`.
	pub now_playing: StaticText,
	/// The status bar: the same line, where a screen reader's status
	/// bar command looks for it. On Windows it lives in the strip
	/// window (see status_strip); elsewhere in the frame itself.
	pub status_bar: StatusBar,
	/// Windows only: the borderless owned window hosting the status
	/// bar along the frame's bottom edge. None elsewhere.
	#[cfg_attr(not(windows), allow(dead_code))]
	pub status_strip: Option<Frame>,
	pub play: Button,
	pub stop: Button,
	pub mute: Button,
	pub favorite: Button,
	pub volume: Slider,
	/// The last message; it stays until the next one.
	pub message: StaticText,
}

/// A label shown as typed: a lone `&` would underline the next letter.
pub fn escape(text: &str) -> String {
	text.replace('&', "&&")
}

pub fn build() -> MainWindow {
	let frame = Frame::builder()
		.with_title(s::APP_NAME)
		.with_size(Size::new(640, 520))
		.build();
	// The status bar. On Windows it cannot live in this frame at all:
	// NVDA's status line command hit-tests the frame's bottom-left
	// corner, which is border, outside the client area every in-frame
	// bar is clipped to (see status_strip). Elsewhere the frame's own
	// bar is fine. Bar style is wxSTB_DEFAULT_STYLE either way:
	// SIZEGRIP | SHOW_TIPS | ELLIPSIZE_END | FULL_REPAINT_ON_RESIZE.
	#[cfg(windows)]
	let (status_strip, status_bar, strip_pad) = crate::status_strip::build(&frame);
	#[cfg(not(windows))]
	let (status_strip, strip_pad) = (None, 0);
	#[cfg(not(windows))]
	let status_bar = frame_status_bar(&frame);
	status_bar.set_status_text(&s::stopped(), 0);
	let panel = Panel::builder(&frame).build();
	// wxMSW names a control after the label created just before it.
	let filter_label = StaticText::builder(&panel).with_label(&s::filter()).build();
	let filter = TextCtrl::builder(&panel).build();
	let stations = DialTree::new(&panel, &s::stations());
	let now_playing = StaticText::builder(&panel).with_label(&s::stopped()).build();
	let play = Button::builder(&panel).with_label(&s::play()).build();
	let stop = Button::builder(&panel).with_label(&s::stop()).build();
	let mute = Button::builder(&panel).with_label(&s::mute()).build();
	let favorite = Button::builder(&panel)
		.with_label(&menus::plain(&menus::favorite_label(false)))
		.build();
	// wxMSW names a control after the label created just before it.
	let volume_label = StaticText::builder(&panel).with_label(&s::volume()).build();
	let volume = Slider::builder(&panel)
		.with_min_value(0)
		.with_max_value(crate::app::MAX_POINTS)
		.build();
	let message = StaticText::builder(&panel).with_label("").build();

	let buttons = BoxSizer::builder(Orientation::Horizontal).build();
	for b in [&play, &stop, &mute, &favorite] {
		buttons.add(b, 0, SizerFlag::All, 5);
	}
	let sizer = BoxSizer::builder(Orientation::Vertical).build();
	sizer.add(
		&filter_label,
		0,
		SizerFlag::Left | SizerFlag::Right | SizerFlag::Top,
		5,
	);
	sizer.add(&filter, 0, SizerFlag::Expand | SizerFlag::All, 5);
	sizer.add(
		&stations.label,
		0,
		SizerFlag::Left | SizerFlag::Right | SizerFlag::Top,
		5,
	);
	sizer.add(&stations.list, 1, SizerFlag::Expand | SizerFlag::All, 5);
	sizer.add(&now_playing, 0, SizerFlag::Expand | SizerFlag::All, 5);
	sizer.add_sizer(&buttons, 0, SizerFlag::All, 0);
	sizer.add(&volume_label, 0, SizerFlag::All, 5);
	sizer.add(&volume, 0, SizerFlag::Expand | SizerFlag::All, 5);
	sizer.add(&message, 0, SizerFlag::Expand | SizerFlag::All, 5);
	// The strip overlays the frame's bottom edge; keep the panel's
	// content clear of it (0 off Windows).
	if strip_pad > 0 {
		sizer.add_spacer(strip_pad);
	}
	panel.set_sizer(sizer, true);
	// wxGTK never sends the frame a size event it did not ask for, so without this
	// the panel keeps its 20x20 default size and every control sits at the corner
	// unsized: the window opens blank on Linux. Layout by hand: the frame sizes
	// its one child, then the panel's sizer lays the controls out.
	frame.layout();
	panel.layout();
	MainWindow {
		frame,
		panel,
		filter_label,
		stations,
		filter,
		now_playing,
		status_bar,
		status_strip,
		play,
		stop,
		mute,
		favorite,
		volume,
		message,
	}
}

/// The frame's own status bar, for the platforms without the strip.
#[cfg(not(windows))]
fn frame_status_bar(frame: &Frame) -> StatusBar {
	let status_bar = frame.create_status_bar(1, 0x10131, ID_ANY as i32, "statusBar");
	// Topmost among the frame's children: the panel is created after
	// the bar and would otherwise cover it.
	status_bar.raise();
	status_bar
}

/// Shows a window that can change the library, then what it asked for next.
fn show_library_dialog(app: &Rc<RefCell<App>>, show: fn(&Rc<RefCell<App>>) -> Option<Action>) {
	let before = app.borrow().library.clone();
	let next = show(app);
	// Changes there (renames, moves, reordered folders) write the library;
	// the dial behind the dialog was built before
	// it opened and stayed stale until a restart. Rebuild it
	// then, and only then: a rebuild stalls the window and floods
	// the screen reader, and most visits change nothing.
	{
		let mut a = app.borrow_mut();
		if a.library != before {
			a.refresh_dial();
		}
	}
	if let Some(next) = next {
		dispatch(app, next);
	}
}

/// Every menu item, button and key runs through here.
pub fn dispatch(app: &Rc<RefCell<App>>, action: Action) {
	match action {
		// Modal: the poll timer borrows the app while it is open.
		Action::About => {
			let frame = app.borrow().win.frame;
			help::about(&frame);
		}
		Action::Help => {
			if !help::open(&help::guide(), "readme.html") {
				app.borrow_mut().say(&s::no_browser());
			}
		}
		Action::ViewChangelog => {
			if !help::open(&help::changelog(), "changelog.html") {
				app.borrow_mut().say(&s::no_browser());
			}
		}
		Action::GitHubPage => {
			if !help::open_website() {
				app.borrow_mut().say(&s::no_browser());
			}
		}
		Action::ReportIssue => {
			let frame = app.borrow().win.frame;
			if !help::report_issue(&frame) {
				app.borrow_mut().say(&s::no_browser());
			}
		}
		Action::OpenSearch => {
			if let Some(next) = dialogs::search::show(app) {
				dispatch(app, next);
			}
		}
		Action::OpenBrowse => show_library_dialog(app, dialogs::browse::show),
		Action::OpenFavorites => show_library_dialog(app, dialogs::favorites::show),
		Action::OpenRecent => {
			if let Some(next) = dialogs::recent::show(app) {
				dispatch(app, next);
			}
		}
		Action::NewCustomStation => {
			if let Some(next) = dialogs::custom_station::show(app) {
				dispatch(app, next);
			}
		}
		Action::OpenCollections => show_library_dialog(app, dialogs::collections::show),
		Action::AddToCollection => {
			let station = app.borrow().station_here();
			match station {
				Some(st) => {
					let frame = app.borrow().win.frame;
					dialogs::add_to_collection::choose(app, &frame, &st);
				}
				None => app.borrow_mut().say(&s::no_station_here()),
			}
		}
		Action::OpenUrl => {
			// Quick playback or a test: the URL plays as a throwaway
			// station and is not added anywhere (Recent still lists it).
			let frame = app.borrow().win.frame;
			let prompt = TextEntryDialog::builder(&frame, &s::stream_url().replace('&', ""), &s::open_url_title())
				.with_default_value(&crate::clipboard::url())
				.with_style(TextEntryDialogStyle::Default | TextEntryDialogStyle::ProcessEnter)
				.build();
			let link = (prompt.show_modal() == ID_OK).then(|| prompt.get_value()).flatten();
			prompt.destroy();
			if let Some(link) = link.filter(|s| !s.trim().is_empty()) {
				let link = dialogs::custom_station::clean_url(&link);
				if dialogs::custom_station::is_stream_url(&link) {
					app.borrow_mut().play(Station {
						id: format!("url:{link}"),
						name: link.clone(),
						url: link,
						source: Source::Custom,
						info: None,
						details: Default::default(),
					});
				} else {
					app.borrow_mut().say(&s::not_a_stream_url());
				}
			}
		}
		Action::DetectStreams => {
			if let Some(next) = dialogs::page_streams::show(app) {
				dispatch(app, next);
			}
		}
		Action::Import => dialogs::collections::import(app, false),
		Action::ImportAsCollection => dialogs::collections::import(app, true),
		Action::ImportFolder => dialogs::collections::import_folder(app, false),
		Action::ImportFolderAsCollection => dialogs::collections::import_folder(app, true),
		Action::ExportCurrentList
		| Action::ExportToFolder
		| Action::ExportAllPlaylists
		| Action::ExportFavorites => {
			App::export_playlist(app, &action);
		}
		Action::SongHistory => {
			if let Some(next) = dialogs::history::show(app) {
				dispatch(app, next);
			}
		}
		Action::Equalizer => {
			if let Some(next) = dialogs::equalizer::show(app) {
				dispatch(app, next);
			}
		}
		Action::TuneReceiver => {
			if let Some(next) = dialogs::tune::show(app) {
				dispatch(app, next);
			}
		}
		Action::ScheduledRecordings => {
			if let Some(next) = dialogs::schedules::show(app) {
				dispatch(app, next);
			}
		}
		Action::GlobalHotkeys => {
			if let Some(next) = dialogs::hotkeys::show(app) {
				dispatch(app, next);
			}
		}
		Action::KeyboardShortcuts => {
			if let Some(next) = dialogs::keys::show(app) {
				dispatch(app, next);
			}
		}
		Action::FeatureSettings => {
			if let Some(next) = dialogs::features::show(app) {
				dispatch(app, next);
			}
		}
		Action::EditStation => {
			let station = app.borrow().station_here();
			match station {
				Some(st) => {
					if let Some(next) = dialogs::custom_station::show_edit(app, &st) {
						dispatch(app, next);
					}
				}
				None => app.borrow_mut().say(&s::no_station_here()),
			}
		}
		Action::StationInfo => {
			let station = app.borrow().station_here();
			match station {
				Some(st) => {
					if let Some(next) = dialogs::station_info::show(app, &st) {
						dispatch(app, next);
					}
				}
				None => app.borrow_mut().say(&s::no_station_here()),
			}
		}
		Action::PlayingStationInfo => {
			let station = app.borrow().tuner.playing().cloned();
			match station {
				Some(st) => {
					if let Some(next) = dialogs::station_info::show(app, &st) {
						dispatch(app, next);
					}
				}
				None => app.borrow_mut().say(&s::nothing_playing()),
			}
		}
		a => app.borrow_mut().run(a),
	}
}

/// Volume slider keys: Up and PageUp raise (a native trackbar lowers on them).
pub fn volume_step(code: i32) -> Option<i32> {
	match code {
		WXK_UP | WXK_RIGHT => Some(1),
		WXK_DOWN | WXK_LEFT => Some(-1),
		WXK_PAGEUP => Some(10),
		WXK_PAGEDOWN => Some(-10),
		_ => None,
	}
}

pub fn bind(app: &Rc<RefCell<App>>) {
	let win = app.borrow().win.clone();

	let a1 = app.clone();
	let hooks = DialHooks {
		on_delete: Some(Rc::new(move |i| a1.borrow_mut().delete_from_dial(i))),
	};
	win.stations.bind(app, hooks);

	// The filter box narrows the tree as it changes; Escape empties it.
	let (a, filter) = (app.clone(), win.filter);
	win.filter.bind_internal(EventType::TEXT, move |e: Event| {
		e.skip(true);
		a.borrow_mut().dial_filter_set(filter.get_value());
	});
	let filter = win.filter;
	win.filter
		.bind_internal(EventType::KEY_DOWN, move |e: Event| {
			if e.get_key_code() == Some(WXK_ESCAPE) {
				e.skip(false);
				filter.set_value("");
			} else {
				e.skip(true);
			}
		});

	let a = app.clone();
	win.frame.on_menu_selected(move |e| {
		let action = a.borrow().menus.action(e.get_id());
		if let Some(action) = action {
			dispatch(&a, action);
		}
	});

	for (button, action) in [
		(win.play, Action::PlayPause),
		(win.stop, Action::Stop),
		(win.mute, Action::Mute),
		(win.favorite, Action::ToggleFavorite),
	] {
		let a = app.clone();
		button.on_click(move |_| dispatch(&a, action.clone()));
	}

	let a = app.clone();
	win.volume.on_slider(move |e| {
		dispatch(&a, Action::SetVolume(e.get_value().clamp(0, crate::app::MAX_POINTS) as u8));
	});
	let (a, volume) = (app.clone(), win.volume);
	win.volume.on_key_down(move |e| {
		let WindowEventData::Keyboard(key) = e else {
			return;
		};
		let plain = !(key.control_down() || key.alt_down() || key.shift_down());
		match key.get_key_code().and_then(volume_step).filter(|_| plain) {
			Some(step) => {
				// Consumed, or the native trackbar moves it as well (the wrong way).
				key.event.skip(false);
				let v = (volume.get_value() + step).clamp(0, crate::app::MAX_POINTS) as u8;
				dispatch(&a, Action::SetVolume(v));
			}
			None => key.event.skip(true),
		}
	});

	let a = app.clone();
	win.frame.on_char_hook(move |e| {
		// A dialog is up: its controls keep their keys. Without this, a
		// Ctrl+V aimed at a text field became Paste Station and the app
		// answered "Nothing to paste" while the text never landed.
		if a.borrow().dialog_open {
			if let WindowEventData::Keyboard(key) = &e {
				key.event.skip(true);
			}
			return;
		}
		// The Filter box is a text field in this window: the clipboard
		// trio edits its text, not the station list.
		if dialogs::event_in_text(&e)
			&& let WindowEventData::Keyboard(key) = &e
			&& let Some(code) = key.get_key_code()
			&& crate::action::is_text_edit_chord(
				code,
				crate::keys::Held::of(key),
				key.alt_down(),
				key.shift_down(),
			) {
			key.event.skip(true);
			return;
		}
		let on_list = dialogs::event_on_list(&e);
		let WindowEventData::Keyboard(key) = e else {
			return;
		};
		let action = key.get_key_code().and_then(|code| {
			if crate::action::space_stays_native(
				code,
				crate::keys::Held::of(&key),
				key.alt_down(),
				key.shift_down(),
				on_list,
			) {
				return None;
			}
			app_key(
				&a.borrow().settings,
				code,
				crate::keys::Held::of(&key),
				key.alt_down(),
				key.shift_down(),
				true,
			)
		});
		match action {
			// wxDragon skips by default: unconsumed, the key would also reach the menu
			// accelerators and the focused control, and run twice.
			Some(action) => {
				key.event.skip(false);
				dispatch(&a, action);
			}
			None => key.event.skip(true),
		}
	});

	// Coming back to the window (Alt+Tab) lands on the station tree.
	// Sometimes Windows hands the returning focus to the menu bar
	// instead, and the whole menu reads as one line; the tree is
	// where the user left off, so put it back there. A dialog keeps
	// its own focus.
	let a = app.clone();
	win.frame.on_activate(move |e| {
		let WindowEventData::Activate(data) = e else {
			return;
		};
		if data.is_active() {
			// A dialog closing lands here too.
			crate::speech::focus_returning();
			// Raising the frame during poll can activate it while App is borrowed.
			if let Ok(a) = a.try_borrow()
				&& !a.dialog_open
			{
				a.focus_home();
			}
		}
	});

	// The poll loop's focus rescue stands down while a menu is open:
	// during menu navigation the frame holds the focus legitimately.
	let a = app.clone();
	win.frame.track_menu_lifecycle(move |_, opening| {
		a.borrow_mut().menu_open = opening;
		if !opening {
			crate::speech::focus_returning();
		}
	});

	let a = app.clone();
	win.frame.on_close(move |e| {
		let WindowEventData::General(e) = e else {
			return;
		};
		// Hide to the tray instead of closing, when that setting is on. The
		// veto is the explicit cancel: skip(false) alone leaves the close to
		// the default handler's reading of it.
		// Action::Exit still holds the app: it has asked and prepared the quit.
		let Ok(held) = a.try_borrow() else {
			return e.skip(true);
		};
		let to_tray = held.settings.close_to_tray;
		drop(held);
		if to_tray {
			e.veto();
			e.skip(false);
			a.borrow().win.frame.hide();
			return;
		}
		// A recording in progress is the one thing a close destroys:
		// ask before ending it (what is recorded so far is saved).
		// Hiding to the tray above keeps recording, so it never asks;
		// Action::Exit asks first itself, and by the time it reaches
		// here the tuner is stopped and this stays quiet.
		if a.borrow().tuner.is_recording()
			&& !confirm(&a.borrow().win.frame, s::rec_close_ask(), &s::rec_change_title())
		{
			e.veto();
			e.skip(false);
			return;
		}
		// Exit already prepared the quit and still holds the app.
		if let Ok(mut app) = a.try_borrow_mut() {
			app.prepare_exit();
		}
		e.skip(true);
	});

	// wx answers Windows' "may the session end?" by closing the frame, so Close to Tray or
	// the recording question above would hold up the shutdown. Consumed without a veto: yes.
	#[cfg(windows)]
	if let Some(wx) = get_app_instance() {
		wx.bind_internal(EventType::QUERY_END_SESSION, |e| e.skip(false));
		let a = app.clone();
		wx.bind_internal(EventType::END_SESSION, move |e| {
			if let Ok(mut app) = a.try_borrow_mut() {
				app.end_session();
			}
			e.skip(true);
		});
	}

	let a = app.clone();
	if let Some(timer) = &app.borrow().timer {
		// A question asked from inside the app holds it while the timer runs on.
		timer.on_tick(move |_| {
			if let Ok(mut app) = a.try_borrow_mut() {
				app.poll();
			}
		});
		timer.start(POLL_MS, false);
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn volume_keys_direction() {
		assert_eq!(volume_step(WXK_UP), Some(1));
		assert_eq!(volume_step(WXK_PAGEUP), Some(10));
		assert_eq!(volume_step(WXK_DOWN), Some(-1));
		assert_eq!(volume_step(WXK_PAGEDOWN), Some(-10));
		assert_eq!(volume_step(WXK_HOME), None, "Home and End stay native");
	}

	#[test]
	fn escape_keeps_ampersands() {
		assert_eq!(escape("R&B Hits"), "R&&B Hits");
	}
}
