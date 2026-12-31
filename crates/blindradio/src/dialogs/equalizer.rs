//! Equalizer (Ctrl+E): presets, ten bands and preamp, heard and saved at once.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use blindradio_core::eq;
use blindradio_core::settings::{EqPreset, EqSettings, SavedEqPreset, Settings, StationEq};
use wxdragon::event::{Event, EventType, WxEvtHandler};
use wxdragon::prelude::*;

use crate::action::Action;
use crate::app::App;
use crate::bridge::WindowToken;
use crate::strings as s;

/// Every built-in preset the choice offers, in this order. The user's
/// saved presets follow them in the list.
pub const PRESETS: [EqPreset; 26] = [
	EqPreset::Techno,
	EqPreset::SoftRock,
	EqPreset::Soft,
	EqPreset::Ska,
	EqPreset::Rock,
	EqPreset::Reggae,
	EqPreset::Pop,
	EqPreset::Party,
	EqPreset::Loudness,
	EqPreset::Live,
	EqPreset::LargeHall,
	EqPreset::LaptopSpeakers,
	EqPreset::FullTreble,
	EqPreset::FullBassTreble,
	EqPreset::FullBass,
	EqPreset::Dance,
	EqPreset::Club,
	EqPreset::Classical,
	EqPreset::Flat,
	EqPreset::BassBoost,
	EqPreset::TrebleBoost,
	EqPreset::BassAndTreble,
	EqPreset::Voice,
	EqPreset::Warm,
	EqPreset::Clarity,
	EqPreset::Custom,
];

/// A band moved by hand makes the preset Custom; the value is clamped.
/// The hand-tuned set is also written to the Custom store, so it
/// survives a trip through a named preset and back.
/// A hand move never enables the equalizer (Brandon's rule): the
/// Enabled box is the user's switch alone, same as choosing a preset.
pub fn set_band(settings: &mut EqSettings, band: usize, db: i32) {
	let db = db.clamp(-i32::from(eq::MAX_DB), i32::from(eq::MAX_DB)) as i8;
	let Some(value) = settings.bands.get_mut(band) else { return };
	*value = db;
	settings.preset = EqPreset::Custom;
	settings.saved_name = None;
	settings.custom_bands = settings.bands;
	settings.custom_preamp_db = settings.preamp_db;
	settings.custom_preamp_enabled = settings.preamp_enabled;
}

/// The preamp slider changes the value only: Enable Preamp and
/// Enabled stay exactly as the user left them (Brandon's rule).
pub fn set_preamp(settings: &mut EqSettings, db: i32) {
	settings.preamp_db = db.clamp(-i32::from(eq::MAX_PREAMP_DB), i32::from(eq::MAX_PREAMP_DB)) as i8;
	settings.custom_preamp_db = settings.preamp_db;
	settings.custom_preamp_enabled = settings.preamp_enabled;
	settings.custom_bands = settings.bands;
	settings.preset = EqPreset::Custom;
	settings.saved_name = None;
}

/// A preset moves the bands with it; Custom restores its own stored
/// bands (the shipped bug: coming back to Custom kept whichever named
/// preset had overwritten the fields last, so the hand-tuned set was
/// gone). Choosing a preset never touches Enabled (Brandon's rule):
/// arrowing through presets to compare them must not switch the
/// equalizer on — the Enabled box is the user's switch alone.
pub fn apply_preset(settings: &mut EqSettings, preset: EqPreset) {
	settings.preset = preset;
	settings.saved_name = None;
	if preset == EqPreset::Custom {
		settings.bands = settings.custom_bands;
		settings.preamp_db = settings.custom_preamp_db;
		settings.preamp_enabled = settings.custom_preamp_enabled;
	} else if let Some(bands) = preset.bands() {
		settings.bands = bands;
		settings.preamp_db = preset.preamp_db();
	}
}

