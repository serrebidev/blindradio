//! Search for a saved station's new address and ask before changing it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use blindradio_core::station::Station;
use wx_utils::confirm;
use wxdragon::prelude::*;

use crate::action::Action;
use crate::app::App;
use crate::bridge::WindowToken;
use crate::strings as s;

pub fn show(app: &Rc<RefCell<App>>, parent: &dyn WxWidget, station: &Station) -> (Option<Action>, Option<String>) {
	let title = s::replacement_title();
	let dialog = Dialog::builder(parent, &title).build();
	let sizer = BoxSizer::builder(Orientation::Vertical).build();
	let label = StaticText::builder(&dialog)
		.with_label(&s::streams_found())
		.build();
	let list = ListBox::builder(&dialog)
		.with_style(ListBoxStyle::HorizontalScrollbar)
		.build();
	let status = StaticText::builder(&dialog)
		.with_label(&s::detecting())
		.build();
	let preview = Button::builder(&dialog)
		.with_label(&s::replacement_preview())
		.build();
	let apply = Button::builder(&dialog)
		.with_label(&s::replacement_use())
		.build();
	let close = Button::builder(&dialog)
		.with_id(ID_CANCEL)
		.with_label(&s::close())
		.build();
	close.set_default();
	preview.enable(false);
	apply.enable(false);
	sizer.add(&label, 0, SizerFlag::All, 5);
	sizer.add(&list, 1, SizerFlag::Expand | SizerFlag::All, 5);
	sizer.add(&status, 0, SizerFlag::Expand | SizerFlag::All, 5);
	let buttons = BoxSizer::builder(Orientation::Horizontal).build();
	for button in [&preview, &apply, &close] {
		buttons.add(button, 0, SizerFlag::All, 5);
	}
	sizer.add_sizer(&buttons, 0, SizerFlag::AlignRight, 0);
	dialog.set_sizer(sizer, true);
	dialog.set_size(Size::new(640, 380));

	let candidates = Rc::new(RefCell::new(Vec::<Station>::new()));
	let chosen = Rc::new(Cell::new(None));
	let token = WindowToken::new();
	let request = {
		let mut app = app.borrow_mut();
		let sources = app.sources.clone();
		let station = station.clone();
		let candidates = candidates.clone();
		crate::speech::focus_returning();
		app.say_announced(&s::detecting());
		app.bridge.spawn(
			token.clone(),
			async move { blindradio_core::replacement::find(&sources, &station).await },
			move |app: &mut App, found: Vec<Station>| {
				if found.is_empty() {
					let message = s::replacement_missing();
					status.set_label(&message);
					app.say_announced(&message);
					return;
				}
				for station in &found {
					let mut fields = vec![station.name.clone()];
					fields.extend(station.details.codec.clone());
					fields.extend(station.details.bitrate_kbps.map(|n| format!("{n} kbps")));
					fields.push(station.url.clone());
					list.append(&fields.join(", ").replace('\0', ""));
				}
				let message = super::page_streams::count_said(found.len());
				app.selected = found.first().cloned();
				*candidates.borrow_mut() = found;
				list.set_selection(0, true);
				preview.enable(true);
				preview.set_default();
				apply.enable(true);
				list.set_focus();
				crate::speech::focus_returning();
				status.set_label(&message);
				app.say_announced(&message);
			},
		)
	};
	{
		let (app, candidates) = (app.clone(), candidates.clone());
		list.on_selection_changed(move |_| {
			if let Ok(mut app) = app.try_borrow_mut() {
				app.selected = list
					.get_selection()
					.and_then(|i| candidates.borrow().get(i as usize).cloned());
			}
		});
	}
	{
		let (app, candidates) = (app.clone(), candidates.clone());
		preview.on_click(move |_| {
			let candidate = list
				.get_selection()
				.and_then(|i| candidates.borrow().get(i as usize).cloned());
			if let Some(candidate) = candidate {
				app.borrow_mut().play(candidate);
			}
		});
	}
	{
		let (candidates, chosen, name) = (candidates.clone(), chosen.clone(), station.name.clone());
		apply.on_click(move |_| {
			let Some(index) = list.get_selection().map(|i| i as usize) else {
				return;
			};
			let Some(candidate) = candidates.borrow().get(index).cloned() else {
				return;
			};
			let question = s::replacement_question()
				.replace("{station}", &name)
				.replace("{replacement}", &candidate.name)
				.replace('\0', "");
			if confirm(&dialog, crate::main_window::escape(&question), &title) {
				chosen.set(Some(index));
				dialog.end_modal(ID_OK);
			}
		});
	}

	close.set_focus();
	let next = super::run(app, dialog, Action::EditStation, list, &token);
	app.borrow().bridge.cancel(request);
	let mut repaired = None;
	if let Some(candidate) = chosen
		.get()
		.and_then(|i| candidates.borrow().get(i).cloned())
	{
		let mut app = app.borrow_mut();
		let message = match app.replace_station_url(station, &candidate.url) {
			Ok(true) => {
				repaired = Some(candidate.url);
				format!("{}{}", s::saved(), station.name)
			}
			Ok(false) => s::replacement_stale(),
			Err(e) => {
				eprintln!("library: {e}");
				s::not_saved()
			}
		};
		crate::speech::focus_returning();
		app.say_announced(&message);
	}
	(next, repaired)
}
