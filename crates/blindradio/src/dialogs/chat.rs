//! Receiver Chat: what listeners of the web receiver playing write to each other. New messages are
//! spoken by `App::speak_chat`, whether this window is open or not.

use std::cell::RefCell;
use std::rc::Rc;

use blindradio_core::receiver::{self, chat};
use blindradio_core::station::Station;
use wxdragon::prelude::*;

use crate::action::Action;
use crate::app::App;
use crate::bridge::WindowToken;
use crate::dialogs::features::field;
use crate::strings as s;

const REFRESH_MS: i32 = 500;

/// Shows `lines`. Adds at the end when the rest is there already, so the reader keeps its place.
fn fill(list: ListBox, shown: &mut Vec<u64>, lines: &[chat::Line]) {
	let seqs: Vec<u64> = lines.iter().map(|l| l.seq).collect();
	if *shown == seqs {
		return;
	}
	let kept = if seqs.starts_with(shown) { shown.len() } else { 0 };
	let on = list.get_selection().and_then(|i| shown.get(i as usize).copied());
	if kept == 0 {
		list.clear();
	}
	for line in &lines[kept..] {
		list.append(&line.label());
	}
	if kept == 0 && !seqs.is_empty() {
		let at = on.and_then(|on| seqs.iter().position(|seq| *seq == on)).unwrap_or(seqs.len() - 1);
		list.set_selection(at as u32, true);
	}
	*shown = seqs;
}

/// The window to open next, if any.
pub fn show(app: &Rc<RefCell<App>>, parent: &dyn WxWidget, station: &Station) -> Option<Action> {
	let url = station.url.clone();
	let Some(state) = receiver::state(&url) else {
		app.borrow_mut().say(&s::receiver_gone());
		return None;
	};
	let dialog = Dialog::builder(parent, &format!("{} - {}", s::chat_title(), station.name)).build();
	let sizer = BoxSizer::builder(Orientation::Vertical).build();
	let label = StaticText::builder(&dialog).with_label(&s::chat_messages()).build();
	sizer.add(&label, 0, SizerFlag::Left | SizerFlag::Right | SizerFlag::Top, 5);
	let list = ListBox::builder(&dialog).with_style(ListBoxStyle::HorizontalScrollbar).build();
	sizer.add(&list, 1, SizerFlag::Expand | SizerFlag::All, 5);
	let name = field(&dialog, &sizer, &s::chat_name(), &app.borrow().settings.receiver_name);
	let text = field(&dialog, &sizer, &s::chat_message(), "");
	let buttons = BoxSizer::builder(Orientation::Horizontal).build();
	let send = Button::builder(&dialog).with_label(&s::chat_send()).build();
	send.set_default();
	buttons.add(&send, 0, SizerFlag::All, 5);
	if state.can_ask() {
		let ask = Button::builder(&dialog).with_label(&s::chat_ask()).build();
		buttons.add(&ask, 0, SizerFlag::All, 5);
		let a = app.clone();
		let unit = state.unit();
		// Only fills the box: sending stays with the listener.
		ask.on_click(move |_| {
			let prompt = s::chat_ask_for().replace("{unit}", unit);
			let Some(typed) = crate::help::ask(&dialog, &prompt, &s::chat_ask_title(), TextEntryDialogStyle::Default) else {
				return;
			};
			crate::speech::focus_returning();
			match state.wish(&typed) {
				Some(frequency) => {
					text.set_value(&s::chat_ask_text().replace("{frequency}", &frequency));
					text.set_focus();
				}
				None => a.borrow_mut().say(&s::chat_not_a_frequency()),
			}
		});
	}
	let close = Button::builder(&dialog).with_id(ID_CANCEL).with_label(&s::close()).build();
	buttons.add(&close, 0, SizerFlag::All, 5);
	sizer.add_sizer(&buttons, 0, SizerFlag::All, 0);
	dialog.set_sizer(sizer, true);
	dialog.set_size(Size::new(560, 480));

	let sent: Rc<RefCell<String>> = Rc::default();
	{
		let (a, url, sent) = (app.clone(), url.clone(), sent.clone());
		send.on_click(move |_| {
			let (called, message) = (name.get_value().trim().to_owned(), text.get_value());
			let mut app = a.borrow_mut();
			if app.settings.receiver_name != called {
				app.settings.receiver_name.clone_from(&called);
				app.save_settings();
			}
			match chat::write(&url, &called, &message) {
				Ok(()) => {
					sent.replace(message);
					text.set_value("");
					text.set_focus();
				}
				Err(e) => {
					app.say(&e.to_string());
					if called.is_empty() {
						crate::speech::focus_returning();
						name.set_focus();
					}
				}
			}
		});
	}
	let timer = Timer::new(&dialog);
	let mut shown = Vec::new();
	let mut update = move || {
		let Some(chat) = receiver::state(&url).and_then(|now| now.chat) else {
			return;
		};
		let last = shown.last().copied();
		fill(list, &mut shown, &chat.lines);
		// Refused: back in the box, to send again.
		let refused = chat.lines.iter().any(|l| l.name.is_empty() && last.is_some_and(|last| l.seq > last));
		if refused && text.get_value().is_empty() {
			text.set_value(&sent.take());
		}
	};
	update();
	timer.on_tick(move |_| update());
	timer.start(REFRESH_MS, false);
	let first = if name.get_value().is_empty() { name } else { text };
	first.set_focus();
	let token = WindowToken::new();
	let next = super::run(app, dialog, Action::TuneReceiver, first, &token);
	timer.stop();
	next
}
