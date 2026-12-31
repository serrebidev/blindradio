//! Detect Audio Stream on Page: a web page's address in, its streams out, in a station list
//! like Search's: Enter plays, the context menu files them.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use blindradio_core::Result;
use blindradio_core::station::Station;
use wxdragon::prelude::*;

use crate::action::Action;
use crate::app::App;
use crate::bridge::WindowToken;
use crate::station_list::{Hooks, StationList};
use crate::strings as s;

/// `1 stream found`, `2 streams found`.
pub(super) fn count_said(n: usize) -> String {
	let word = if n == 1 { "stream" } else { "streams" };
	format!("{n} {word}{}", s::streams_suffix())
}

fn refreshed_index(old: &[Station], index: Option<usize>, found: &[Station]) -> usize {
	let index = index.unwrap_or_default();
	old.get(index)
		.and_then(|station| found.iter().position(|s| s.url == station.url))
		.unwrap_or_else(|| index.min(found.len().saturating_sub(1)))
}

pub fn show(app: &Rc<RefCell<App>>) -> Option<Action> {
	let parent = app.borrow().top_window();
	let dialog = Dialog::builder(&*parent, &s::detect_title()).build();
	let sizer = BoxSizer::builder(Orientation::Vertical).build();
	// Each label is created just before the control it names.
	let url_label = StaticText::builder(&dialog).with_label(&s::page_url()).build();
	let url = TextCtrl::builder(&dialog).build();
	url.set_value(&crate::clipboard::url());
	url.set_selection(-1, -1);
	let detect = Button::builder(&dialog).with_label(&s::detect_button()).build();
	detect.set_default();
	let refresh = Button::builder(&dialog).with_label(&s::refresh_results()).build();
	refresh.enable(false);
	let streams = StationList::new(&dialog, &s::streams_found());
	let close = Button::builder(&dialog)
		.with_id(ID_CANCEL)
		.with_label(&s::close())
		.build();
	let status = StaticText::builder(&dialog).with_label("").build();
	let top = SizerFlag::Left | SizerFlag::Right | SizerFlag::Top;
	sizer.add(&url_label, 0, top, 5);
	sizer.add(&url, 0, SizerFlag::Expand | SizerFlag::All, 5);
	sizer.add(&detect, 0, SizerFlag::All, 5);
	sizer.add(&refresh, 0, SizerFlag::All, 5);
	sizer.add(&streams.label, 0, top, 5);
	sizer.add(&streams.list, 1, SizerFlag::Expand | SizerFlag::All, 5);
	sizer.add(&status, 0, SizerFlag::Expand | SizerFlag::All, 5);
	sizer.add(&close, 0, SizerFlag::All, 5);
	dialog.set_sizer(sizer, true);
	dialog.set_size(Size::new(640, 480));

	let token = WindowToken::new();
	// A newer look wins over one still in flight.
	let generation = Rc::new(Cell::new(0u64));
	let active = Rc::new(Cell::new(None));
	let last_page = Rc::new(RefCell::new(None::<String>));
	let (a, list, tok) = (app.clone(), streams.clone(), token.clone());
	let page_history = last_page.clone();
	let active_scan = active.clone();
	let scan = Rc::new(move |page: String, refreshing: bool| {
		generation.set(generation.get() + 1);
		let (mine, generation, list) = (generation.get(), generation.clone(), list.clone());
		let (last_page, scanned_page) = (page_history.clone(), page.clone());
		let mut app = a.borrow_mut();
		if let Some(previous) = active_scan.take() {
			app.bridge.cancel(previous);
		}
		let report = move |app: &mut App, message: &str| {
			status.set_label(&crate::main_window::escape(message));
			app.say_announced(message);
		};
		report(&mut app, &s::detecting());
		let sources = app.sources.clone();
		active_scan.set(Some(app.bridge.spawn(
			tok.clone(),
			async move {
				blindradio_core::page::find(&sources, &blindradio_core::net::client(), &page).await
			},
			move |app: &mut App, found: Result<Vec<Station>>| {
				if generation.get() != mine {
					return;
				}
				app.chime();
				if !refreshing && found.as_ref().map_or(true, Vec::is_empty) {
					list.set_stations(Vec::new(), 0);
					app.selected = None;
					*last_page.borrow_mut() = None;
					refresh.enable(false);
				}
				let found = match found {
					Ok(found) => found,
					Err(e) => return report(app, &e.to_string()),
				};
				let count = found.len();
				if count == 0 {
					return report(app, &s::no_streams());
				}
				let index = if refreshing {
					refreshed_index(&list.stations(), list.current(), &found)
				} else {
					0
				};
				if refreshing {
					app.selected = found.get(index).cloned();
				}
				list.set_stations(found, index);
				*last_page.borrow_mut() = Some(scanned_page);
				refresh.enable(true);
				if !refreshing || refresh.has_focus() {
					list.list.set_focus();
					crate::speech::focus_returning();
				}
				if !refreshing {
					list.land(app);
				}
				report(app, &count_said(count));
			},
		)));
	});
	let detect_scan = scan.clone();
	detect.on_click(move |_| detect_scan(url.get_value(), false));
	refresh.on_click(move |_| {
		if let Some(page) = last_page.borrow().clone() {
			scan(page, true);
		}
	});
	streams.bind(
		app,
		Hooks {
			close: Some(dialog),
			..Hooks::default()
		},
	);
	url.set_focus();
	let next = crate::dialogs::run(app, dialog, Action::DetectStreams, url, &token);
	if let Some(id) = active.take() {
		app.borrow().bridge.cancel(id);
	}
	next
}

#[cfg(test)]
mod tests {
	use super::{count_said, refreshed_index};
	use blindradio_core::station::{Source, Station};

	#[test]
	fn the_count_reads_as_a_sentence() {
		assert_eq!(count_said(1), "1 stream found");
		assert_eq!(count_said(3), "3 streams found");
	}

	#[test]
	fn refresh_keeps_the_stream_even_when_its_order_changes() {
		let station = |url: &str| Station {
			id: url.into(),
			name: "Same station".into(),
			url: url.into(),
			source: Source::Custom,
			info: None,
			details: Default::default(),
		};
		let a = station("https://sample.test/a");
		let b = station("https://sample.test/b");
		assert_eq!(refreshed_index(&[a.clone(), b.clone()], Some(1), &[b.clone(), a.clone()]), 0);
		assert_eq!(refreshed_index(&[a.clone(), b], Some(1), &[a]), 0);
	}
}
