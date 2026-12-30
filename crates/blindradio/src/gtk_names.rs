//! Names for lists, trees and sliders on Linux.
//!
//! wxGTK ties a label to the outer GTK widget of the control after it: the scrolled window round a
//! list or tree, the box round a slider. Focus goes to the widget inside, so Orca and Linda said
//! "list" or "slider 80" and never whose. An editable combo box has it the other way round: the
//! entry is named, the box and its button are not. As focus arrives, this gives the unnamed one the
//! text of the label created just before the control, the rule every window here already follows.

use std::ffi::{c_char, c_uint, c_ulong, c_void};
use std::ptr::null_mut;

type Widget = *mut c_void;

#[repr(C)]
struct GList {
	data: *mut c_void,
	next: *mut GList,
	prev: *mut GList,
}

#[link(name = "gtk-3")]
unsafe extern "C" {
	fn gtk_widget_get_type() -> usize;
	fn gtk_label_get_type() -> usize;
	fn gtk_box_get_type() -> usize;
	fn gtk_scrolled_window_get_type() -> usize;
	fn gtk_combo_box_get_type() -> usize;
	fn gtk_combo_box_get_has_entry(combo: Widget) -> i32;
	fn gtk_widget_get_parent(widget: Widget) -> Widget;
	fn gtk_widget_get_ancestor(widget: Widget, of: usize) -> Widget;
	fn gtk_widget_get_accessible(widget: Widget) -> *mut c_void;
	fn gtk_container_get_children(container: Widget) -> *mut GList;
	fn gtk_label_get_text(label: Widget) -> *const c_char;
}

#[link(name = "atk-1.0")]
unsafe extern "C" {
	fn atk_object_get_name(object: *mut c_void) -> *const c_char;
	fn atk_object_set_name(object: *mut c_void, name: *const c_char);
}

type Hook = unsafe extern "C" fn(*mut c_void, c_uint, *const c_void, *mut c_void) -> i32;

#[link(name = "gobject-2.0")]
unsafe extern "C" {
	fn g_type_check_instance_is_a(instance: *mut c_void, of: usize) -> i32;
	fn g_signal_lookup(name: *const c_char, of: usize) -> c_uint;
	fn g_signal_add_emission_hook(
		signal: c_uint,
		detail: u32,
		hook: Hook,
		data: *mut c_void,
		destroy: *mut c_void,
	) -> c_ulong;
	fn g_value_get_object(value: *const c_void) -> *mut c_void;
}

#[link(name = "glib-2.0")]
unsafe extern "C" {
	fn g_list_free(list: *mut GList);
}

/// Call once, on the main thread, after the first window exists.
pub fn install() {
	// SAFETY: GTK is running, so GtkWidget's class and its signals exist. The hook lives as long
	// as the process.
	unsafe {
		let signal = g_signal_lookup(c"focus-in-event".as_ptr(), gtk_widget_get_type());
		if signal != 0 {
			g_signal_add_emission_hook(signal, 0, focused, null_mut(), null_mut());
		}
	}
}

/// Runs before GTK tells screen readers about the focus.
unsafe extern "C" fn focused(
	_hint: *mut c_void,
	count: c_uint,
	values: *const c_void,
	_data: *mut c_void,
) -> i32 {
	// SAFETY: GObject passes the emitting widget as the first value, alive for the call.
	unsafe {
		if count > 0 {
			let widget = g_value_get_object(values);
			if !widget.is_null() {
				name(widget);
			}
		}
	}
	1
}

/// # Safety
/// `widget` is a live GtkWidget, on the main thread.
unsafe fn name(widget: Widget) {
	// SAFETY: every pointer comes from GTK for a live widget and is checked for null.
	unsafe {
		let combo = gtk_widget_get_ancestor(widget, gtk_combo_box_get_type());
		let (outer, unnamed) = if combo.is_null() {
			let parent = gtk_widget_get_parent(widget);
			if !is(parent, gtk_scrolled_window_get_type()) && !is(parent, gtk_box_get_type()) {
				return;
			}
			(parent, widget)
		} else if gtk_combo_box_get_has_entry(combo) != 0 {
			(combo, combo)
		} else {
			return;
		};
		let label = label_before(outer);
		let object = gtk_widget_get_accessible(unnamed);
		if label.is_null() || object.is_null() {
			return;
		}
		let (had, text) = (atk_object_get_name(object), gtk_label_get_text(label));
		if (had.is_null() || *had == 0) && !text.is_null() && *text != 0 {
			atk_object_set_name(object, text);
		}
	}
}

/// The label placed just before `outer` in its window, or null.
///
/// # Safety
/// As [`name`].
unsafe fn label_before(outer: Widget) -> Widget {
	// SAFETY: as in `name`; the list is GTK's copy and is freed here, its widgets are not.
	unsafe {
		let parent = gtk_widget_get_parent(outer);
		if parent.is_null() {
			return null_mut();
		}
		let children = gtk_container_get_children(parent);
		let (mut at, mut before) = (children, null_mut());
		while !at.is_null() && (*at).data != outer {
			before = (*at).data;
			at = (*at).next;
		}
		g_list_free(children);
		if is(before, gtk_label_get_type()) { before } else { null_mut() }
	}
}

/// # Safety
/// `widget` is null or a live GObject.
unsafe fn is(widget: Widget, of: usize) -> bool {
	// SAFETY: the caller's promise.
	unsafe { !widget.is_null() && g_type_check_instance_is_a(widget, of) != 0 }
}