/// A saved preset applies like a built-in one and becomes the Custom
/// store too, so it is still there if the user then moves a band.
pub fn apply_saved(settings: &mut EqSettings, saved: &SavedEqPreset) {
	settings.bands = saved.bands;
	settings.custom_bands = saved.bands;
	settings.preamp_db = saved.preamp_db;
	settings.custom_preamp_db = saved.preamp_db;
	settings.preamp_enabled = saved.preamp_enabled;
	settings.custom_preamp_enabled = saved.preamp_enabled;
	settings.preset = EqPreset::Custom;
	settings.saved_name = Some(saved.name.clone());
}

/// Save the current bands under `name`, replacing a preset of the same
/// name. Returns false for an empty name.
pub fn save_preset(settings: &mut EqSettings, name: &str) -> bool {
	let name = name.trim();
	if name.is_empty() {
		return false;
	}
	let entry = SavedEqPreset {
		name: name.to_string(),
		bands: settings.bands,
		preamp_db: settings.preamp_db,
		preamp_enabled: settings.preamp_enabled,
		bass: 0,
		mid: 0,
		treble: 0,
	};
	if let Some(at) = settings.saved.iter().position(|p| p.name == name) {
		settings.saved[at] = entry;
	} else {
		settings.saved.push(entry);
	}
	settings.saved_name = Some(name.to_string());
	true
}

/// Remove the saved preset `name`; true when one was there.
pub fn delete_saved(settings: &mut EqSettings, name: &str) -> bool {
	let before = settings.saved.len();
	settings.saved.retain(|p| p.name != name);
	if settings.saved_name.as_deref() == Some(name) {
		settings.saved_name = None;
	}
	settings.saved.len() != before
}

/// Where the current settings sit in the choice list: the built-ins
/// first, then the saved presets in saved order.
pub fn selection_index(settings: &EqSettings) -> usize {
	if let Some(name) = &settings.saved_name
		&& let Some(at) = settings.saved.iter().position(|p| &p.name == name)
	{
		return PRESETS.len() + at;
	}
	PRESETS
		.iter()
		.position(|p| *p == settings.preset)
		.unwrap_or(0)
}

/// Every row of a preset choice: the built-ins, then the saved presets.
pub fn preset_labels(settings: &EqSettings) -> Vec<&str> {
	PRESETS
		.iter()
		.map(|p| p.label())
		.chain(settings.saved.iter().map(|p| p.name.as_str()))
		.collect()
}

/// Fill the preset choice, with the selection on whatever the settings
/// say is in use.
fn fill_presets(preset: &Choice, settings: &EqSettings) {
	preset.clear();
	for label in preset_labels(settings) {
		preset.append(label);
	}
	preset.set_selection(selection_index(settings) as u32);
}

/// What a station plays through: its own choice from Edit Station, else
/// the global equalizer. For the mixer only, never saved as the global one.
/// A saved preset deleted since leaves the station on the global equalizer.
pub fn for_station(settings: &Settings, station_id: &str) -> EqSettings {
	with_own(
		settings,
		settings
			.station_overrides
			.get(station_id)
			.and_then(|o| o.eq.as_ref()),
	)
}

/// What a station's own equalizer choice plays through.
pub fn with_own(settings: &Settings, own: Option<&StationEq>) -> EqSettings {
	let mut eq = settings.eq.clone();
	match own {
		None => {}
		Some(StationEq::Off) => eq.enabled = false,
		Some(StationEq::Preset(preset)) => {
			apply_preset(&mut eq, *preset);
			eq.enabled = true;
		}
		Some(StationEq::Saved(name)) => {
			if let Some(saved) = settings.eq.saved.iter().find(|p| &p.name == name) {
				apply_saved(&mut eq, saved);
				eq.enabled = true;
			}
		}
	}
	eq
}

