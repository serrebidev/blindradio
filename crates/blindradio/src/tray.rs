//! The tray icon: hide to it, come back from it, and play from it.

use std::cell::RefCell;
use std::rc::Rc;

use blindradio_core::station::Station;
use wxdragon::prelude::*;

use crate::action::Action;
use crate::app::App;
use crate::main_window::dispatch;
use crate::strings as s;

const ICON_SVG: &[u8] = include_bytes!("../assets/blindradio.svg");

/// What the tray menu offers, in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrayItem {
	PlayPause,
	Stop,
	Favorite(usize),
	Show,
	Exit,
}

/// The menu's shape: Play/Pause, Stop, the favorites, then Show and Exit.
pub fn menu_items(favorites: &[Station]) -> Vec<TrayItem> {
	let mut items = vec![TrayItem::PlayPause, TrayItem::Stop];
	items.extend((0..favorites.len()).map(TrayItem::Favorite));
	items.push(TrayItem::Show);
	items.push(TrayItem::Exit);
	items
}

fn icon_bundle() -> Option<BitmapBundle> {
	BitmapBundle::from_svg_data(ICON_SVG, Size::new(16, 16))
}

fn raise(app: &Rc<RefCell<App>>) {
	let a = app.borrow();
	a.win.frame.show(true);
	if a.win.frame.is_iconized() {
		a.win.frame.iconize(false);
	}
	a.win.frame.raise();
	a.win.frame.set_focus();
}

fn run(app: &Rc<RefCell<App>>, item: TrayItem) {
	match item {
		TrayItem::PlayPause => dispatch(app, Action::PlayPause),
		TrayItem::Stop => dispatch(app, Action::Stop),
		TrayItem::Favorite(i) => dispatch(app, Action::PlayFavorite(i)),
		TrayItem::Show => raise(app),
		TrayItem::Exit => dispatch(app, Action::Exit),
	}
}

/// Builds the menu from the same model the test checks; ids map a choice back.
fn fill(app: &App, ids: &mut Vec<(Id, TrayItem)>) -> Menu {
	let menu = Menu::builder().build();
	let playing = app.tuner.playing().is_some();
	for (index, item) in menu_items(&app.library.favorites).into_iter().enumerate() {
		// A separator before the favorites and before Show.
		if index > 0 && (matches!(item, TrayItem::Show) || matches!(item, TrayItem::Favorite(0))) {
			menu.append_separator();
		}
		let label = match &item {
			TrayItem::PlayPause => if playing { s::pause() } else { s::play() }.to_string(),
			TrayItem::Stop => s::stop().to_string(),
			TrayItem::Favorite(i) => app.library.favorites[*i].name.replace('&', "&&"),
			TrayItem::Show => s::show_window().to_string(),
			TrayItem::Exit => s::exit().to_string(),
		};
		let id = ID_HIGHEST + 9000 + ids.len() as Id;
		ids.push((id, item));
		menu.append(id, &label, "", ItemKind::Normal);
	}
	menu
}

/// The installed icon: keeping it keeps the tray entry.
pub struct Tray {
	backend: Backend,
	/// What the menu was built from, so it is only rebuilt when that changes.
	built: RefCell<Option<(bool, Vec<String>)>>,
	tooltip: RefCell<String>,
}

enum Backend {
	Wx {
		icon: TaskBarIcon,
		/// wx holds the pointer; this keeps it alive, and replaces it when the menu changes.
		menu: RefCell<Menu>,
		ids: Rc<RefCell<Vec<(Id, TrayItem)>>>,
	},
	/// Linux: a StatusNotifierItem, because panels show wx's GtkStatusIcon
	/// to screen readers as a nameless icon with no action (see below).
	#[cfg(target_os = "linux")]
	Sni {
		handle: ksni::blocking::Handle<LinuxTray>,
		/// Its tick drains the SNI commands on the UI thread.
		#[allow(dead_code)]
		timer: Timer<Frame>,
	},
}

impl Tray {
	/// Takes the icon out of the tray; dropping the handle alone does not.
	pub fn remove(&self) {
		match &self.backend {
			Backend::Wx { icon, .. } => {
				icon.remove_icon();
			}
			#[cfg(target_os = "linux")]
			Backend::Sni { handle, .. } => {
				let _ = handle.shutdown();
			}
		}
	}

