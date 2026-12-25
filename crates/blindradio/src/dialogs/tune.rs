//! Tune Receiver: the frequency and mode of the web receiver that is playing.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use blindradio_core::receiver::{self, Change, Kind, SQUELCH, State, TONES};
use blindradio_core::station::Station;
use wxdragon::prelude::*;

use crate::action::Action;
use crate::app::App;
use crate::bridge::WindowToken;
use crate::strings as s;

const REFRESH_MS: i32 = 500;
/// A receiver still reports the old frequency this long after a step: do not go back to it.
const SETTLES: Duration = Duration::from_millis(2500);

fn step_label(hz: u64) -> String {
	format!("{} kHz", hz as f64 / 1000.0)
}

/// The name of the frequency box: its unit, and who else hears a change.
fn frequency_label(state: &State) -> String {
	match (state.kind, state.others) {
		(Kind::FmDx, Some(n)) => s::frequency_shared_by().replace("{count}", &n.to_string()),
		(Kind::FmDx, None) => s::frequency_shared(),
		_ => s::frequency_in(),
	}
	.replace("{unit}", state.unit())
}

fn status(state: Option<&State>) -> String {
	let Some(state) = state else {
		return s::receiver_gone();
	};
	[
		Some(format!("{}: {}", s::frequency(), state.describe())),
		state.station.as_ref().map(|n| format!("{}: {n}", s::receiver_station())),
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
	width.change_value(&state.width.map_or(automatic, width_label));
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
		app.borrow_mut().say(&why);
		return None;
	}
	let frame = app.borrow().win.frame;
	let dialog = Dialog::builder(&frame, &format!("{} - {}", s::tune_title(), station.name)).build();
	let sizer = BoxSizer::builder(Orientation::Vertical).build();
	let label = |text: &str| {
		let label = StaticText::builder(&dialog).with_label(text).build();
		sizer.add(&label, 0, SizerFlag::Left | SizerFlag::Right | SizerFlag::Top, 5);
		label
	};
	// Each label is created just before the control it names. FM-DX is one radio for everybody on
	// it, and the label is what a screen reader says before anything can be changed.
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
	let modes = state.kind.modes();
	let mode = (!modes.is_empty()).then(|| {
		label(&s::receiver_mode());
		let mode = Choice::builder(&dialog).build();
		for m in modes {
			mode.append(m.label);
		}
		if let Some(i) = modes.iter().position(|m| Some(m) == state.mode) {
			mode.set_selection(i as u32);
		}
		sizer.add(&mode, 0, SizerFlag::Expand | SizerFlag::All, 5);
		mode
	});
	let choice = |name: &str, items: &[String], at: usize| {
		label(name);
		let choice = Choice::builder(&dialog).build();
		for item in items {
			choice.append(item);
		}
		choice.set_selection(at as u32);
		sizer.add(&choice, 0, SizerFlag::Expand | SizerFlag::All, 5);
		choice
	};
	let width = (!state.widths().is_empty()).then(|| {
		label(&s::filter_width());
		let width = ComboBox::builder(&dialog).build();
		fill_widths(width, &state);
		sizer.add(&width, 0, SizerFlag::Expand | SizerFlag::All, 5);
		width
	});
	let squelch = (state.kind == Kind::OpenWebRx).then(|| {
		let items: Vec<String> = std::iter::once(s::off()).chain(squelch_levels().map(|l| format!("{l} dBm"))).collect();
		let at = squelch_levels().position(|l| Some(l) == state.squelch).map_or(0, |i| i + 1);
		choice(&s::squelch(), &items, at)
	});
	let decoders = state.decoders.clone();
	let decoder = (!decoders.is_empty()).then(|| {
		let items: Vec<String> = std::iter::once(s::off()).chain(decoders.iter().map(|d| d.label.to_owned())).collect();
		let at = decoders.iter().position(|d| Some(*d) == state.decoder).map_or(0, |i| i + 1);
		let decoder = choice(&s::text_decoder(), &items, at);
		label(&s::decoder_tone());
		let tone = TextCtrl::builder(&dialog).with_value(&state.tone.to_string()).build();
		sizer.add(&tone, 0, SizerFlag::Expand | SizerFlag::All, 5);
		(decoder, tone)
	});
	let mono = state.mono.map(|on| {
		let mono = CheckBox::builder(&dialog).with_label(&s::force_mono()).build();
		mono.set_value(on);
		sizer.add(&mono, 0, SizerFlag::All, 5);
		mono
	});
	let tune = Button::builder(&dialog).with_label(&s::tune_button()).build();
	tune.set_default();
	sizer.add(&tune, 0, SizerFlag::All, 5);
	label(&s::receiver_status());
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
		decoded
	});
	let buttons = BoxSizer::builder(Orientation::Horizontal).build();
	if state.link().is_some() {
		let add = Button::builder(&dialog).with_label(&s::add_tuned()).build();
		buttons.add(&add, 0, SizerFlag::All, 5);
		let (a, st) = (app.clone(), station.clone());
		add.on_click(move |_| add_tuned(&mut a.borrow_mut(), &st));
	}
	let close = Button::builder(&dialog)
		.with_id(ID_CANCEL)
		.with_label(&s::close())
		.build();
	buttons.add(&close, 0, SizerFlag::All, 5);
	sizer.add_sizer(&buttons, 0, SizerFlag::All, 0);
	dialog.set_sizer(sizer, true);
	dialog.set_size(Size::new(480, if decoder.is_some() { 680 } else { 480 }));

	// What was asked for last, and when: a held arrow steps from here, not from the receiver's
	// late answer.
	let target = Rc::new(Cell::new((state.hz, None::<Instant>)));
	let url = station.url.clone();
	let go = {
		let (a, target, url) = (app.clone(), target.clone(), url.clone());
		Rc::new(move |hz: u64| {
			let chosen = mode.and_then(|m| m.get_selection()).and_then(|i| modes.get(i as usize));
			let mut app = a.borrow_mut();
			if !receiver::tune(&url, hz, chosen.map(|m| m.id)) {
				return app.say(&s::receiver_gone());
			}
			target.set((hz, Some(Instant::now())));
			if let Some(mut now) = receiver::state(&url) {
				if now.mode != chosen {
					// Its widths are its own.
					(now.mode, now.width) = (chosen, None);
					if let Some(width) = width {
						fill_widths(width, &now);
					}
				}
				now.hz = hz;
				frequency.change_value(&now.number(hz));
				app.say_announced(&now.describe());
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
	// The width in the box, when it differs from the receiver's.
	let set_width = {
		let (a, url, send) = (app.clone(), url.clone(), send.clone());
		Rc::new(move |box_: ComboBox, aloud: bool| {
			let (Some(now), text) = (receiver::state(&url), box_.get_value()) else {
				return;
			};
			let automatic = text.trim().is_empty() || text.trim() == s::automatic();
			let wanted = if automatic { None } else { now.parse_width(&text) };
			if !automatic && wanted.is_none() {
				return a.borrow_mut().say(&s::filter_width_range());
			}
			if wanted != now.width {
				send(Change::Width(wanted));
				if !aloud {
					return;
				}
				let said = wanted.map_or_else(s::automatic, |w| format!("{} kHz", width_label(w)));
				a.borrow_mut().say_announced(&s::filter_width_said().replace("{width}", &said));
			}
		})
	};
	if let Some(width) = width {
		let set = set_width.clone();
		width.on_selection_changed(move |_| set(width, false));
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
	let mono_set = Rc::new(Cell::new(None::<Instant>));
	if let Some(mono) = mono {
		let (send, at) = (send.clone(), mono_set.clone());
		mono.on_toggled(move |_| {
			at.set(Some(Instant::now()));
			send(Change::Mono(mono.get_value()));
		});
	}
	let (g, a, u) = (go.clone(), app.clone(), url.clone());
	tune.on_click(move |_| {
		if let Some((_, tone)) = decoder
			&& receiver::state(&u).is_some_and(|now| tone.get_value().trim() != now.tone.to_string())
		{
			match tone.get_value().trim().parse::<u32>().ok().filter(|hz| TONES.contains(hz)) {
				Some(hz) => send(Change::Tone(hz)),
				None => {
					let range = format!("{} - {}", TONES.start(), TONES.end());
					return a.borrow_mut().say(&s::decoder_tone_range().replace("{range}", &range));
				}
			}
		}
		if let Some(width) = width
			&& width.has_focus()
		{
			return set_width(width, true);
		}
		// Enter in the tone field leaves the frequency alone.
		if decoder.is_some_and(|(_, tone)| tone.has_focus()) {
			return;
		}
		let Some(now) = receiver::state(&u) else {
			return a.borrow_mut().say(&s::receiver_gone());
		};
		match now.parse(&frequency.get_value()) {
			Some(hz) => {
				g(hz);
				if let Some(width) = width {
					set_width(width, true);
				}
			}
			None => {
				a.borrow_mut().say(&s::frequency_range().replace("{range}", &now.range()));
			}
		}
	});
	let (g, t, u) = (go.clone(), target.clone(), url.clone());
	frequency.bind_internal(EventType::KEY_DOWN, move |e: Event| {
		let plain = !(e.control_down() || e.alt_down() || e.shift_down());
		let up = match e.get_key_code() {
			Some(WXK_UP) if plain => true,
			Some(WXK_DOWN) if plain => false,
			_ => return e.skip(true),
		};
		e.skip(false);
		if let Some(now) = receiver::state(&u) {
			let steps = step.get_selection().and_then(|i| now.steps().get((i as usize).checked_sub(1)?).copied());
			g(now.step(t.get().0, steps, up));
		}
	});
	if let Some(mode) = mode {
		let (g, t) = (go, target.clone());
		mode.on_selection_changed(move |_| g(t.get().0));
	}

	let timer = Timer::new(&dialog);
	let a = app.clone();
	let (mut shown, mut read, mut refused) = (String::new(), String::new(), false);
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
			&& let Some(at) = modes.iter().position(|m| Some(m) == now.mode)
			&& mode.get_selection() != Some(at as u32)
		{
			mode.set_selection(at as u32);
			if let Some(width) = width {
				fill_widths(width, &now);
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
			a.borrow_mut().say(&format!("{}, {}", s::receiver_refused(), now.describe()));
		}
		refused = now.refused;
	});
	timer.start(REFRESH_MS, false);
	frequency.set_focus();
	app.borrow_mut().tuning = true;
	let token = WindowToken::new();
	let next = crate::dialogs::run(app, dialog, Action::TuneReceiver, frequency, &token);
	timer.stop();
	app.borrow_mut().tuning = false;
	next
}

/// The receiver on the frequency it is on now, as its own station.
fn add_tuned(app: &mut App, station: &Station) {
	let Some((state, url)) = receiver::state(&station.url).and_then(|r| r.link().map(|l| (r, l))) else {
		return app.say(&s::receiver_gone());
	};
	let tuned = state.saved(station, url);
	if app.library.is_favorite_station(&tuned) {
		return app.say(&format!("{}{}{}", tuned.name, s::is_already_in(), s::favorites_list()));
	}
	app.library.toggle_favorite(&tuned);
	app.save_library();
	app.say(&s::added_to_favorites());
}