/// Edit Station's two choices for a station's equalizer: Use Global, On
/// or Off, and the row in `preset_labels`. Loudness waits there for a
/// station with no preset yet: quiet stations are why this exists.
pub fn station_choices(settings: &EqSettings, own: Option<&StationEq>) -> (usize, usize) {
	let at = |preset: EqPreset| PRESETS.iter().position(|p| *p == preset).unwrap_or(0);
	let loudness = at(EqPreset::Loudness);
	match own {
		None => (0, loudness),
		Some(StationEq::Off) => (2, loudness),
		Some(StationEq::Preset(preset)) => (1, at(*preset)),
		Some(StationEq::Saved(name)) => settings
			.saved
			.iter()
			.position(|p| &p.name == name)
			.map_or((0, loudness), |row| (1, PRESETS.len() + row)),
	}
}

/// Those two choices back as what the station keeps.
pub fn station_eq(settings: &EqSettings, mode: Option<u32>, preset: Option<u32>) -> Option<StationEq> {
	match mode {
		Some(1) => {
			let row = preset.unwrap_or(0) as usize;
			match PRESETS.get(row) {
				Some(built_in) => Some(StationEq::Preset(*built_in)),
				None => settings
					.saved
					.get(row - PRESETS.len())
					.map(|p| StationEq::Saved(p.name.clone())),
			}
		}
		Some(2) => Some(StationEq::Off),
		_ => None,
	}
}

/// Up and Right raise, Down and Left lower, by one dB: a native trackbar lowers on Up.
fn key_step(code: i32) -> Option<i32> {
	match code {
		WXK_UP | WXK_RIGHT => Some(1),
		WXK_DOWN | WXK_LEFT => Some(-1),
		_ => None,
	}
}

fn slider(dialog: &Dialog, sizer: &BoxSizer, label: &str, min: i8, max: i8, value: i8) -> Slider {
	let text = StaticText::builder(dialog).with_label(label).build();
	let slider = Slider::builder(dialog)
		.with_min_value(i32::from(min))
		.with_max_value(i32::from(max))
		.build();
	slider.set_value(i32::from(value));
	sizer.add(
		&text,
		0,
		SizerFlag::Left | SizerFlag::Right | SizerFlag::Top,
		5,
	);
	sizer.add(&slider, 0, SizerFlag::Expand | SizerFlag::All, 5);
	slider
}