	/// Follows the playing state, the favorites and the now-playing line.
	pub fn update(&self, app: &App) {
		let playing = app.tuner.playing().is_some();
		let favorites = &app.library.favorites;
		let same = self.built.borrow().as_ref().is_some_and(|(was, names)| {
			*was == playing && names.iter().eq(favorites.iter().map(|st| &st.name))
		});
		if !same {
			*self.built.borrow_mut() =
				Some((playing, favorites.iter().map(|st| st.name.clone()).collect()));
			match &self.backend {
				Backend::Wx { icon, menu, ids } => {
					let mut ids = ids.borrow_mut();
					ids.clear();
					let mut new_menu = fill(app, &mut ids);
					drop(ids);
					icon.set_popup_menu(&mut new_menu);
					*menu.borrow_mut() = new_menu;
				}
				#[cfg(target_os = "linux")]
				Backend::Sni { handle, .. } => {
					handle.update(|tray| tray.follow(app));
				}
			}
		}
		// The title, not the status line: that one ticks every second, and each change
		// here redraws the icon and waits on Explorer on the UI thread.
		let tooltip = app.win.frame.get_title();
		if *self.tooltip.borrow() != tooltip {
			match &self.backend {
				Backend::Wx { icon, .. } => {
					if let Some(bitmap) =
						icon_bundle().and_then(|b| b.get_bitmap(Size::new(16, 16)))
					{
						icon.set_icon(&bitmap, &tooltip);
						*self.tooltip.borrow_mut() = tooltip;
					}
				}
				#[cfg(target_os = "linux")]
				Backend::Sni { handle, .. } => {
					handle.update(|tray| tray.title = tooltip.clone());
					*self.tooltip.borrow_mut() = tooltip;
				}
			}
		}
	}
}

#[cfg(target_os = "linux")]
const ICON_PNG: &[u8] = include_bytes!("../assets/blindradio.png");

/// The tray icon as panels actually present it on Linux: a named button
/// with a click action and a real menu. wx's GtkStatusIcon is an XEmbed
/// plug, which MATE exposes to a screen reader as a nameless icon with no
/// action at all, so Enter and the context menu cannot reach it there;
/// apps that work (Telegram, Discord) register a StatusNotifierItem.
#[cfg(target_os = "linux")]
struct LinuxTray {
	title: String,
	pixmap: Vec<ksni::Icon>,
	playing: bool,
	favorites: Vec<String>,
	play_label: String,
	pause_label: String,
	stop_label: String,
	show_label: String,
	exit_label: String,
	commands: std::sync::mpsc::Sender<TrayItem>,
}

#[cfg(target_os = "linux")]
impl LinuxTray {
	fn follow(&mut self, app: &App) {
		self.playing = app.tuner.playing().is_some();
		self.favorites = app
			.library
			.favorites
			.iter()
			.map(|st| st.name.clone())
			.collect();
		self.play_label = s::play().to_string();
		self.pause_label = s::pause().to_string();
		self.stop_label = s::stop().to_string();
		self.show_label = s::show_window().to_string();
		self.exit_label = s::exit().to_string();
	}
}

#[cfg(target_os = "linux")]
impl ksni::Tray for LinuxTray {
	fn id(&self) -> String {
		"blindradio".into()
	}

	fn title(&self) -> String {
		self.title.clone()
	}

	fn icon_pixmap(&self) -> Vec<ksni::Icon> {
		self.pixmap.clone()
	}

	fn tool_tip(&self) -> ksni::ToolTip {
		ksni::ToolTip {
			icon_name: String::new(),
			icon_pixmap: self.pixmap.clone(),
			title: self.title.clone(),
			description: s::APP_NAME.into(),
		}
	}

	fn activate(&mut self, _x: i32, _y: i32, _token: Option<String>) {
		let _ = self.commands.send(TrayItem::Show);
	}

	fn secondary_activate(&mut self, _x: i32, _y: i32, _token: Option<String>) {
		let _ = self.commands.send(TrayItem::Show);
	}

	fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
		use ksni::menu::StandardItem;
		fn item(label: String, command: TrayItem) -> ksni::MenuItem<LinuxTray> {
			StandardItem {
				// ksni labels are plain text; the & in the wx strings is a mnemonic marker.
				label: label.replace('&', ""),
				activate: Box::new(move |tray: &mut LinuxTray, _token| {
					let _ = tray.commands.send(command.clone());
				}),
				..Default::default()
			}
			.into()
		}
		let mut items = vec![
			item(
				if self.playing {
					self.pause_label.clone()
				} else {
					self.play_label.clone()
				},
				TrayItem::PlayPause,
			),
			item(self.stop_label.clone(), TrayItem::Stop),
		];
		if !self.favorites.is_empty() {
			items.push(ksni::MenuItem::Separator);
			for (index, name) in self.favorites.iter().enumerate() {
				items.push(item(name.clone(), TrayItem::Favorite(index)));
			}
		}
		items.push(ksni::MenuItem::Separator);
		items.push(item(self.show_label.clone(), TrayItem::Show));
		items.push(item(self.exit_label.clone(), TrayItem::Exit));
		items
	}
}

