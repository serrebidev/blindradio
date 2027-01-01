//! Tune Receiver: the frequency and mode of the web receiver that is playing.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use blindradio_core::receiver::{self, Change, Fine, Kind, Narrowed, SQUELCH, Seek, Sought, State, TONES};
use blindradio_core::station::Station;
use wxdragon::prelude::*;

use crate::action::Action;
use crate::app::App;
use crate::bridge::WindowToken;
use crate::strings as s;

const REFRESH_MS: i32 = 500;
/// A receiver still reports the old frequency this long after a step: do not go back to it.
const SETTLES: Duration = Duration::from_millis(2500);
/// How long a seek listens to one frequency, at least: the signal must be from there, and servers
/// take listeners that hurry for robots.
const SEEK_LISTENS: Duration = Duration::from_millis(900);
/// The same where speech has to be caught between its pauses.
const SPEECH_LISTENS: Duration = Duration::from_millis(1800);
const SHORTWAVE_END: u64 = 30_000_000;
const SIZE: (i32, i32) = (780, 720);
const FULL_SIZE: (i32, i32) = (780, 900);

fn step_label(hz: u64) -> String {
	format!("{} kHz", hz as f64 / 1000.0)
}

/// The name of the frequency box: its unit, and who else hears a change.
fn frequency_label(state: &State) -> String {
	match (state.kind.is_shared(), state.others) {
		(true, Some(n)) => s::frequency_shared_by().replace("{count}", &n.to_string()),
		(true, None) => s::frequency_shared(),
		_ => s::frequency_in(),
	}
	.replace("{unit}", state.unit())
}

/// The name of the band list. Its choice moves whoever is on the same radio.
fn band_label(state: &State) -> String {
	match state.others {
		Some(0) => s::receiver_band(),
		Some(n) => s::receiver_band_shared_by().replace("{count}", &n.to_string()),
		None => s::receiver_band_shared(),
	}
}

/// Shows or hides one control behind More Controls.
type ShowFn = Box<dyn Fn(bool)>;

enum Search {
	/// The next station, up or down.
	Station(Seek, bool),
	/// The best spot of this one, with the filter as it has to be for that.
	Spot { fine: Fine, _filter: Option<Narrowed> },
}

/// A search under way. Dropped, it gives the filter back.
struct Seeking {
	search: Search,
	/// The strongest heard here so far.
	loudest: i32,
	/// The frequency being measured, and since when.
	asked: u64,
	since: Instant,
	/// The receiver was there a tick ago.
	there: bool,
}

fn select(choice: Choice, at: Option<usize>) {
	if let Some(at) = at {
		choice.set_selection(at as u32);
	}
}

fn chosen(choice: Choice) -> Option<usize> {
	choice.get_selection().map(|at| at as usize)
}

fn status(state: Option<&State>) -> String {
	let Some(state) = state else {
		return s::receiver_gone();
	};
	[
		Some(format!("{}: {}", s::frequency(), state.describe())),
		state.band.and_then(|at| state.bands.get(at)).map(|b| format!("{}: {}", s::receiver_band_name(), b.name)),
		state.station.as_ref().map(|n| format!("{}: {n}", s::receiver_station())),
		state.pi.as_ref().map(|pi| format!("{}: {pi}", s::station_code())),
		state.distance.map(|km| format!("{}: {km} km", s::transmitter_distance())),
		state.stereo.filter(|_| state.is_fm()).map(|on| if on { s::sound_stereo() } else { s::sound_mono() }),
		state.signal_label().map(|l| format!("{}: {l}", s::signal())),
		state.others.map(|n| format!("{}: {n}", s::other_listeners())),
		Some(format!("{}: {}", s::receiver_range(), state.range())),
	]
	.into_iter()
	.flatten()
	.collect::<Vec<_>>()
	.join("\n")
}

/// `9.8`, as it is typed.
fn width_label(hz: u32) -> String {
	(f64::from(hz) / 1000.0).to_string()
}

/// Squelch levels to choose from; the first choice is off.
fn squelch_levels() -> impl Iterator<Item = i32> {
	SQUELCH.step_by(5)
}

/// Automatic and the mode's usual widths in `width`, the one in use typed in.
fn fill_widths(width: ComboBox, state: &State) {
	let automatic = s::automatic();
	let items: Vec<String> = std::iter::once(automatic.clone()).chain(state.widths().into_iter().map(width_label)).collect();
	width.set_items(&items.iter().map(String::as_str).collect::<Vec<_>>());
	// Filling the list empties the box.
	width.change_value(&state.chosen_width().map_or(automatic, width_label));
}

