//! Frequency Directory: what is scheduled on the frequencies a receiver covers. Opens over Tune
//! Receiver, which tunes to what was picked.

use std::cell::{Cell, RefCell};
use std::ops::RangeInclusive;
use std::rc::Rc;
use std::sync::Arc;

use blindradio_core::sources::frequencies::{Broadcast, search, utc_now};
use wxdragon::prelude::*;

use crate::action::Action;
use crate::app::App;
use crate::bridge::WindowToken;
use crate::strings as s;

/// Rows shown at most: nobody arrows through more, and filling the list takes time.
const ROWS: usize = 500;

fn count_said(found: usize) -> String {
	if found > ROWS {
		s::frequencies_first().replace("{shown}", &ROWS.to_string()).replace("{count}", &found.to_string())
	} else {
		s::frequencies_found().replace("{count}", &found.to_string())
	}
}

/// The window to open next, and the frequency and mode picked. `reach` is what the receiver covers.
pub fn show(
	app: &Rc<RefCell<App>>,
	parent: &dyn WxWidget,
	reach: RangeInclusive<u64>,
) -> (Option<Action>, Option<(u64, &'static str)>) {
	let dialog = Dialog::builder(parent, &s::frequencies_title()).build();
	let sizer = BoxSizer::builder(Orientation::Vertical).build();
	let label = |text: &str| {
		let label = StaticText::builder(&dialog).with_label(text).build();
		sizer.add(&label, 0, SizerFlag::Left | SizerFlag::Right | SizerFlag::Top, 5);
	};
	label(&s::frequencies_search());
	let wanted = TextCtrl::builder(&dialog).build();
	sizer.add(&wanted, 0, SizerFlag::Expand | SizerFlag::All, 5);
	let on_now = CheckBox::builder(&dialog).with_label(&s::frequencies_now()).build();
	on_now.set_value(true);
	sizer.add(&on_now, 0, SizerFlag::All, 5);
	label(&s::frequencies_list());
	let list = ListBox::builder(&dialog).with_style(ListBoxStyle::HorizontalScrollbar).build();
	sizer.add(&list, 1, SizerFlag::Expand | SizerFlag::All, 5);
	let buttons = BoxSizer::builder(Orientation::Horizontal).build();
	let tune = Button::builder(&dialog).with_label(&s::tune_button()).build();
	tune.set_default();
	buttons.add(&tune, 0, SizerFlag::All, 5);
	let close = Button::builder(&dialog).with_id(ID_CANCEL).with_label(&s::close()).build();
	buttons.add(&close, 0, SizerFlag::All, 5);
	sizer.add_sizer(&buttons, 0, SizerFlag::All, 0);
	dialog.set_sizer(sizer, true);
	dialog.set_size(Size::new(760, 520));

	let all: Rc<RefCell<Option<Arc<Vec<Broadcast>>>>> = Rc::default();
	let shown: Rc<RefCell<Vec<Broadcast>>> = Rc::default();
	// Fills the list; what to say about it.
	let fill = {
		let (all, shown) = (all.clone(), shown.clone());
		Rc::new(move || {
			let all = all.borrow();
			let Some(all) = all.as_ref() else {
				return s::frequencies_loading();
			};
			let now = on_now.get_value().then(utc_now);
			let mut found = search(all, &wanted.get_value(), reach.clone(), now);
			let said = count_said(found.len());
			found.truncate(ROWS);
			list.clear();
			for one in &found {
				list.append(&one.label().replace('\0', ""));
			}
			if !found.is_empty() {
				list.set_selection(0, true);
			}
			shown.replace(found);
			said
		})
	};
	let token = WindowToken::new();
	let request = {
		let mut a = app.borrow_mut();
		let (sources, fill, all) = (a.sources.clone(), fill.clone(), all.clone());
		a.say(&s::frequencies_loading());
		a.bridge.spawn(
			token.clone(),
			async move { sources.broadcasts().await },
			move |app: &mut App, read| match read {
				Ok(read) => {
					all.replace(Some(read));
					let said = fill();
					app.say(&said);
				}
				Err(e) => app.say(&format!("{}{e}", s::frequencies_failed())),
			},
		)
	};
	{
		let (a, fill) = (app.clone(), fill.clone());
		on_now.on_toggled(move |_| {
			let said = fill();
			a.borrow_mut().say(&said);
		});
	}
	let picked = Rc::new(Cell::new(None));
	{
		let (a, picked) = (app.clone(), picked.clone());
		tune.on_click(move |_| {
			// Enter in the box searches, Enter in the list tunes.
			if wanted.has_focus() {
				let said = fill();
				if !shown.borrow().is_empty() {
					crate::speech::focus_returning();
					list.set_focus();
				}
				return a.borrow_mut().say(&said);
			}
			let one = list.get_selection().and_then(|i| shown.borrow().get(i as usize).map(|b| (b.hz, b.mode)));
			if one.is_some() {
				picked.set(one);
				dialog.end_modal(ID_OK);
			}
		});
	}
	wanted.set_focus();
	let next = super::run(app, dialog, Action::TuneReceiver, wanted, &token);
	app.borrow().bridge.cancel(request);
	(next, picked.get())
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_long_list_says_it_is_cut() {
		assert_eq!(count_said(3), "3 found");
		assert_eq!(count_said(1200), "First 500 of 1200 found");
	}
}