pub fn show(app: &Rc<RefCell<App>>) -> Option<Action> {
	let parent = app.borrow().top_window();
	// This dialog sets the global equalizer, which the playing station may not be using.
	let title = if app.borrow().playing_has_own_eq() {
		s::equalizer_own_title()
	} else {
		s::equalizer_title()
	};
	let dialog = Dialog::builder(&*parent, &title).build();
	let current = app.borrow().settings.eq.clone();
	let sizer = BoxSizer::builder(Orientation::Vertical).build();

	let preset_label = StaticText::builder(&dialog).with_label(&s::preset()).build();
	let preset = Choice::builder(&dialog).build();
	fill_presets(&preset, &current);
	sizer.add(
		&preset_label,
		0,
		SizerFlag::Left | SizerFlag::Right | SizerFlag::Top,
		5,
	);
	sizer.add(&preset, 0, SizerFlag::Expand | SizerFlag::All, 5);

	let enabled = CheckBox::builder(&dialog).with_label(&s::enabled()).build();
	enabled.set_value(current.enabled);
	sizer.add(&enabled, 0, SizerFlag::All, 5);

	let name_label = StaticText::builder(&dialog)
		.with_label(&s::preset_name())
		.build();
	let name = TextCtrl::builder(&dialog).build();
	name.set_value(current.saved_name.as_deref().unwrap_or(""));
	sizer.add(
		&name_label,
		0,
		SizerFlag::Left | SizerFlag::Right | SizerFlag::Top,
		5,
	);
	sizer.add(&name, 0, SizerFlag::Expand | SizerFlag::All, 5);
	let save = Button::builder(&dialog).with_label(&s::save_preset()).build();
	sizer.add(&save, 0, SizerFlag::All, 5);
	let delete = Button::builder(&dialog)
		.with_label(&s::delete_preset())
		.build();
	sizer.add(&delete, 0, SizerFlag::All, 5);

	let columns = BoxSizer::builder(Orientation::Horizontal).build();
	let left = BoxSizer::builder(Orientation::Vertical).build();
	let right = BoxSizer::builder(Orientation::Vertical).build();
	let labels = ["60 Hz (dB)", "170 Hz (dB)", "310 Hz (dB)", "600 Hz (dB)", "1 kHz (dB)", "3 kHz (dB)", "6 kHz (dB)", "12 kHz (dB)", "14 kHz (dB)", "16 kHz (dB)"];
	let mut bands = Vec::with_capacity(10);
	for (i, label) in labels.into_iter().enumerate() {
		let host = if i < 5 { &left } else { &right };
		bands.push(slider(&dialog, host, label, -eq::MAX_DB, eq::MAX_DB, current.bands[i]));
	}
	columns.add_sizer(&left, 1, SizerFlag::Expand | SizerFlag::All, 4);
	columns.add_sizer(&right, 1, SizerFlag::Expand | SizerFlag::All, 4);
	sizer.add_sizer(&columns, 1, SizerFlag::Expand | SizerFlag::All, 5);
	let preamp_enabled = CheckBox::builder(&dialog).with_label(&s::preamp_enabled()).build();
	preamp_enabled.set_value(current.preamp_enabled);
	sizer.add(&preamp_enabled, 0, SizerFlag::All, 5);
	let preamp = slider(&dialog, &sizer, &s::preamp_db(), -eq::MAX_PREAMP_DB, eq::MAX_PREAMP_DB, current.preamp_db);
	let close = Button::builder(&dialog)
		.with_id(ID_CANCEL)
		.with_label(&s::close())
		.build();
	sizer.add(&close, 0, SizerFlag::All, 5);
	dialog.set_sizer(sizer, true);
	dialog.set_size(Size::new(680, 700));

	// Moving the sliders to follow a preset must not read back as a hand move.
	let programmatic = Rc::new(Cell::new(false));
	let band_sliders = bands.clone();
	// Refilling the choice after a save or delete is not a user choice.
	let rebuilding = Rc::new(Cell::new(false));
	{
		let (a, programmatic, rebuilding, bands) =
			(app.clone(), programmatic.clone(), rebuilding.clone(), band_sliders);
		preset.on_selection_changed(move |_| {
			if rebuilding.get() {
				return;
			}
			let at = preset.get_selection().unwrap_or(0) as usize;
			let mut eq = a.borrow().settings.eq.clone();
			if at < PRESETS.len() {
				apply_preset(&mut eq, PRESETS[at]);
			} else if let Some(saved) = eq.saved.get(at - PRESETS.len()).cloned() {
				apply_saved(&mut eq, &saved);
			} else {
				return;
			}
			programmatic.set(true);
			for (slider, value) in bands.iter().zip(eq.bands) {
				slider.set_value(i32::from(value));
			}
			preamp.set_value(i32::from(eq.preamp_db));
			preamp_enabled.set_value(eq.preamp_enabled);
			programmatic.set(false);
			enabled.set_value(eq.enabled);
			name.set_value(eq.saved_name.as_deref().unwrap_or(""));
			let said = eq::describe(&eq);
			a.borrow_mut().set_eq(eq);
			a.borrow_mut().say(&said);
		});
	}

	{
		let (a, rebuilding) = (app.clone(), rebuilding.clone());
		save.on_click(move |_| {
			let text = name.get_value();
			let mut eq = a.borrow().settings.eq.clone();
			if !save_preset(&mut eq, &text) {
				a.borrow_mut().say("Type a name for the preset first.");
				return;
			}
			let said = format!(
				"Saved preset {}. {}",
				eq.saved_name.as_deref().unwrap_or_default(),
				eq::describe(&eq)
			);
			rebuilding.set(true);
			fill_presets(&preset, &eq);
			rebuilding.set(false);
			a.borrow_mut().set_eq(eq);
			a.borrow_mut().say(&said);
		});
	}

	{
		let (a, rebuilding) = (app.clone(), rebuilding.clone());
		delete.on_click(move |_| {
			let mut eq = a.borrow().settings.eq.clone();
			let Some(gone) = eq.saved_name.clone() else {
				a.borrow_mut()
					.say("The selected preset is not one of your saved presets.");
				return;
			};
			if !delete_saved(&mut eq, &gone) {
				return;
			}
			rebuilding.set(true);
			fill_presets(&preset, &eq);
			rebuilding.set(false);
			name.set_value("");
			a.borrow_mut().set_eq(eq);
			a.borrow_mut().say(&format!("Deleted preset {gone}."));
		});
	}

	for (band, slider) in bands.into_iter().enumerate() {
		let (a, programmatic) = (app.clone(), programmatic.clone());
		slider.on_slider(move |e| {
			if programmatic.get() {
				return;
			}
			let mut eq = a.borrow().settings.eq.clone();
			set_band(&mut eq, band, e.get_value());
			a.borrow_mut().set_eq(eq);
		});
		// One dB a press, Home and End to the ends; the native trackbar goes its own way.
		let a = app.clone();
		slider.bind_internal(EventType::KEY_DOWN, move |e: Event| {
			let Some(code) = e.get_key_code() else {
				return e.skip(true);
			};
			if e.control_down() || e.alt_down() || e.shift_down() {
				return e.skip(true);
			}
			// Page Up and Page Down step one dB too: the native
			// trackbar page step is five, which Brandon hit as
			// "sliders move by 5, not by 1".
			let value = match code {
				WXK_HOME => -i32::from(eq::MAX_DB),
				WXK_END => i32::from(eq::MAX_DB),
				WXK_PAGEUP => slider.get_value() + 1,
				WXK_PAGEDOWN => slider.get_value() - 1,
				c => match key_step(c) {
					Some(step) => slider.get_value() + step,
					None => return e.skip(true),
				},
			};
			e.skip(false);
			slider.set_value(value);
			let mut eq = a.borrow().settings.eq.clone();
			set_band(&mut eq, band, value);
			a.borrow_mut().set_eq(eq);
		});
	}
	{
		let (a, programmatic) = (app.clone(), programmatic.clone());
		preamp.on_slider(move |e| {
			if programmatic.get() { return; }
			let mut eq = a.borrow().settings.eq.clone();
			set_preamp(&mut eq, e.get_value());
			a.borrow_mut().set_eq(eq);
		});
		let a = app.clone();
		preamp.bind_internal(EventType::KEY_DOWN, move |e: Event| {
			let Some(code) = e.get_key_code() else { return e.skip(true) };
			if e.control_down() || e.alt_down() || e.shift_down() { return e.skip(true) }
			let value = match code {
				WXK_HOME => -i32::from(eq::MAX_PREAMP_DB),
				WXK_END => i32::from(eq::MAX_PREAMP_DB),
				WXK_PAGEUP => preamp.get_value() + 1,
				WXK_PAGEDOWN => preamp.get_value() - 1,
				c => match key_step(c) { Some(step) => preamp.get_value() + step, None => return e.skip(true) },
			};
			e.skip(false);
			preamp.set_value(value);
			let mut eq = a.borrow().settings.eq.clone();
			set_preamp(&mut eq, value);
			a.borrow_mut().set_eq(eq);
		});
	}
	{
		let a = app.clone();
		preamp_enabled.on_toggled(move |_| {
			let mut eq = a.borrow().settings.eq.clone();
			eq.preamp_enabled = preamp_enabled.get_value();
			eq.custom_preamp_enabled = eq.preamp_enabled;
			a.borrow_mut().set_eq(eq);
		});
	}

	{
		let a = app.clone();
		enabled.on_toggled(move |_| {
			let mut eq = a.borrow().settings.eq.clone();
			eq.enabled = enabled.get_value();
			a.borrow_mut().set_eq(eq);
		});
	}

	let token = WindowToken::new();
	preset.set_focus();
	crate::dialogs::run(app, dialog, Action::Equalizer, preset, &token)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn slider_moves_preset_to_custom() {
		let mut eq = EqSettings {
			enabled: true,
			preset: EqPreset::BassBoost,
			bands: EqPreset::BassBoost.bands().unwrap(),
			..EqSettings::default()
		};
		set_band(&mut eq, 4, 4);
		assert_eq!(eq.preset, EqPreset::Custom, "a hand move is Custom");
		assert_eq!(eq.bands[0..5], [6, 6, 6, 3, 4]);
		set_band(&mut eq, 9, 99);
		assert_eq!(eq.bands[9], eq::MAX_DB, "clamped");
		set_band(&mut eq, 0, -99);
		assert_eq!(eq.bands[0], -eq::MAX_DB);
		apply_preset(&mut eq, EqPreset::Warm);
		assert_eq!(eq.bands, EqPreset::Warm.bands().unwrap());
		assert_eq!(eq.preset, EqPreset::Warm);
	}

	#[test]
	fn custom_bands_survive_a_preset_round_trip() {
		// Brandon's bug: tune by hand, try Loudness, come back to
		// Custom — the hand-tuned set was gone.
		let mut eq = EqSettings::default();
		set_band(&mut eq, 0, 4);
		set_band(&mut eq, 9, -2);
		apply_preset(&mut eq, EqPreset::Loudness);
		assert_eq!(eq.bands, EqPreset::Loudness.bands().unwrap());
		apply_preset(&mut eq, EqPreset::Custom);
		assert_eq!(eq.bands[0], 4);
		assert_eq!(eq.bands[9], -2, "restored");
	}

	#[test]
	fn saved_presets_round_trip() {
		let mut eq = EqSettings::default();
		set_band(&mut eq, 4, 5);
		assert!(!save_preset(&mut eq, "  "), "no empty names");
		assert!(save_preset(&mut eq, "Headphones"));
		assert_eq!(eq.saved.len(), 1);
		assert_eq!(selection_index(&eq), PRESETS.len());
		apply_preset(&mut eq, EqPreset::Flat);
		assert_eq!(selection_index(&eq), PRESETS.iter().position(|p| *p == EqPreset::Flat).unwrap());
		let saved = eq.saved[0].clone();
		apply_saved(&mut eq, &saved);
		assert_eq!(eq.bands[4], 5);
		assert_eq!(eq.saved_name.as_deref(), Some("Headphones"));
		// Saving again under the same name updates in place.
		set_band(&mut eq, 0, 2);
		assert!(save_preset(&mut eq, "Headphones"));
		assert_eq!(eq.saved.len(), 1);
		assert_eq!(eq.saved[0].bands[0], 2);
		assert!(delete_saved(&mut eq, "Headphones"));
		assert!(eq.saved.is_empty());
		assert!(!delete_saved(&mut eq, "Headphones"));
	}

	fn with_station_eq(own: Option<StationEq>) -> Settings {
		let mut settings = Settings::default();
		settings.eq.enabled = true;
		apply_preset(&mut settings.eq, EqPreset::Warm);
		settings.eq.saved.push(SavedEqPreset {
			name: "Quiet".into(),
			bands: [1, 1, 1, 2, 2, 2, 3, 3, 3, 3],
			preamp_db: 0,
			preamp_enabled: false,
			bass: 0,
			mid: 0,
			treble: 0,
		});
		settings.station_overrides.entry("st".into()).or_default().eq = own;
		settings
	}

	#[test]
	fn a_station_plays_through_its_own_equalizer() {
		let bands = |e: &EqSettings| (e.enabled, e.preset, e.bands);
		// Global: as the Equalizer dialog has it, and for any other station.
		let global = (true, EqPreset::Warm, EqPreset::Warm.bands().unwrap());
		let settings = with_station_eq(None);
		assert_eq!(bands(&for_station(&settings, "st")), global);
		// Global off stays off for a Global station, on for its own preset.
		let mut off = with_station_eq(Some(StationEq::Preset(EqPreset::Loudness)));
		off.eq.enabled = false;
		assert!(for_station(&off, "st").enabled);
		assert!(!for_station(&off, "other").enabled);
		// Loudness is what starts the leveler, so the preset itself must arrive.
		let settings = with_station_eq(Some(StationEq::Preset(EqPreset::Loudness)));
		assert_eq!(
			bands(&for_station(&settings, "st")),
			(true, EqPreset::Loudness, EqPreset::Loudness.bands().unwrap())
		);
		assert_eq!(bands(&for_station(&settings, "other")), global);
		assert_eq!(settings.eq.preset, EqPreset::Warm, "global left alone");
		let settings = with_station_eq(Some(StationEq::Off));
		assert!(!for_station(&settings, "st").enabled);
		let settings = with_station_eq(Some(StationEq::Saved("Quiet".into())));
		assert_eq!(
			bands(&for_station(&settings, "st")),
			(true, EqPreset::Custom, [1, 1, 1, 2, 2, 2, 3, 3, 3, 3])
		);
		let settings = with_station_eq(Some(StationEq::Saved("Gone".into())));
		assert_eq!(bands(&for_station(&settings, "st")), global);
	}

	#[test]
	fn station_choices_round_trip() {
		let settings = with_station_eq(None).eq;
		let loudness = PRESETS.iter().position(|p| *p == EqPreset::Loudness).unwrap();
		for own in [
			None,
			Some(StationEq::Off),
			Some(StationEq::Preset(EqPreset::Voice)),
			Some(StationEq::Preset(EqPreset::Custom)),
			Some(StationEq::Saved("Quiet".into())),
		] {
			let (mode, preset) = station_choices(&settings, own.as_ref());
			assert_eq!(
				station_eq(&settings, Some(mode as u32), Some(preset as u32)),
				own
			);
		}
		assert_eq!(station_choices(&settings, None), (0, loudness));
		assert_eq!(
			station_choices(&settings, Some(&StationEq::Saved("Gone".into()))),
			(0, loudness),
			"a deleted preset shows what the station plays through"
		);
		assert_eq!(preset_labels(&settings).len(), PRESETS.len() + 1);
	}

	#[test]
	fn only_the_enabled_box_enables_the_equalizer() {
		// Brandon's rule: arrowing through presets to compare them
		// kept checking Enabled on its own, and so did moving a band
		// or the preamp slider. The boxes are manual; sliders and
		// presets change values only.
		let mut eq = EqSettings::default();
		assert!(!eq.enabled);
		apply_preset(&mut eq, EqPreset::BassBoost);
		assert!(!eq.enabled, "a chosen preset leaves Enabled alone");
		let saved = SavedEqPreset {
			name: "X".into(),
			bands: [0; 10],
			preamp_db: 0,
			preamp_enabled: false,
			bass: 0,
			mid: 0,
			treble: 0,
		};
		apply_saved(&mut eq, &saved);
		assert!(!eq.enabled, "a saved preset leaves Enabled alone");
		set_band(&mut eq, 0, 3);
		assert!(!eq.enabled, "a hand band move leaves Enabled alone");
		set_preamp(&mut eq, 5);
		assert!(!eq.enabled, "a preamp move leaves Enabled alone");
		assert!(!eq.preamp_enabled, "a preamp move leaves Enable Preamp alone");
		// With the boxes checked by hand, moves leave them checked.
		eq.enabled = true;
		eq.preamp_enabled = true;
		set_band(&mut eq, 1, -2);
		set_preamp(&mut eq, -4);
		assert!(eq.enabled && eq.preamp_enabled, "moves never touch the boxes either way");
	}

	#[test]
	fn built_in_preset_keeps_the_preamp_switch_independent() {
		let mut eq = EqSettings {
			preamp_enabled: true,
			..EqSettings::default()
		};
	apply_preset(&mut eq, EqPreset::Techno);
	assert!(eq.preamp_enabled);
	assert_eq!(eq.preamp_db, EqPreset::Techno.preamp_db());
	}
}