/// Shows `text` in a read-only box without moving the reader's place in it.
fn show_text(control: TextCtrl, text: &str) {
	let at = control.get_insertion_point();
	control.change_value(text);
	control.set_insertion_point(at);
}

pub fn show(app: &Rc<RefCell<App>>) -> Option<Action> {
	let station = app.borrow().tuner.playing().cloned();
	// Connecting, or it did not let us in.
	let absent = if station.as_ref().is_some_and(|st| receiver::is_known(&st.url)) { s::receiver_gone() } else { s::no_receiver() };
	let Some((station, state)) = station.and_then(|st| receiver::state(&st.url).map(|r| (st, r))) else {
		app.borrow_mut().say(&absent);
		return None;
	};
	if !state.tunable {
		// The frequency is unknown until the receiver has answered.
		let why = if state.hz == 0 {
			s::receiver_connecting()
		} else {
			format!("{}. {}", s::receiver_locked(), state.summary())
		};
		let parent = app.borrow().top_window();
		// Its listeners can still ask somebody who may tune it.
		let chat = state.hz != 0 && state.chat.is_some();
		if chat {
			crate::speech::focus_returning();
		}
		app.borrow_mut().say(&why);
		return if chat { crate::dialogs::chat::show(app, &*parent, &station) } else { None };
	}
	let parent = app.borrow().top_window();
	let dialog = Dialog::builder(&*parent, &format!("{} - {}", s::tune_title(), station.name)).build();
	let sizer = BoxSizer::builder(Orientation::Vertical).build();
	let label = |text: &str| {
		let label = StaticText::builder(&dialog).with_label(text).build();
		sizer.add(&label, 0, SizerFlag::Left | SizerFlag::Right | SizerFlag::Top, 5);
		label
	};
	// Each label is created just before the control it names. FM-DX is one radio for everybody on
	// it, and the label is what a screen reader says before anything can be changed.
	let mut band_named = band_label(&state);
	let bands = (!state.bands.is_empty()).then(|| {
		let name = label(&band_named);
		let bands = Choice::builder(&dialog).build();
		for b in &state.bands {
			bands.append(&b.name);
		}
		select(bands, state.band);
		sizer.add(&bands, 0, SizerFlag::Expand | SizerFlag::All, 5);
		(name, bands)
	});
	// A multiplex lists its programmes only once it is heard.
	let programmes = (state.kind == Kind::OpenWebRx).then(|| {
		let name = label(&s::receiver_programme());
		let programmes = Choice::builder(&dialog).build();
		sizer.add(&programmes, 0, SizerFlag::Expand | SizerFlag::All, 5);
		name.show(false);
		programmes.show(false);
		(name, programmes)
	});
	let mut named = frequency_label(&state);
	let name = label(&named);
	let frequency = TextCtrl::builder(&dialog).with_value(&state.number(state.hz)).build();
	sizer.add(&frequency, 0, SizerFlag::Expand | SizerFlag::All, 5);
	label(&s::tune_step());
	let step = Choice::builder(&dialog).build();
	step.append(&s::automatic());
	for hz in state.steps() {
		step.append(&step_label(*hz));
	}
	step.set_selection(0);
	sizer.add(&step, 0, SizerFlag::Expand | SizerFlag::All, 5);
	let seek_down = Button::builder(&dialog).with_label(&s::seek_down()).build();
	sizer.add(&seek_down, 0, SizerFlag::All, 5);
	let seek_up = Button::builder(&dialog).with_label(&s::seek_up()).build();
	sizer.add(&seek_up, 0, SizerFlag::All, 5);
	let modes = Rc::new(state.modes.clone());
	let mode = (!modes.is_empty()).then(|| {
		label(&s::receiver_mode());
		let mode = Choice::builder(&dialog).build();
		for m in modes.iter() {
			mode.append(m.label);
		}
		if let Some(i) = modes.iter().position(|m| Some(*m) == state.mode) {
			mode.set_selection(i as u32);
		}
		sizer.add(&mode, 0, SizerFlag::Expand | SizerFlag::All, 5);
		mode
	});
	let tune = Button::builder(&dialog).with_label(&s::tune_button()).build();
	tune.set_default();
	sizer.add(&tune, 0, SizerFlag::All, 5);
	// Schedules are of shortwave and below, and picking from them must not move other listeners.
	let directory = (!state.kind.is_shared() && state.low_hz < SHORTWAVE_END).then(|| {
		let directory = Button::builder(&dialog).with_label(&s::frequencies_button()).build();
		sizer.add(&directory, 0, SizerFlag::All, 5);
		directory
	});
	let chat = Button::builder(&dialog).with_label(&s::receiver_chat()).build();
	sizer.add(&chat, 0, SizerFlag::All, 5);
	// Few need the rest: it stays out of the way until asked for.
	let more = Button::builder(&dialog).with_label(&s::more_controls()).build();
	sizer.add(&more, 0, SizerFlag::All, 5);
	let hidden: RefCell<Vec<ShowFn>> = RefCell::default();
	let label = |text: &str| {
		let label = label(text);
		hidden.borrow_mut().push(Box::new(move |on| {
			label.show(on);
		}));
		label
	};
	let choice = |name: &str, items: &[String], at: Option<usize>| {
		label(name);
		let choice = Choice::builder(&dialog).build();
		for item in items {
			choice.append(item);
		}
		select(choice, at);
		sizer.add(&choice, 0, SizerFlag::Expand | SizerFlag::All, 5);
		hidden.borrow_mut().push(Box::new(move |on| {
			choice.show(on);
		}));
		choice
	};
	let check = |name: &str, on: bool| {
		let check = CheckBox::builder(&dialog).with_label(name).build();
		check.set_value(on);
		sizer.add(&check, 0, SizerFlag::All, 5);
		hidden.borrow_mut().push(Box::new(move |on| {
			check.show(on);
		}));
		check
	};
	let shared = state.kind.is_shared();
	let width = (!state.widths().is_empty()).then(|| {
		label(&if shared { s::filter_width_shared() } else { s::filter_width() });
		let width = ComboBox::builder(&dialog).build();
		fill_widths(width, &state);
		sizer.add(&width, 0, SizerFlag::Expand | SizerFlag::All, 5);
		hidden.borrow_mut().push(Box::new(move |on| {
			width.show(on);
		}));
		width
	});
	let cuts = state.edges().filter(|_| !shared).map(|(low, high)| {
		let cut = |name: &str, hz: i64| {
			label(name);
			let cut = TextCtrl::builder(&dialog).with_value(&hz.to_string()).build();
			sizer.add(&cut, 0, SizerFlag::Expand | SizerFlag::All, 5);
			hidden.borrow_mut().push(Box::new(move |on| {
				cut.show(on);
			}));
			cut
		};
		(cut(&s::low_cut(), low), cut(&s::high_cut(), high))
	});
	let antenna = (state.antennas.len() > 1).then(|| choice(&s::antenna(), &state.antennas, state.antenna));
	let filters: Vec<CheckBox> = state.filters.iter()
		.map(|(name, on)| check(&s::shared_filter().replace("{name}", &name.replace('&', "&&")), *on))
		.collect();
	let squelch = (state.kind == Kind::OpenWebRx).then(|| {
		let items: Vec<String> = std::iter::once(s::off()).chain(squelch_levels().map(|l| format!("{l} dBm"))).collect();
		let at = squelch_levels().position(|l| Some(l) == state.squelch).map_or(0, |i| i + 1);
		choice(&s::squelch(), &items, Some(at))
	});
	let decoders = state.decoders.clone();
	let decoder = (!decoders.is_empty()).then(|| {
		let items: Vec<String> = std::iter::once(s::off()).chain(decoders.iter().map(|d| d.label.to_owned())).collect();
		let at = decoders.iter().position(|d| Some(*d) == state.decoder).map_or(0, |i| i + 1);
		let decoder = choice(&s::text_decoder(), &items, Some(at));
		label(&s::decoder_tone());
		let tone = TextCtrl::builder(&dialog).with_value(&state.tone.to_string()).build();
		sizer.add(&tone, 0, SizerFlag::Expand | SizerFlag::All, 5);
		hidden.borrow_mut().push(Box::new(move |on| {
			tone.show(on);
		}));
		(decoder, tone)
	});
	let mono = state.mono.map(|on| check(&s::force_mono(), on));
	let details_name = StaticText::builder(&dialog).with_label(&s::receiver_status()).build();
	sizer.add(&details_name, 0, SizerFlag::Left | SizerFlag::Right | SizerFlag::Top, 5);
	let details = TextCtrl::builder(&dialog)
		.with_style(TextCtrlStyle::MultiLine | TextCtrlStyle::ReadOnly)
		.with_value(&status(Some(&state)))
		.build();
	sizer.add(&details, 1, SizerFlag::Expand | SizerFlag::All, 5);
	let decoded = decoder.map(|_| {
		label(&s::decoded_text());
		let decoded = TextCtrl::builder(&dialog)
			.with_style(TextCtrlStyle::MultiLine | TextCtrlStyle::ReadOnly)
			.with_value(&state.text)
			.build();
		sizer.add(&decoded, 1, SizerFlag::Expand | SizerFlag::All, 5);
		hidden.borrow_mut().push(Box::new(move |on| {
			decoded.show(on);
		}));
		decoded
	});
	let buttons = BoxSizer::builder(Orientation::Horizontal).build();
	let add = state.link().map(|_| {
		[s::add_tuned(), s::add_tuned_main(), crate::menus::plain(&s::copy_url())].map(|name| {
			let add = Button::builder(&dialog).with_label(&name).build();
			buttons.add(&add, 0, SizerFlag::All, 5);
			add
		})
	});
	let close = Button::builder(&dialog)
		.with_id(ID_CANCEL)
		.with_label(&s::close())
		.build();
	buttons.add(&close, 0, SizerFlag::All, 5);
	sizer.add_sizer(&buttons, 0, SizerFlag::All, 0);
	dialog.set_sizer(sizer, true);
	dialog.set_size(Size::new(SIZE.0, SIZE.1));
	let hidden = hidden.into_inner();
	let show_more = move |on: bool| {
		hidden.iter().for_each(|show| show(on));
		dialog.layout();
	};
	show_more(false);
	let some = width.is_some() || cuts.is_some() || antenna.is_some() || squelch.is_some() || mono.is_some() || !filters.is_empty();
	more.show(some);
	let open = Cell::new(false);
	more.on_click(move |_| {
		open.set(!open.get());
		more.set_label(&if open.get() { s::fewer_controls() } else { s::more_controls() });
		let (wide, high) = if open.get() { FULL_SIZE } else { SIZE };
		dialog.set_size(Size::new(wide, high));
		// Alt+L leaves focus where it was: hidden with its field, the window got no key at all.
		more.set_focus();
		show_more(open.get());
	});
	seek_down.show(state.can_seek());
	seek_up.show(state.can_seek());
	chat.show(state.chat.is_some());
	dialog.layout();

	// What was asked for last, and when: a held arrow steps from here, not from the receiver's
	// late answer.
	let target = Rc::new(Cell::new((state.hz, None::<Instant>)));
	let url = station.url.clone();
	let left = url.clone();
	// What the width box held when it was last filled: only what was changed there is sent.
	let width_filled = Rc::new(RefCell::new(width.map(|w| w.get_value()).unwrap_or_default()));
	let go = {
		let (a, target, url, modes) = (app.clone(), target.clone(), url.clone(), modes.clone());
		let filled = width_filled.clone();
		Rc::new(move |hz: u64, aloud: bool| {
			let chosen = mode.and_then(|m| m.get_selection()).and_then(|i| modes.get(i as usize).copied());
			let mut app = a.borrow_mut();
			if !receiver::tune(&url, hz, chosen.map(|m| m.id)) {
				return app.say(&s::receiver_gone());
			}
			target.set((hz, Some(Instant::now())));
			if let Some(mut now) = receiver::state(&url) {
				if now.mode != chosen {
					// Its widths are its own.
					now.changed_to(chosen);
					if let Some(width) = width {
						fill_widths(width, &now);
						filled.replace(width.get_value());
					}
				}
				now.hz = hz;
				frequency.change_value(&now.number(hz));
				if aloud {
					app.say_announced(&now.describe());
				}
			}
		})
	};
	let send = {
		let (a, url) = (app.clone(), url.clone());
		Rc::new(move |change: Change| {
			if !receiver::change(&url, change) {
				a.borrow_mut().say(&s::receiver_gone());
			}
		})
	};
	let seek: Rc<RefCell<Option<Seeking>>> = Rc::default();
	// Stops a search and says which. One for the best spot goes back to where it began.
	let halt: Rc<dyn Fn() -> Option<String>> = {
		let (g, seek) = (go.clone(), seek.clone());
		Rc::new(move || {
			let search = seek.borrow_mut().take()?.search;
			Some(match search {
				Search::Station(..) => s::seek_stopped(),
				Search::Spot { fine, _filter } => {
					drop(_filter);
					g(fine.from(), false);
					s::fine_stopped()
				}
			})
		})
	};
	if let Some([favorite, main, copy]) = add {
		let (a, st, t, stop) = (app.clone(), station.clone(), target.clone(), halt.clone());
		favorite.on_click(move |_| {
			stop();
			let mut app = a.borrow_mut();
			if let Some(tuned) = tuned(&mut app, &st, t.get().0) {
				app.add_favorite_to(&[], &tuned);
				app.refresh_dial();
			}
		});
		let (a, st, t, stop) = (app.clone(), station.clone(), target.clone(), halt.clone());
		main.on_click(move |_| {
			stop();
			let mut app = a.borrow_mut();
			if let Some(tuned) = tuned(&mut app, &st, t.get().0) {
				app.add_to_main_list(&tuned);
			}
		});
		let (a, st, t, stop) = (app.clone(), station.clone(), target.clone(), halt.clone());
		copy.on_click(move |_| {
			stop();
			let mut app = a.borrow_mut();
			if let Some(tuned) = tuned(&mut app, &st, t.get().0) {
				app.copy_text(&tuned.url);
			}
		});
	}
	for (button, up) in [(seek_down, false), (seek_up, true)] {
		let (a, seek, url, t, stop) = (app.clone(), seek.clone(), url.clone(), target.clone(), halt.clone());
		button.on_click(move |_| {
			if let Some(said) = stop() {
				return a.borrow_mut().say(&said);
			}
			let Some(now) = receiver::state(&url) else {
				return a.borrow_mut().say(&s::receiver_gone());
			};
			// Still on its way from the last step.
			let asked = if now.waiting { t.get().0 } else { now.hz };
			*seek.borrow_mut() = Some(Seeking { search: Search::Station(Seek::new(up), up), loudest: i32::MIN, asked, since: Instant::now(), there: false });
			a.borrow_mut().say(&s::seeking());
		});
	}
	// The width in the box, when it differs from the receiver's.
	let set_width = {
		let (a, url, send, filled) = (app.clone(), url.clone(), send.clone(), width_filled.clone());
		// False when it had not been changed.
		Rc::new(move |box_: ComboBox, aloud: bool| {
			let (Some(now), text) = (receiver::state(&url), box_.get_value()) else {
				return false;
			};
			if *filled.borrow() == text {
				return false;
			}
			let automatic = text.trim().is_empty() || text.trim() == s::automatic();
			let wanted = if automatic { None } else { now.parse_width(&text) };
			if !automatic && wanted.is_none() {
				a.borrow_mut().say(&s::filter_width_range());
				return true;
			}
			filled.replace(text);
			if wanted != now.chosen_width() {
				send(Change::Width(wanted));
				if !aloud {
					return true;
				}
				let said = wanted.map_or_else(s::automatic, |w| format!("{} kHz", width_label(w)));
				a.borrow_mut().say_announced(&s::filter_width_said().replace("{width}", &said));
			}
			true
		})
	};
	// The ends of the filter as last shown: only what was typed there is sent.
	let cuts_shown = Rc::new(Cell::new(state.edges()));
	let set_cuts = {
		let (a, url, send, seen) = (app.clone(), url.clone(), send.clone(), cuts_shown.clone());
		Rc::new(move || {
			let (Some((low, high)), Some(now)) = (cuts, receiver::state(&url)) else {
				return false;
			};
			let (low, high) = (low.get_value(), high.get_value());
			if seen.get().is_some_and(|(l, h)| low.trim() == l.to_string() && high.trim() == h.to_string()) {
				return false;
			}
			let Some((low, high)) = now.parse_edges(&low, &high) else {
				a.borrow_mut().say(&s::cut_range());
				return true;
			};
			seen.set(Some((low, high)));
			send(Change::Edges(low, high));
			a.borrow_mut().say_announced(&s::filter_cut_said().replace("{low}", &low.to_string()).replace("{high}", &high.to_string()));
			true
		})
	};
	// Where others hear it, reading through the list must not change it: Tune does.
	if let Some(width) = width.filter(|_| !shared) {
		let set = set_width.clone();
		width.on_selection_changed(move |_| {
			set(width, false);
		});
	}
	if let Some(squelch) = squelch {
		let send = send.clone();
		squelch.on_selection_changed(move |_| {
			let at = squelch.get_selection().unwrap_or(0) as usize;
			send(Change::Squelch(at.checked_sub(1).and_then(|i| squelch_levels().nth(i))));
		});
	}
	if let Some((decoder, _)) = decoder {
		let (send, t) = (send.clone(), target.clone());
		decoder.on_selection_changed(move |_| {
			let at = decoder.get_selection().unwrap_or(0) as usize;
			send(Change::Decoder(at.checked_sub(1).and_then(|i| decoders.get(i).copied())));
			t.set((t.get().0, Some(Instant::now())));
		});
	}
	let programmes_shown: Rc<RefCell<Vec<String>>> = Rc::default();
	if let Some((_, programmes)) = programmes {
		let send = send.clone();
		programmes.on_selection_changed(move |_| {
			if let Some(at) = chosen(programmes) {
				send(Change::Programme(at));
			}
		});
	}
	let filters_set = Rc::new(Cell::new(None::<Instant>));
	for (at, filter) in filters.iter().copied().enumerate() {
		let (send, set) = (send.clone(), filters_set.clone());
		filter.on_toggled(move |_| {
			set.set(Some(Instant::now()));
			send(Change::Filter(at, filter.get_value()));
		});
	}
	// What the receiver had when the lists last followed it.
	let band_on = Rc::new(Cell::new(state.band));
	let antenna_on = Rc::new(Cell::new(state.antenna));
	let mono_set = Rc::new(Cell::new(None::<Instant>));
	if let Some(mono) = mono {
		let (send, at) = (send.clone(), mono_set.clone());
		mono.on_toggled(move |_| {
			at.set(Some(Instant::now()));
			send(Change::Mono(mono.get_value()));
		});
	}
	let (g, a, u, stop, t) = (go.clone(), app.clone(), url.clone(), seek.clone(), target.clone());
	let (on_band, on_antenna, send) = (band_on.clone(), antenna_on.clone(), send.clone());
	// Applies what was changed here. With nothing changed, it looks for the best spot.
	tune.on_click(move |_| {
		let running = stop.borrow_mut().take().map(|r| r.search);
		// Back to where the search began, unless another frequency was typed meanwhile.
		if let Some(Search::Spot { fine, .. }) = &running
			&& receiver::state(&u).is_some_and(|now| now.number(t.get().0) == frequency.get_value())
		{
			g(fine.from(), false);
		}
		let mut acted = false;
		if let Some((_, bands)) = bands
			&& let Some(at) = chosen(bands).filter(|at| Some(*at) != on_band.get())
		{
			on_band.set(Some(at));
			send(Change::Band(at));
			return a.borrow_mut().say(&s::changing_band());
		}
		if let Some(antenna) = antenna
			&& let Some(at) = chosen(antenna).filter(|at| Some(*at) != on_antenna.get())
		{
			on_antenna.set(Some(at));
			send(Change::Antenna(at));
			acted = true;
			if antenna.has_focus() {
				return;
			}
		}
		if let Some((_, tone)) = decoder
			&& receiver::state(&u).is_some_and(|now| tone.get_value().trim() != now.tone.to_string())
		{
			match tone.get_value().trim().parse::<u32>().ok().filter(|hz| TONES.contains(hz)) {
				Some(hz) => {
					send(Change::Tone(hz));
					acted = true;
				}
				None => {
					let range = format!("{} - {}", TONES.start(), TONES.end());
					return a.borrow_mut().say(&s::decoder_tone_range().replace("{range}", &range));
				}
			}
		}
		if let Some(width) = width
			&& width.has_focus()
			&& set_width(width, true)
		{
			return;
		}
		if cuts.is_some_and(|(low, high)| low.has_focus() || high.has_focus()) && set_cuts() {
			return;
		}
		// Enter in the tone field leaves the frequency alone.
		if decoder.is_some_and(|(_, tone)| tone.has_focus()) {
			return;
		}
		let Some(mut now) = receiver::state(&u) else {
			return a.borrow_mut().say(&s::receiver_gone());
		};
		match now.parse(&frequency.get_value()) {
			Some(hz) => {
				if hz != t.get().0 {
					g(hz, true);
					acted = true;
				}
				acted |= width.is_some_and(|width| set_width(width, true));
				acted |= set_cuts();
				if acted {
					return;
				}
				match running {
					Some(Search::Station(..)) => return a.borrow_mut().say(&s::seek_stopped()),
					Some(Search::Spot { .. }) => return a.borrow_mut().say(&s::fine_stopped()),
					None => {}
				}
				now.hz = hz;
				let Some(fine) = Fine::new(&now) else {
					return a.borrow_mut().say_announced(&now.describe());
				};
				a.borrow_mut().say(&s::fine_tuning());
				*stop.borrow_mut() = Some(Seeking {
					search: Search::Spot { fine, _filter: Narrowed::new(&u) },
					loudest: i32::MIN,
					asked: hz,
					since: Instant::now(),
					there: false,
				});
			}
			None => {
				let why = match now.other_band(&frequency.get_value()) {
					Some(band) => s::frequency_in_band().replace("{band}", &band.name),
					None => s::frequency_range().replace("{range}", &now.range()),
				};
				a.borrow_mut().say(&why);
			}
		}
	});
	let (g, t, u, stop) = (go.clone(), target.clone(), url.clone(), halt.clone());
	frequency.bind_internal(EventType::KEY_DOWN, move |e: Event| {
		let plain = !(e.control_down() || e.alt_down() || e.shift_down());
		let up = match e.get_key_code() {
			Some(WXK_UP) if plain => true,
			Some(WXK_DOWN) if plain => false,
			_ => return e.skip(true),
		};
		e.skip(false);
		stop();
		if let Some(now) = receiver::state(&u) {
			let steps = step.get_selection().and_then(|i| now.steps().get((i as usize).checked_sub(1)?).copied());
			g(now.step(t.get().0, steps, up), true);
		}
	});
	if let Some(mode) = mode {
		let (g, t, stop) = (go.clone(), target.clone(), halt.clone());
		mode.on_selection_changed(move |_| {
			stop();
			g(t.get().0, true);
		});
	}

	if let Some(directory) = directory {
		let (a, g, u, stop) = (app.clone(), go.clone(), url.clone(), halt.clone());
		let modes = modes.clone();
		directory.on_click(move |_| {
			stop();
			let Some(now) = receiver::state(&u) else {
				return a.borrow_mut().say(&s::receiver_gone());
			};
			if let Some((hz, wanted)) = crate::dialogs::frequencies::show(&a, &dialog, now.low_hz..=now.high_hz) {
				if let Some(mode) = mode {
					select(mode, modes.iter().position(|m| m.id == wanted));
				}
				crate::speech::focus_returning();
				g(hz, true);
			}
		});
	}

	{
		let (a, stop) = (app.clone(), halt.clone());
		chat.on_click(move |_| {
			stop();
			crate::dialogs::chat::show(&a, &dialog, &station);
		});
	}

	let timer = Timer::new(&dialog);
	let (a, running) = (app.clone(), seek.clone());
	let (mut shown, mut read, mut refused) = (String::new(), String::new(), false);
	let (mut band_seen, mut antenna_seen, mut width_seen) = (state.band, state.antenna, state.width);
	let mut seeks = state.can_seek();
	let mut chats = state.chat.is_some();
	timer.on_tick(move |_| {
		let now = receiver::state(&url);
		let text = status(now.as_ref());
		if text != shown {
			show_text(details, &text);
			shown = text;
		}
		let Some(now) = now else {
			return;
		};
		let label = frequency_label(&now);
		if label != named {
			name.set_label(&label);
			named = label;
		}
		if let Some((name, bands)) = bands {
			let label = band_label(&now);
			if label != band_named {
				name.set_label(&label);
				band_named = label;
			}
			if now.band != band_seen {
				band_seen = now.band;
				band_on.set(now.band);
				select(bands, now.band);
			}
		}
		if let Some((name, programmes)) = programmes
			&& *programmes_shown.borrow() != now.programmes
		{
			programmes.clear();
			for p in &now.programmes {
				programmes.append(p);
			}
			name.show(!now.programmes.is_empty());
			programmes.show(!now.programmes.is_empty());
			dialog.layout();
			programmes_shown.replace(now.programmes.clone());
			select(programmes, now.programme);
		}
		if now.can_seek() != seeks {
			seeks = now.can_seek();
			seek_down.show(seeks);
			seek_up.show(seeks);
			dialog.layout();
		}
		// It connects a moment after the sound. Then it stays: hiding a focused button loses the focus.
		if now.chat.is_some() && !chats {
			chats = true;
			chat.show(true);
			dialog.layout();
		}
		if let Some(antenna) = antenna
			&& now.antenna != antenna_seen
		{
			antenna_seen = now.antenna;
			antenna_on.set(now.antenna);
			select(antenna, now.antenna);
		}
		if let Some(width) = width
			&& shared
			&& now.width != width_seen
			&& !width.has_focus()
		{
			width_seen = now.width;
			fill_widths(width, &now);
			width_filled.replace(width.get_value());
		}
		// Another width or mode moves them. What is being typed stays.
		if let Some((low, high)) = cuts
			&& let Some(edges) = now.edges()
			&& cuts_shown.get() != Some(edges)
			&& !low.has_focus() && !high.has_focus()
			&& target.get().1.is_none_or(|t| t.elapsed() > SETTLES)
		{
			cuts_shown.set(Some(edges));
			low.change_value(&edges.0.to_string());
			high.change_value(&edges.1.to_string());
		}
		if filters_set.get().is_none_or(|t| t.elapsed() > SETTLES) {
			for (filter, (_, on)) in filters.iter().zip(&now.filters) {
				if filter.get_value() != *on {
					filter.set_value(*on);
				}
			}
		}
		if let Some(decoded) = decoded
			&& now.text != read
		{
			show_text(decoded, &now.text);
			read.clone_from(&now.text);
		}
		if let (Some(mono), Some(on)) = (mono, now.mono)
			&& mono.get_value() != on
			&& mono_set.get().is_none_or(|t| t.elapsed() > SETTLES)
		{
			mono.set_value(on);
		}
		let (hz, asked) = target.get();
		let settled = !now.waiting && (now.refused || asked.is_none_or(|t| t.elapsed() > SETTLES));
		// A decoder picks the sideband it runs on, and a mode it does not run on ends it.
		if let Some(mode) = mode
			&& settled
			&& let Some(at) = modes.iter().position(|m| Some(*m) == now.mode)
			&& mode.get_selection() != Some(at as u32)
		{
			mode.set_selection(at as u32);
			if let Some(width) = width {
				fill_widths(width, &now);
				width_filled.replace(width.get_value());
			}
		}
		if let Some((decoder, _)) = decoder
			&& settled
		{
			let at = now.decoder.and_then(|d| now.decoders.iter().position(|o| *o == d)).map_or(0, |i| i as u32 + 1);
			if decoder.get_selection() != Some(at) {
				decoder.set_selection(at);
			}
		}
		if now.hz != hz && settled {
			// Another listener tuned it, or it did not go where asked. A number being typed stays.
			target.set((now.hz, None));
			if !frequency.has_focus() || frequency.get_value() == now.number(hz) {
				frequency.change_value(&now.number(now.hz));
			}
			if !now.refused || refused {
				a.borrow_mut().say(&s::receiver_moved().replace("{frequency}", &now.describe()));
			}
		}
		if now.refused && !refused {
			// The lists show what was refused: back to what it is on, so Tune can ask again.
			band_on.set(now.band);
			if let Some((_, bands)) = bands {
				select(bands, now.band);
			}
			antenna_on.set(now.antenna);
			if let Some(antenna) = antenna {
				select(antenna, now.antenna);
			}
			a.borrow_mut().say(&format!("{}, {}", s::receiver_refused(), now.describe()));
		}
		refused = now.refused;
		let mut seeking = running.borrow_mut();
		let Some(Seeking { search, loudest, asked, since, there }) = seeking.as_mut() else {
			return;
		};
		if now.refused || !now.can_seek() || since.elapsed() > SETTLES * 2 {
			drop(seeking);
			if let Some(said) = halt() {
				a.borrow_mut().say(&said);
			}
			return;
		}
		// Now one tick more, now one less: a steady beat is what robots keep.
		let odd = SystemTime::now().duration_since(UNIX_EPOCH).is_ok_and(|t| t.subsec_micros() % 2 == 1);
		let listens = if odd { SEEK_LISTENS + Duration::from_millis(500) } else { SEEK_LISTENS };
		// Its first answer from there still has the signal of the frequency before.
		if now.waiting || now.hz != *asked || !std::mem::replace(there, true) {
			return;
		}
		let signal = now.signal.unwrap_or(i32::MIN / 2);
		let (next, up) = match search {
			Search::Station(..) if since.elapsed() < listens => return,
			Search::Station(search, up) => (search.next(&now), Some(*up)),
			Search::Spot { fine, .. } => {
				*loudest = signal.max(*loudest);
				if since.elapsed() < if fine.speech { SPEECH_LISTENS } else { listens } {
					return;
				}
				let signal = if fine.speech { *loudest } else { signal };
				*loudest = i32::MIN;
				(fine.next(signal, now.is_fm() && (now.stereo == Some(true) || now.pi.is_some())), None)
			}
		};
		let (hz, end) = match next {
			Sought::Try(hz) => (hz, None),
			Sought::Found(hz) => (hz, Some(true)),
			Sought::Nothing(hz) => (hz, Some(false)),
		};
		(*asked, *since, *there) = (hz, Instant::now(), false);
		let ended = up.is_some_and(|up| now.step(now.hz, None, up) == now.hz);
		if end.is_some() {
			*seeking = None;
		}
		drop(seeking);
		if let (None, Some(found)) = (up, end) {
			go(hz, false);
			let mut spot = now;
			spot.hz = hz;
			let said = if found { s::fine_found() } else { s::fine_stays() };
			return a.borrow_mut().say_announced(&said.replace("{frequency}", &spot.describe()));
		}
		// On the station already it is not tuned again, only said.
		if hz != now.hz || end == Some(true) {
			go(hz, end == Some(true));
		}
		if end == Some(false) {
			a.borrow_mut().say(&if ended { s::seek_end() } else { s::seek_nothing() });
		}
	});
	timer.start(REFRESH_MS, false);
	frequency.set_focus();
	app.borrow_mut().tuning = true;
	let token = WindowToken::new();
	let next = crate::dialogs::run(app, dialog, Action::TuneReceiver, frequency, &token);
	timer.stop();
	// The window is gone: `halt` would write in it.
	if let Some(Search::Spot { fine, _filter }) = seek.borrow_mut().take().map(|r| r.search) {
		drop(_filter);
		receiver::tune(&left, fine.from(), None);
	}
	app.borrow_mut().tuning = false;
	next
}

/// The receiver on the frequency it is on, or was just sent to (`asked`), as its own station.
fn tuned(app: &mut App, station: &Station, asked: u64) -> Option<Station> {
	let saved = receiver::state(&station.url).and_then(|mut state| {
		if state.waiting {
			state.hz = asked;
		}
		state.link().map(|link| state.saved(station, link))
	});
	if saved.is_none() {
		app.say(&s::receiver_gone());
	}
	saved
}
