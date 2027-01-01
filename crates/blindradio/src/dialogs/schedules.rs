//! Scheduled Recordings: the list, and the add/edit form. Entries live
//! in the settings; App::check_schedules starts and stops them.

use std::cell::RefCell;
use std::rc::Rc;

use blindradio_core::schedule::{Repeat, ScheduledRecording};
use blindradio_core::station::Station;
use wx_utils::add_ok_cancel_footer;
use wxdragon::prelude::*;

use crate::action::Action;
use crate::app::App;
use crate::bridge::WindowToken;
use crate::strings as s;
use crate::update;

const OK_ID: Id = ID_HIGHEST + 7100;

// --- Local time -------------------------------------------------------
// No timezone database is linked in; the offset is calibrated from
// wx's own clock (wxDateTime::now broken down as if UTC, minus the true
// epoch) and used for every conversion.
// ponytail: one fixed offset — an entry across a DST changeover can be
// off by an hour; a real tz database is the upgrade path.

fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
	let y = if m <= 2 { y - 1 } else { y };
	let era = if y >= 0 { y } else { y - 399 } / 400;
	let yoe = y - era * 400;
	let mp = if m > 2 { m - 3 } else { m + 9 } as i64;
	let doy = (153 * mp + 2) / 5 + d as i64 - 1;
	let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
	era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
	let z = z + 719_468;
	let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
	let doe = z - era * 146_097;
	let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
	let y = yoe + era * 400;
	let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
	let mp = (5 * doy + 2) / 153;
	let d = doy - (153 * mp + 2) / 5 + 1;
	let m = if mp < 10 { mp + 3 } else { mp - 9 };
	(if m <= 2 { y + 1 } else { y }, m as u32, d as u32)
}

fn local_offset() -> i64 {
	let now = DateTime::now();
	let naive = days_from_civil(i64::from(now.year()), now.month() as u32, now.day() as u32)
		* 86_400
		+ i64::from(now.hour()) * 3600
		+ i64::from(now.minute()) * 60
		+ i64::from(now.second());
	naive - update::now() as i64
}

/// "2026-11-02 19:30" in local time to Unix seconds.
pub fn parse_local(text: &str) -> Option<u64> {
	let (date, time) = text.trim().split_once(' ')?;
	let mut d = date.split('-');
	let (y, mo, da) = (
		d.next()?.parse::<i64>().ok()?,
		d.next()?.parse::<u32>().ok()?,
		d.next()?.parse::<u32>().ok()?,
	);
	if d.next().is_some() || !(1..=12).contains(&mo) || !(1..=31).contains(&da) {
		return None;
	}
	let mut t = time.split(':');
	let (h, mi) = (
		t.next()?.parse::<u32>().ok()?,
		t.next()?.parse::<u32>().ok()?,
	);
	if t.next().is_some() || h > 23 || mi > 59 {
		return None;
	}
	let days = days_from_civil(y, mo, da);
	// February 31 would roll into March.
	if civil_from_days(days) != (y, mo, da) {
		return None;
	}
	let naive = days * 86_400 + i64::from(h) * 3600 + i64::from(mi) * 60;
	Some(naive.checked_sub(local_offset())? as u64)
}

/// What the form's fields say, before it becomes an entry. Kept apart
/// from the controls so the harvest is testable without a window.
#[derive(Clone, Debug, PartialEq)]
pub struct FormFields {
	pub station_index: Option<u32>,
	pub alarm: bool,
	pub start_text: String,
	pub duration_text: String,
	pub repeat_index: Option<u32>,
	pub enabled: bool,
	pub silent: bool,
}

/// Why a harvest failed; the caller says the matching message and keeps
/// the form open, so a bad field can never silently drop the entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormError {
	NoStation,
	BadTime,
	BadDuration,
}

/// Build the entry from the harvested fields, starting from `entry`
/// (the default for Add, the stored one for Edit).
pub fn entry_from_fields(
	mut entry: ScheduledRecording,
	fields: &FormFields,
	stations: &[Station],
) -> Result<ScheduledRecording, FormError> {
	let Some(st) = fields
		.station_index
		.and_then(|i| stations.get(i as usize))
	else {
		return Err(FormError::NoStation);
	};
	entry.station = st.clone();
	entry.alarm = fields.alarm;
	entry.start_unix = parse_local(&fields.start_text).ok_or(FormError::BadTime)?;
	// An alarm plays; it has no duration to validate.
	if !entry.alarm {
		match fields.duration_text.trim().parse::<u32>() {
			Ok(m) if (1..=1440).contains(&m) => entry.duration_minutes = m,
			_ => return Err(FormError::BadDuration),
		}
	}
	entry.repeat = match fields.repeat_index {
		Some(1) => Repeat::Daily,
		Some(2) => Repeat::Weekly,
		_ => Repeat::Once,
	};
	entry.enabled = fields.enabled;
	entry.silent = fields.silent;
	Ok(entry)
}