/// The shipped PNG as an ARGB pixmap; no tray at all when it cannot decode.
#[cfg(target_os = "linux")]
fn linux_icon_pixmap() -> Option<Vec<ksni::Icon>> {
	let decoder = png::Decoder::new(std::io::Cursor::new(ICON_PNG));
	let mut reader = decoder.read_info().ok()?;
	let mut buf = vec![0; reader.output_buffer_size()?];
	let info = reader.next_frame(&mut buf).ok()?;
	buf.truncate(info.buffer_size());
	if info.color_type != png::ColorType::Rgba {
		return None;
	}
	let mut data = Vec::with_capacity(buf.len());
	for pixel in buf.as_chunks::<4>().0 {
		// RGBA to ARGB, the StatusNotifierItem pixmap order.
		data.extend_from_slice(&[pixel[3], pixel[0], pixel[1], pixel[2]]);
	}
	Some(vec![ksni::Icon {
		width: info.width as i32,
		height: info.height as i32,
		data,
	}])
}

/// Installs the StatusNotifierItem; `None` when no SNI host is running,
/// so the caller falls back to the wx icon (which a mouse user can still
/// use on desktops without one).
#[cfg(target_os = "linux")]
fn install_sni(app: &Rc<RefCell<App>>) -> Option<Tray> {
	use ksni::blocking::TrayMethods as _;
	let (sender, receiver) = std::sync::mpsc::channel::<TrayItem>();
	let commands = Rc::new(RefCell::new(receiver));
	let mut linux_tray = LinuxTray {
		title: s::APP_NAME.into(),
		pixmap: linux_icon_pixmap()?,
		playing: false,
		favorites: Vec::new(),
		play_label: String::new(),
		pause_label: String::new(),
		stop_label: String::new(),
		show_label: String::new(),
		exit_label: String::new(),
		commands: sender,
	};
	linux_tray.follow(&app.borrow());
	let handle = linux_tray.spawn().ok()?;
	let timer = Timer::new(&app.borrow().win.frame);
	{
		let (a, pending) = (app.clone(), commands.clone());
		timer.on_tick(move |_| {
			let items: Vec<_> = pending.borrow().try_iter().collect();
			for item in items {
				crate::speech::focus_returning();
				run(&a, item);
			}
		});
		timer.start(100, false);
	}
	let tray = Tray {
		backend: Backend::Sni { handle, timer },
		built: RefCell::new(None),
		tooltip: RefCell::new(String::new()),
	};
	tray.update(&app.borrow());
	Some(tray)
}

/// Installs the tray icon; `None` when the icon asset cannot be loaded.
pub fn install(app: &Rc<RefCell<App>>) -> Option<Tray> {
	#[cfg(target_os = "linux")]
	if let Some(tray) = install_sni(app) {
		return Some(tray);
	}
	let bundle = icon_bundle()?;
	let icon = TaskBarIcon::builder()
		.with_icon_bundle(bundle)
		.with_tooltip(s::APP_NAME)
		.build();
	let ids: Rc<RefCell<Vec<(Id, TrayItem)>>> = Rc::new(RefCell::new(Vec::new()));
	let mut menu = fill(&app.borrow(), &mut ids.borrow_mut());
	icon.set_popup_menu(&mut menu);

	// Bound before the icon moves into the handle. macOS has no click event in wxDragon, so the
	// menu's Show is the only way in there.
	#[cfg(target_os = "windows")]
	{
		// A single click is the mouse way back in. Keyboard activation of the
		// icon (Enter in the notification area) and a double-click arrive as
		// a double-click event instead, never as left-up: bind both, or the
		// window cannot be brought back without the menu.
		let a = app.clone();
		icon.on_left_up(move |_| raise(&a));
		let a = app.clone();
		icon.on_left_double_click(move |_| raise(&a));
	}
	#[cfg(target_os = "linux")]
	{
		let a = app.clone();
		icon.on_left_down(move |_| raise(&a));
	}
	{
		let (a, ids) = (app.clone(), ids.clone());
		icon.on_menu(move |e| {
			crate::speech::focus_returning();
			let id = e.get_id();
			let item = ids
				.borrow()
				.iter()
				.find(|(known, _)| *known == id)
				.map(|(_, item)| item.clone());
			if let Some(item) = item {
				run(&a, item);
			}
		});
	}

	let tray = Tray {
		backend: Backend::Wx {
			icon,
			menu: RefCell::new(menu),
			ids,
		},
		built: RefCell::new(None),
		tooltip: RefCell::new(String::new()),
	};
	tray.update(&app.borrow());
	Some(tray)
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
	fn tray_menu_items() {
		assert_eq!(
			menu_items(&[]),
			vec![
				TrayItem::PlayPause,
				TrayItem::Stop,
				TrayItem::Show,
				TrayItem::Exit
			],
			"no favorites: no favorites group"
		);
		let favorites = [station("a"), station("b")];
		assert_eq!(
			menu_items(&favorites),
			vec![
				TrayItem::PlayPause,
				TrayItem::Stop,
				TrayItem::Favorite(0),
				TrayItem::Favorite(1),
				TrayItem::Show,
				TrayItem::Exit
			],
			"favorites in order, before Show"
		);
	}
}
