//! Tune Receiver: the frequency and mode of the web receiver that is playing.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use blindradio_core::receiver::{self, Kind, State};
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

fn status(state: Option<&State>) -> String {
	let Some(state) = state else {
		return s::receiver_gone();
	};
	[
		Some(format!("{}: {}", s::frequency(), state.describe())),
		state.station.as_ref().map(|n| format!("{}: {n}", s::receiver_station())),
		state.signal_label().map(|l| format!("{}: {l}", s::signal())),
		Some(format!("{}: {} - {} {}", s::receiver_range(), state.number(state.low_hz), state.number(state.high_hz), state.unit())),
	]
	.into_iter()
	.flatten()
	.collect::<Vec<_>>()
	.join("\n")
}

pub fn show(app: &Rc<RefCell<App>>) -> Option<Action> {
	let station = app.borrow().tuner.playing().cloned();
	let Some((station, state)) = station.and_then(|st| receiver::state(&st.url).map(|r| (st, r))) else {
		app.borrow_mut().say(&s::no_receiver());
		return None;
	};
	if !state.tunable {
		// The frequency is unknown until the receiver has answered.
		let why = if state.hz == 0 { s::receiver_connecting() } else { s::receiver_locked() };
		app.borrow_mut().say(&why);
		return None;
	}
	let frame = app.borrow().win.frame;
	let dialog = Dialog::builder(&frame, &format!("{} - {}", s::tune_title(), station.name)).build();
	let sizer = BoxSizer::builder(Orientation::Vertical).build();
	let label = |text: &str| {
		let label = StaticText::builder(&dialog).with_label(text).build();
		sizer.add(&label, 0, SizerFlag::Left | SizerFlag::Right | SizerFlag::Top, 5);
	};
	// Each label is created just before the control it names. FM-DX is one radio for everybody on
	// it, and the label is what a screen reader says before anything can be changed.
	label(&(if state.kind == Kind::FmDx { s::frequency_shared() } else { s::frequency_in() })
		.replace("{unit}", state.unit()));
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
	let tune = Button::builder(&dialog).with_label(&s::tune_button()).build();
	tune.set_default();
	sizer.add(&tune, 0, SizerFlag::All, 5);
	label(&s::receiver_status());
	let details = TextCtrl::builder(&dialog)
		.with_style(TextCtrlStyle::MultiLine | TextCtrlStyle::ReadOnly)
		.with_value(&status(Some(&state)))
		.build();
	sizer.add(&details, 1, SizerFlag::Expand | SizerFlag::All, 5);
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
	dialog.set_size(Size::new(480, 420));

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
				(now.hz, now.mode) = (hz, chosen);
				frequency.change_value(&now.number(hz));
				app.say_announced(&now.describe());
			}
		})
	};
	let (g, a, u) = (go.clone(), app.clone(), url.clone());
	tune.on_click(move |_| {
		let Some(now) = receiver::state(&u) else {
			return a.borrow_mut().say(&s::receiver_gone());
		};
		match now.parse(&frequency.get_value()) {
			Some(hz) => g(hz),
			None => {
				let range = format!("{} - {} {}", now.number(now.low_hz), now.number(now.high_hz), now.unit());
				a.borrow_mut().say(&s::frequency_range().replace("{range}", &range));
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
	let (mut shown, mut refused) = (String::new(), false);
	timer.on_tick(move |_| {
		let now = receiver::state(&url);
		let text = status(now.as_ref());
		if text != shown {
			let at = details.get_insertion_point();
			details.change_value(&text);
			details.set_insertion_point(at);
			shown = text;
		}
		let Some(now) = now else {
			return;
		};
		let (hz, asked) = target.get();
		if now.hz != hz && asked.is_none_or(|t| t.elapsed() > SETTLES) {
			// Another listener tuned it. A number being typed stays.
			target.set((now.hz, None));
			if !frequency.has_focus() {
				frequency.change_value(&now.number(now.hz));
			}
		}
		if now.refused && !refused {
			a.borrow_mut().say(&s::receiver_refused());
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