/// Unix seconds as "2026-11-02 19:30" in local time.
pub fn format_local(unix: u64) -> String {
	let local = unix as i64 + local_offset();
	let (days, rem) = (local.div_euclid(86_400), local.rem_euclid(86_400));
	let (y, m, d) = civil_from_days(days);
	format!(
		"{y:04}-{m:02}-{d:02} {:02}:{:02}",
		rem / 3600,
		rem % 3600 / 60
	)
}

// --- The list -----------------------------------------------------------

fn entry_label(e: &ScheduledRecording) -> String {
	// The next start still ahead, or the first one for a spent entry.
	let shown = e
		.next_after(update::now().saturating_sub(1))
		.unwrap_or(e.start_unix);
	format!(
		"{} - {} - {} - {} - {}",
		e.station.name,
		format_local(shown),
		if e.alarm {
			s::kind_alarm().to_string()
		} else if e.silent {
			s::minutes_silent().replace("{n}", &e.duration_minutes.to_string())
		} else {
			s::minutes_short().replace("{n}", &e.duration_minutes.to_string())
		},
		e.repeat.label(),
		if e.enabled { s::source_on() } else { s::source_off() }
	)
}

fn fill(list: &ListBox, app: &App) {
	list.clear();
	for e in &app.settings.schedules {
		list.append(&entry_label(e));
	}
	if app.settings.schedules.is_empty() {
		list.append(&s::no_schedules());
	}
}

fn selected(list: &ListBox, app: &App) -> Option<usize> {
	let i = list.get_selection()? as usize;
	(i < app.settings.schedules.len()).then_some(i)
}

/// Every station the form can offer: the library's, by name.
fn station_choices(app: &App) -> Vec<Station> {
	let mut out: Vec<Station> = Vec::new();
	for c in &app.library.collections {
		out.extend(c.all_stations());
	}
	out.extend(app.library.favorites.iter().cloned());
	out.extend(
		app.library
			.fav_folders
			.iter()
			.flat_map(|f| f.all_stations()),
	);
	// Recents join the choices: a station played from Browse or a
	// network is otherwise unreachable here.
	out.extend(app.library.recent.iter().cloned());
	let mut seen = std::collections::HashSet::new();
	out.retain(|st| seen.insert(st.id.clone()));
	out.sort_by_key(|a| a.name.to_lowercase());
	out
}

/// The station a new entry starts on: the one the last schedule
/// recorded, else the station playing now, else the first choice.
/// Schedules repeat themselves — the same station gets recorded again
/// far more often than a new one is picked.
fn preferred_station(app: &App, stations: &[Station]) -> Option<Station> {
	if let Some(last) = app.settings.schedules.last() {
		return Some(last.station.clone());
	}
	if let Some(playing) = app.tuner.playing() {
		return Some(playing.clone());
	}
	stations.first().cloned()
}

/// The choices with the entry's own station among them, and its row. A station since
/// removed everywhere comes first: any other row would record the wrong station.
fn with_station(stations: &[Station], own: &Station) -> (Vec<Station>, usize) {
	let mut stations = stations.to_vec();
	// Match by stream address too: the same station reached through
	// favourites and through recents carries different ids, and an
	// unmatched preselect used to open on no station at all.
	let at = stations
		.iter()
		.position(|st| st.id == own.id)
		.or_else(|| stations.iter().position(|st| st.url == own.url));
	let at = at.unwrap_or_else(|| {
		stations.insert(0, own.clone());
		0
	});
	(stations, at)
}

pub fn show(app: &Rc<RefCell<App>>) -> Option<Action> {
	let parent = app.borrow().top_window();
	let dialog = Dialog::builder(&*parent, &s::schedules_title()).build();
	let label = StaticText::builder(&dialog)
		.with_label(&s::schedules_list())
		.build();
	let list = ListBox::builder(&dialog).build();
	let add = Button::builder(&dialog).with_label(&s::add_button()).build();
	let edit = Button::builder(&dialog).with_label(&s::edit_button()).build();
	let delete = Button::builder(&dialog).with_label(&s::delete_button()).build();
	let close = Button::builder(&dialog)
		.with_id(ID_CANCEL)
		.with_label(&s::close())
		.build();
	let sizer = BoxSizer::builder(Orientation::Vertical).build();
	sizer.add(&label, 0, SizerFlag::Left | SizerFlag::Right | SizerFlag::Top, 5);
	sizer.add(&list, 1, SizerFlag::Expand | SizerFlag::All, 5);
	let buttons = BoxSizer::builder(Orientation::Horizontal).build();
	for b in [&add, &edit, &delete, &close] {
		buttons.add(b, 0, SizerFlag::All, 5);
	}
	sizer.add_sizer(&buttons, 0, SizerFlag::AlignRight, 0);
	dialog.set_sizer(sizer, true);
	dialog.set_size(Size::new(560, 380));
	fill(&list, &app.borrow());
	if !app.borrow().settings.schedules.is_empty() {
		list.set_selection(0, true);
	}

	{
		let (a, d) = (app.clone(), dialog);
		add.on_click(move |_| {
			let stations = station_choices(&a.borrow());
			if stations.is_empty() {
				return a.borrow_mut().say(&s::nothing_to_play());
			}
			if let Some(entry) = form(&a, &d, None, &stations) {
				let mut app = a.borrow_mut();
				app.settings.schedules.push(entry);
				app.save_settings();
				fill(&list, &app);
				list.set_selection(app.settings.schedules.len() as u32 - 1, true);
			}
		});
	}
	{
		let (a, d) = (app.clone(), dialog);
		edit.on_click(move |_| edit_entry(&a, &d, &list));
	}
	{
		let a = app.clone();
		delete.on_click(move |_| {
			let Some(i) = selected(&list, &a.borrow()) else {
				return;
			};
			let mut app = a.borrow_mut();
			app.settings.schedules.remove(i);
			app.save_settings();
			fill(&list, &app);
			// With none left, the row that says so.
			list.set_selection(i.min(app.settings.schedules.len().saturating_sub(1)) as u32, true);
		});
	}
	{
		let (a, d) = (app.clone(), dialog);
		list.on_item_double_clicked(move |_| edit_entry(&a, &d, &list));
	}

	let token = WindowToken::new();
	list.set_focus();
	crate::dialogs::run(app, dialog, Action::ScheduledRecordings, list, &token)
}

fn edit_entry(app: &Rc<RefCell<App>>, dialog: &Dialog, list: &ListBox) {
	let Some(i) = selected(list, &app.borrow()) else {
		return;
	};
	let stations = station_choices(&app.borrow());
	let current = app.borrow().settings.schedules[i].clone();
	if let Some(entry) = form(app, dialog, Some(&current), &stations) {
		let mut app = app.borrow_mut();
		app.settings.schedules[i] = entry;
		app.save_settings();
		fill(list, &app);
		list.set_selection(i as u32, true);
	}
}

// --- The form -----------------------------------------------------------

fn form(
	app: &Rc<RefCell<App>>,
	parent: &Dialog,
	existing: Option<&ScheduledRecording>,
	stations_in: &[Station],
) -> Option<ScheduledRecording> {
	let base = match existing {
		Some(e) => e.clone(),
		None => ScheduledRecording {
			id: format!("sched:{}", update::now()),
			station: preferred_station(&app.borrow(), stations_in)
				.unwrap_or_else(|| stations_in[0].clone()),
			start_unix: update::now() + 3600,
			duration_minutes: 60,
			repeat: Repeat::Once,
			enabled: true,
			alarm: false,
			silent: true,
		},
	};
	let entry = base.clone();
	let (stations, station_index) = with_station(stations_in, &entry.station);
	let stations = Rc::new(stations);
	let dialog = Dialog::builder(parent, &s::schedules_title()).build();
	let kind_label = StaticText::builder(&dialog)
		.with_label(&s::schedule_kind())
		.build();
	let kind = Choice::builder(&dialog).build();
	kind.append(&s::kind_recording());
	kind.append(&s::kind_alarm());
	let station_label = StaticText::builder(&dialog)
		.with_label(&s::schedule_station())
		.build();
	let station = ListBox::builder(&dialog).build();
	for st in stations.iter() {
		station.append(&st.name);
	}
	let start_label = StaticText::builder(&dialog)
		.with_label(&s::schedule_start())
		.build();
	let start = TextCtrl::builder(&dialog).build();
	let duration_label = StaticText::builder(&dialog)
		.with_label(&s::schedule_duration())
		.build();
	let duration = TextCtrl::builder(&dialog).build();
	let repeat_label = StaticText::builder(&dialog)
		.with_label(&s::schedule_repeat())
		.build();
	let repeat = Choice::builder(&dialog).build();
	for r in [Repeat::Once, Repeat::Daily, Repeat::Weekly] {
		repeat.append(&r.label());
	}
	let enabled = CheckBox::builder(&dialog).with_label(&s::enabled()).build();
	let silent_box = CheckBox::builder(&dialog)
		.with_label(&s::record_silently())
		.build();

	// The harvest's field snapshot, refreshed before every show and read
	// back after it; pre-filled from the entry so Edit opens populated.
	let mut fields = FormFields {
		station_index: Some(station_index as u32),
		alarm: entry.alarm,
		start_text: format_local(entry.start_unix),
		duration_text: entry.duration_minutes.to_string(),
		repeat_index: Some(match entry.repeat {
			Repeat::Once => 0,
			Repeat::Daily => 1,
			Repeat::Weekly => 2,
		}),
		enabled: entry.enabled,
		silent: entry.silent,
	};

	let sizer = BoxSizer::builder(Orientation::Vertical).build();
	fn row(sizer: &BoxSizer, label: &StaticText, control: &impl WxWidget) {
		sizer.add(
			label,
			0,
			SizerFlag::Left | SizerFlag::Right | SizerFlag::Top,
			5,
		);
		sizer.add(control, 0, SizerFlag::Expand | SizerFlag::All, 5);
	}
	row(&sizer, &kind_label, &kind);
	row(&sizer, &station_label, &station);
	row(&sizer, &start_label, &start);
	row(&sizer, &duration_label, &duration);
	row(&sizer, &repeat_label, &repeat);
	sizer.add(&enabled, 0, SizerFlag::All, 5);
	sizer.add(&silent_box, 0, SizerFlag::All, 5);
	let ok = Button::builder(&dialog)
		.with_id(OK_ID)
		.with_label(&s::ok())
		.build();
	let cancel = Button::builder(&dialog)
		.with_id(ID_CANCEL)
		.with_label(&s::cancel())
		.build();
	dialog.set_affirmative_id(OK_ID);
	dialog.set_escape_id(ID_CANCEL);
	ok.set_default();
	add_ok_cancel_footer(sizer, ok, cancel);
	dialog.set_sizer_and_fit(sizer, true);

	// The harvest lives in the OK click, in an out slot, and the modal's
	// return code decides nothing. The 0.2.75 design built the entry only
	// after show_modal returned exactly ID_OK and then re-read the
	// controls; both that and the pre-0.2.75 in-click-only harvest lost
	// the entry for real users, because the result depended on how the
	// OK activation travelled through the custom-ID default button in the
	// StdDialogButtonSizer. Now the click hands the entry over directly,
	// the loop runs until it has an entry or the user cancels, and a bad
	// field says why and keeps the form open.
	macro_rules! read_fields {
		() => {
			FormFields {
				station_index: station.get_selection(),
				alarm: kind.get_selection() == Some(1),
				start_text: start.get_value(),
				duration_text: duration.get_value(),
				repeat_index: repeat.get_selection(),
				enabled: enabled.get_value(),
				silent: silent_box.get_value(),
			}
		};
	}
	let done: Rc<RefCell<Option<ScheduledRecording>>> = Rc::new(RefCell::new(None));
	// Bound once, before the loop: wxdragon appends a handler per bind,
	// so binding inside the re-show loop stacked them.
	{
		let (a, d, done_c) = (app.clone(), dialog, done.clone());
		let (base_c, stations_c) = (base.clone(), stations.clone());
		ok.on_click(move |_| {
			match entry_from_fields(base_c.clone(), &read_fields!(), &stations_c) {
				Ok(entry) => {
					*done_c.borrow_mut() = Some(entry);
					d.end_modal(ID_OK);
				}
				Err(FormError::NoStation) => a.borrow_mut().say(&s::nothing_to_play()),
				Err(FormError::BadTime) => a.borrow_mut().say(&s::bad_schedule_time()),
				Err(FormError::BadDuration) => {
					a.borrow_mut().say(&s::bad_schedule_duration())
				}
			}
		});
	}
	loop {
		// Always land on a station: a form that opens with nothing
		// selected reads as an empty, broken list to a screen reader.
		station.set_selection(fields.station_index.unwrap_or(0), true);
		kind.set_selection(if fields.alarm { 1 } else { 0 });
		start.set_value(&fields.start_text);
		duration.set_value(&fields.duration_text);
		repeat.set_selection(fields.repeat_index.unwrap_or(0));
		enabled.set_value(fields.enabled);
		silent_box.set_value(fields.silent);
		station.set_focus();
		let code = dialog.show_modal();
		if let Some(entry) = done.borrow_mut().take() {
			return Some(entry);
		}
		if code != ID_OK {
			return None;
		}
		// The modal ended with OK but the click never stored an entry
		// (the affirmative-id path): harvest the controls here as the
		// last line of defence instead of dropping the schedule.
		fields = read_fields!();
		match entry_from_fields(base.clone(), &fields, &stations) {
			Ok(entry) => return Some(entry),
			Err(FormError::NoStation) => {
				app.borrow_mut().say(&s::nothing_to_play());
				return None;
			}
			Err(FormError::BadTime) => app.borrow_mut().say(&s::bad_schedule_time()),
			Err(FormError::BadDuration) => {
				app.borrow_mut().say(&s::bad_schedule_duration())
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use super::{
		FormError, FormFields, civil_from_days, days_from_civil, entry_from_fields, format_local,
		parse_local, with_station,
	};
	use blindradio_core::schedule::{Repeat, ScheduledRecording};
	use blindradio_core::station::{Source, Station};

	fn station(id: &str, name: &str) -> Station {
		Station {
			id: id.into(),
			name: name.into(),
			url: format!("http://{id}"),
			source: Source::Custom,
			info: None,
			details: Default::default(),
		}
	}

	fn fields() -> FormFields {
		FormFields {
			station_index: Some(1),
			alarm: false,
			start_text: "2026-11-09 07:30".into(),
			duration_text: "45".into(),
			repeat_index: Some(1),
			enabled: true,
			silent: true,
		}
	}

	#[test]
	fn a_station_gone_from_the_library_stays_the_entrys_own() {
		let stations = vec![station("a", "A"), station("b", "B")];
		assert_eq!(with_station(&stations, &stations[1]).1, 1);
		let (with, at) = with_station(&stations, &station("gone", "Gone"));
		assert_eq!((with.len(), with[at].id.as_str()), (3, "gone"));
	}

	#[test]
	fn a_day_the_month_does_not_have_is_no_date() {
		assert!(parse_local("2026-02-31 07:30").is_none());
		assert!(parse_local("2028-02-29 07:30").is_some());
	}

	#[test]
	fn harvest_builds_the_entry_from_the_fields() {
		let stations = vec![station("a", "A"), station("b", "Mushroom FM")];
		let base = ScheduledRecording {
			id: "sched:1".into(),
			station: stations[0].clone(),
			..Default::default()
		};
		let e = entry_from_fields(base, &fields(), &stations).unwrap();
		assert_eq!(e.id, "sched:1");
		assert_eq!(e.station.id, "b");
		assert_eq!(e.start_unix, parse_local("2026-11-09 07:30").unwrap());
		assert_eq!(e.duration_minutes, 45);
		assert_eq!(e.repeat, Repeat::Daily);
		assert!(e.enabled);
		assert!(!e.alarm);
		assert!(e.silent);
		let mut f2 = fields();
		f2.silent = false;
		assert!(!entry_from_fields(e.clone(), &f2, &stations).unwrap().silent);
		// The form's own default text round-trips through the harvest.
		let mut f = fields();
		f.start_text = format_local(e.start_unix);
		assert_eq!(entry_from_fields(e.clone(), &f, &stations).unwrap(), e);
	}

	#[test]
	fn harvest_rejects_bad_fields_instead_of_dropping_the_entry() {
		let stations = vec![station("a", "A")];
		let base = ScheduledRecording::default();
		let mut f = fields();
		f.station_index = None;
		assert_eq!(
			entry_from_fields(base.clone(), &f, &stations),
			Err(FormError::NoStation)
		);
		f.station_index = Some(9);
		assert_eq!(
			entry_from_fields(base.clone(), &f, &stations),
			Err(FormError::NoStation)
		);
		f.station_index = Some(0);
		f.start_text = "next Friday".into();
		assert_eq!(
			entry_from_fields(base.clone(), &f, &stations),
			Err(FormError::BadTime)
		);
		f.start_text = "2026-11-09 07:30".into();
		f.duration_text = "0".into();
		assert_eq!(
			entry_from_fields(base.clone(), &f, &stations),
			Err(FormError::BadDuration)
		);
		// An alarm skips the duration check: it plays, it does not record.
		f.alarm = true;
		assert!(entry_from_fields(base, &f, &stations).is_ok());
	}

	#[test]
	fn civil_math_round_trips() {
		for (y, m, d) in [
			(1970, 1, 1),
			(2000, 2, 29),
			(2026, 10, 30),
			(2026, 3, 1),
			(1999, 12, 31),
		] {
			assert_eq!(civil_from_days(days_from_civil(y, m, d)), (y, m, d));
		}
		assert_eq!(days_from_civil(1970, 1, 1), 0);
	}
}
