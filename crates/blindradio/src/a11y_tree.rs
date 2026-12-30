//! The tree control on Linux and macOS, where screen readers cannot read
//! wxTreeCtrl.
//!
//! wxGTK and wxOSX both draw wxTreeCtrl themselves, so Orca, Linda and
//! VoiceOver see an empty panel and arrowing through it says nothing
//! (macOS: issue #21, Browse silent with quick nav off). This keeps the
//! wxTreeCtrl calls the app makes but sits on wxDataViewTreeCtrl, which is
//! GTK's own tree view on Linux and a native outline view on macOS, read
//! like any other tree there. Windows keeps the native wxTreeCtrl.
//!
//! Differences it papers over:
//! - Every node is a container: one without children reads as a plain item,
//!   and a node can gain children later, which a data view leaf cannot.
//! - The hidden root is the data view's invisible root (`TreeItemId(0)`).
//! - Item data lives here, keyed by the control and the item.
//! - An item id is the data view node's address. The shim keeps the set of
//!   live nodes and ignores calls on any other id: a caller holding an id
//!   past its row's deletion must not reach freed memory (issue #21 crash,
//!   Expand on a rebuilt Browse row).
//! - wxDataViewTreeStore::InsertContainer puts the new row before
//!   `previous`, though its documentation says after; `insert_item` keeps
//!   the wxTreeCtrl meaning, after.
//! - Programmatic `select_item` reports the selection change, as wxTreeCtrl
//!   does on Windows; the data view may report only the user's moves.
//! - Left and Right collapse, expand and move between parent and child, and a
//!   typed letter jumps to the next item starting with it, as in a Windows
//!   tree; GTK's tree view uses Shift+arrows and a search box instead, and
//!   the macOS outline view leaves the letter jump out.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::rc::Rc;
use std::sync::Arc;

use wxdragon::event::{Event, EventType, WindowEvents, WxEvtHandler};
use wxdragon::ffi;
use wxdragon::keycode::{WXK_LEFT, WXK_RIGHT};
use wxdragon::prelude::*;
use wxdragon::widgets::dataview::{
	DataViewEventHandler, DataViewItem, DataViewTreeCtrl, DataViewTreeCtrlStyle,
	DataViewTreeEventHandler,
};

/// An item of the tree; the hidden root is 0.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct TreeItemId(usize);

impl TreeItemId {
	pub fn is_ok(&self) -> bool {
		true
	}
}

impl From<&TreeItemId> for u64 {
	fn from(item: &TreeItemId) -> Self {
		item.0 as u64
	}
}

/// Where `get_next_child` continues.
pub struct TreeIterationCookie(usize);

/// What a tree event handler receives.
pub struct TreeEvent {
	item: Option<TreeItemId>,
	/// The wx event behind it; none for a selection the shim reports.
	pub event: TreeEventSource,
}

impl TreeEvent {
	pub fn get_item(&self) -> Option<TreeItemId> {
		self.item.clone()
	}
}

pub struct TreeEventSource(Option<Event>);

impl TreeEventSource {
	pub fn skip(&self, skip: bool) {
		if let Some(event) = self.0 {
			event.skip(skip);
		}
	}
}

type Data = Arc<dyn Any + Send + Sync>;
type Handler = Rc<dyn Fn(TreeEvent)>;

#[derive(Default)]
struct Inner {
	data: RefCell<HashMap<usize, Data>>,
	/// Every node the shim made and has not deleted.
	live: RefCell<HashSet<usize>>,
	/// Parent -> the empty child that gives it an expander until real
	/// children arrive (`set_item_has_children`).
	placeholders: RefCell<HashMap<usize, usize>>,
	selection_handlers: RefCell<Vec<Handler>>,
	last_selection: Cell<usize>,
	/// Set while `go_to` steps through rows: only the last one is reported.
	moving: Cell<bool>,
}

thread_local! {
	static TREES: RefCell<HashMap<usize, Rc<Inner>>> = RefCell::new(HashMap::new());
}

#[cfg(target_os = "linux")]
const GDK_KEY_UP: u32 = 0xff52;
#[cfg(target_os = "linux")]
const GDK_KEY_DOWN: u32 = 0xff54;

#[cfg(target_os = "linux")]
#[link(name = "gtk-3")]
unsafe extern "C" {
	fn gtk_bin_get_child(bin: *mut c_void) -> *mut c_void;
	fn gtk_bindings_activate(object: *mut c_void, keyval: u32, modifiers: u32) -> i32;
	fn gtk_tree_view_set_enable_search(tree_view: *mut c_void, enable: i32);
	fn gtk_tree_view_get_model(tree_view: *mut c_void) -> *mut c_void;
	fn gtk_tree_model_get_iter_first(model: *mut c_void, iter: *mut GtkTreeIter) -> i32;
	fn gtk_tree_model_get_path(model: *mut c_void, iter: *mut GtkTreeIter) -> *mut c_void;
	fn gtk_tree_model_row_changed(model: *mut c_void, path: *mut c_void, iter: *mut GtkTreeIter);
	fn gtk_tree_path_free(path: *mut c_void);
}

#[cfg(target_os = "linux")]
#[repr(C)]
struct GtkTreeIter {
	stamp: i32,
	user_data: *mut c_void,
	user_data2: *mut c_void,
	user_data3: *mut c_void,
}

fn id_of(item: &DataViewItem) -> usize {
	item.get_id::<c_void>().map_or(0, |p| p as usize)
}

/// Where a row goes to land right after `previous` among `siblings`:
/// before the next sibling, or at the end (`Some(None)`). `None` when
/// `previous` is not among them.
fn slot_after(siblings: &[usize], previous: usize) -> Option<Option<usize>> {
	let at = siblings.iter().position(|s| *s == previous)?;
	Some(siblings.get(at + 1).copied())
}

pub struct TreeCtrlBuilder<'a> {
	parent: &'a dyn WxWidget,
	size: Option<Size>,
}

impl<'a> TreeCtrlBuilder<'a> {
	/// Every tree in the app hides its root, which is the data view's shape.
	pub fn with_style(self, _style: TreeCtrlStyle) -> Self {
		self
	}

	pub fn with_size(mut self, size: Size) -> Self {
		self.size = Some(size);
		self
	}

	pub fn build(self) -> TreeCtrl {
		let mut builder = DataViewTreeCtrl::builder(self.parent).with_style(
			DataViewTreeCtrlStyle::from_bits_retain(ffi::WXD_DV_NO_HEADER),
		);
		if let Some(size) = self.size {
			builder = builder.with_size(size);
		}
		let tree = TreeCtrl {
			ctrl: builder.build(),
		};
		// The shim's own type-ahead replaces GTK's search box, which takes
		// focus into a popup the screen reader reads as a stray edit field.
		#[cfg(target_os = "linux")]
		{
			let view = tree.view();
			if !view.is_null() {
				// SAFETY: a live GtkTreeView.
				unsafe { gtk_tree_view_set_enable_search(view, 0) };
			}
		}
		tree.bind_own_events();
		tree
	}
}

#[derive(Clone, Copy)]
pub struct TreeCtrl {
	ctrl: DataViewTreeCtrl,
}

impl WxWidget for TreeCtrl {
	fn handle_ptr(&self) -> *mut ffi::wxd_Window_t {
		self.ctrl.handle_ptr()
	}

	fn is_valid(&self) -> bool {
		self.ctrl.is_valid()
	}
}

impl WxEvtHandler for TreeCtrl {
	unsafe fn get_event_handler_ptr(&self) -> *mut ffi::wxd_EvtHandler_t {
		// SAFETY: forwarded to the control this wraps.
		unsafe { self.ctrl.get_event_handler_ptr() }
	}
}

impl WindowEvents for TreeCtrl {}

impl TreeCtrl {
	pub fn builder(parent: &dyn WxWidget) -> TreeCtrlBuilder<'_> {
		TreeCtrlBuilder { parent, size: None }
	}

	/// The GtkTreeView: a wxGTK data view's widget is a scrolled window
	/// holding it.
	#[cfg(target_os = "linux")]
	fn view(&self) -> *mut c_void {
		let widget = self.get_handle();
		if widget.is_null() {
			return widget;
		}
		// SAFETY: the data view's live GtkScrolledWindow.
		unsafe { gtk_bin_get_child(widget) }
	}

	fn inner(&self) -> Rc<Inner> {
		let key = self.handle_ptr() as usize;
		TREES.with(|trees| trees.borrow_mut().entry(key).or_default().clone())
	}

	/// The data view item for `id`: the root for 0, `None` once its row
	/// was deleted.
	fn item(&self, id: usize) -> Option<DataViewItem> {
		if id == 0 {
			return Some(DataViewItem::default());
		}
		if !self.inner().live.borrow().contains(&id) {
			return None;
		}
		// SAFETY: a node of this control that has not been deleted.
		Some(unsafe { DataViewItem::from_id_ptr(id as *const c_void) })
	}

	/// A live row, never the root.
	fn row(&self, id: usize) -> Option<DataViewItem> {
		if id == 0 {
			return None;
		}
		self.item(id)
	}

	/// Records a row the data view just made under `parent`.
	fn added(&self, parent: usize, item: DataViewItem) -> Option<TreeItemId> {
		let id = id_of(&item);
		if id == 0 {
			return None;
		}
		self.inner().live.borrow_mut().insert(id);
		self.drop_placeholder(parent);
		Some(TreeItemId(id))
	}

	fn bind_own_events(&self) {
		let key = self.handle_ptr() as usize;
		let me = *self;
		self.ctrl.on_selection_changed(move |e| {
			let id = e.get_item().map_or(0, |item| id_of(&item));
			me.report_selection(id);
		});
		self.ctrl
			.bind_internal(EventType::KEY_DOWN, move |e: Event| {
				if !me.navigate(&e) {
					e.skip(true);
				}
			});
		self.ctrl.bind_internal(EventType::CHAR, move |e: Event| {
			if !me.type_ahead(&e) {
				e.skip(true);
			}
		});
		self.ctrl
			.bind_internal(EventType::DESTROY, move |e: Event| {
				TREES.with(|trees| trees.borrow_mut().remove(&key));
				e.skip(true);
			});
	}

	// --- items ---

	pub fn add_root(
		&self,
		_text: &str,
		_image: Option<i32>,
		_selected: Option<i32>,
	) -> Option<TreeItemId> {
		Some(TreeItemId(0))
	}

	pub fn append_item(
		&self,
		parent: &TreeItemId,
		text: &str,
		_image: Option<i32>,
		_selected: Option<i32>,
	) -> Option<TreeItemId> {
		let item = self
			.ctrl
			.append_container(&self.item(parent.0)?, text, -1, -1);
		self.added(parent.0, item)
	}

	pub fn prepend_item(
		&self,
		parent: &TreeItemId,
		text: &str,
		_image: Option<i32>,
		_selected: Option<i32>,
	) -> Option<TreeItemId> {
		let item = self
			.ctrl
			.prepend_container(&self.item(parent.0)?, text, -1, -1);
		self.added(parent.0, item)
	}

	/// Inserts after `previous`, as wxTreeCtrl does.
	pub fn insert_item(
		&self,
		parent: &TreeItemId,
		previous: &TreeItemId,
		text: &str,
		_image: Option<i32>,
		_selected: Option<i32>,
	) -> Option<TreeItemId> {
		let at = self.item(parent.0)?;
		let item = match slot_after(&self.raw_children(parent.0), previous.0)? {
			Some(next) => self
				.ctrl
				.insert_container(&at, &self.item(next)?, text, -1, -1),
			None => self.ctrl.append_container(&at, text, -1, -1),
		};
		self.added(parent.0, item)
	}

	pub fn delete(&self, item: &TreeItemId) {
		if item.0 == 0 {
			return self.delete_all_items();
		}
		let Some(node) = self.item(item.0) else {
			return;
		};
		self.forget(item.0);
		self.ctrl.delete_item(&node);
	}

	pub fn delete_children(&self, item: &TreeItemId) {
		if item.0 == 0 {
			return self.delete_all_items();
		}
		let Some(node) = self.item(item.0) else {
			return;
		};
		for child in self.raw_children(item.0) {
			self.forget(child);
		}
		self.inner().placeholders.borrow_mut().remove(&item.0);
		self.ctrl.delete_children(&node);
	}

	pub fn delete_all_items(&self) {
		let inner = self.inner();
		inner.data.borrow_mut().clear();
		inner.live.borrow_mut().clear();
		inner.placeholders.borrow_mut().clear();
		inner.last_selection.set(0);
		self.ctrl.delete_all_items();
	}

	/// Drops the data of an item and everything below it.
	fn forget(&self, id: usize) {
		for child in self.raw_children(id) {
			self.forget(child);
		}
		let inner = self.inner();
		inner.data.borrow_mut().remove(&id);
		inner.live.borrow_mut().remove(&id);
		inner.placeholders.borrow_mut().remove(&id);
		if inner.last_selection.get() == id {
			inner.last_selection.set(0);
		}
	}

	pub fn get_item_text(&self, item: &TreeItemId) -> Option<String> {
		let node = self.row(item.0)?;
		Some(self.ctrl.get_item_text(&node))
	}

	pub fn set_item_text(&self, item: &TreeItemId, text: &str) {
		if let Some(node) = self.row(item.0) {
			self.ctrl.set_item_text(&node, text);
			#[cfg(target_os = "linux")]
			self.row_changed(item.0);
		}
	}

	/// wx only repaints a row whose text changed. Screen readers kept the old text, so the first
	/// station of a folder stayed "Loading" for a reader that had read that row.
	#[cfg(target_os = "linux")]
	fn row_changed(&self, id: usize) {
		let view = self.view();
		if view.is_null() {
			return;
		}
		let none = std::ptr::null_mut();
		let mut iter = GtkTreeIter { stamp: 0, user_data: none, user_data2: none, user_data3: none };
		// SAFETY: `view` is the live GtkTreeView and `id` a live row (`set_item_text` checked). The
		// first iterator gives the model's stamp; wx keeps the item in `user_data`, as its own
		// wxGtkDataViewModelNotifier::ItemChanged does.
		unsafe {
			let model = gtk_tree_view_get_model(view);
			if model.is_null() || gtk_tree_model_get_iter_first(model, &mut iter) == 0 {
				return;
			}
			iter.user_data = id as *mut c_void;
			let path = gtk_tree_model_get_path(model, &mut iter);
			if !path.is_null() {
				gtk_tree_model_row_changed(model, path, &mut iter);
				gtk_tree_path_free(path);
			}
		}
	}

	pub fn get_custom_data_direct(&self, item: &TreeItemId) -> Option<Data> {
		self.inner().data.borrow().get(&item.0).cloned()
	}

	pub fn set_custom_data_direct<T: Any + Send + Sync + 'static>(
		&self,
		item: &TreeItemId,
		data: T,
	) -> u64 {
		if self.item(item.0).is_some() {
			self.inner()
				.data
				.borrow_mut()
				.insert(item.0, Arc::new(data));
		}
		item.0 as u64
	}

	// --- structure ---

	/// Children including a placeholder.
	fn raw_children(&self, id: usize) -> Vec<usize> {
		let Some(parent) = self.item(id) else {
			return Vec::new();
		};
		(0..self.ctrl.get_child_count(&parent))
			.map(|pos| id_of(&self.ctrl.get_nth_child(&parent, pos)))
			.filter(|child| *child != 0)
			.collect()
	}

	fn children(&self, id: usize) -> Vec<usize> {
		let placeholder = self.inner().placeholders.borrow().get(&id).copied();
		let mut children = self.raw_children(id);
		children.retain(|child| Some(*child) != placeholder);
		children
	}

	pub fn get_item_parent(&self, item: &TreeItemId) -> Option<TreeItemId> {
		let node = self.row(item.0)?;
		Some(TreeItemId(id_of(&self.ctrl.get_item_parent(&node))))
	}

	pub fn get_first_child(&self, item: &TreeItemId) -> Option<(TreeItemId, TreeIterationCookie)> {
		let first = *self.children(item.0).first()?;
		Some((TreeItemId(first), TreeIterationCookie(1)))
	}

	pub fn get_next_child(
		&self,
		item: &TreeItemId,
		cookie: &mut TreeIterationCookie,
	) -> Option<TreeItemId> {
		let next = *self.children(item.0).get(cookie.0)?;
		cookie.0 += 1;
		Some(TreeItemId(next))
	}

	fn sibling(&self, item: &TreeItemId, step: isize) -> Option<TreeItemId> {
		let parent = self.get_item_parent(item)?;
		let siblings = self.children(parent.0);
		let at = siblings.iter().position(|s| *s == item.0)?;
		let to = at.checked_add_signed(step)?;
		siblings.get(to).map(|s| TreeItemId(*s))
	}

	pub fn get_next_sibling(&self, item: &TreeItemId) -> Option<TreeItemId> {
		self.sibling(item, 1)
	}

	pub fn get_prev_sibling(&self, item: &TreeItemId) -> Option<TreeItemId> {
		self.sibling(item, -1)
	}

	pub fn item_has_children(&self, item: &TreeItemId) -> bool {
		!self.raw_children(item.0).is_empty()
	}

	/// Gives an item an expander before its children exist, for trees that
	/// fill a branch when it is expanded.
	pub fn set_item_has_children(&self, item: &TreeItemId, has: bool) {
		let Some(node) = self.row(item.0) else {
			return;
		};
		if !has {
			self.drop_placeholder(item.0);
		} else if self.raw_children(item.0).is_empty() {
			let placeholder = id_of(&self.ctrl.append_container(&node, "", -1, -1));
			if placeholder != 0 {
				let inner = self.inner();
				inner.live.borrow_mut().insert(placeholder);
				inner.placeholders.borrow_mut().insert(item.0, placeholder);
			}
		}
	}

	fn drop_placeholder(&self, parent: usize) {
		let placeholder = self.inner().placeholders.borrow_mut().remove(&parent);
		if let Some(node) = placeholder.and_then(|p| self.item(p)) {
			self.inner().live.borrow_mut().remove(&id_of(&node));
			self.ctrl.delete_item(&node);
		}
	}

	// --- expansion ---

	pub fn expand(&self, item: &TreeItemId) {
		if let Some(node) = self.row(item.0) {
			self.ctrl.expand(&node);
		}
	}

	pub fn collapse(&self, item: &TreeItemId) {
		if let Some(node) = self.row(item.0) {
			self.ctrl.collapse(&node);
		}
	}

	pub fn is_expanded(&self, item: &TreeItemId) -> bool {
		item.0 == 0
			|| self
				.item(item.0)
				.is_some_and(|node| self.ctrl.is_expanded(&node))
	}

	pub fn toggle(&self, item: &TreeItemId) {
		if self.is_expanded(item) {
			self.collapse(item);
		} else {
			self.expand(item);
		}
	}

	// --- selection and focus ---

	pub fn get_selection(&self) -> Option<TreeItemId> {
		let id = id_of(&self.ctrl.get_selection()?);
		(id != 0 && !self.is_placeholder(id)).then_some(TreeItemId(id))
	}

	pub fn get_focused_item(&self) -> Option<TreeItemId> {
		// SAFETY: the control is a wxDataViewCtrl.
		let raw = unsafe { ffi::wxd_DataViewCtrl_GetCurrentItem(self.handle_ptr()) };
		if raw.is_null() {
			return None;
		}
		// SAFETY: a freshly returned item this call now owns.
		let item = unsafe { DataViewItem::from_raw(raw) };
		let id = id_of(&item);
		(id != 0).then_some(TreeItemId(id))
	}

	/// Moves the cursor. While the tree has focus the move is made the way
	/// a key press would, so a screen reader announces the row, as it does
	/// for a native tree on Windows.
	pub fn set_focused_item(&self, item: &TreeItemId) {
		let Some(node) = self.row(item.0) else {
			return;
		};
		if self.has_focus() {
			self.go_to(item.0);
		} else {
			// SAFETY: the control is a wxDataViewCtrl and the item a live one of its own.
			unsafe { ffi::wxd_DataViewCtrl_SetCurrentItem(self.handle_ptr(), *node) };
		}
	}

	pub fn select_item(&self, item: &TreeItemId) {
		let Some(node) = self.row(item.0) else {
			return;
		};
		self.ctrl.select(&node);
		self.report_selection(item.0);
	}

	pub fn unselect_all(&self) {
		// SAFETY: the control is a wxDataViewCtrl.
		unsafe { ffi::wxd_DataViewCtrl_UnselectAll(self.handle_ptr()) };
		self.inner().last_selection.set(0);
	}

	pub fn ensure_visible(&self, item: &TreeItemId) {
		if let Some(node) = self.row(item.0) {
			self.ctrl.ensure_visible(&node);
		}
	}

	fn is_placeholder(&self, id: usize) -> bool {
		self.inner()
			.placeholders
			.borrow()
			.values()
			.any(|p| *p == id)
	}

	/// Moves the cursor and selection to `id` with GTK's own Up or Down key
	/// binding, once per row on the way. Screen readers hear a cursor move
	/// only when a key binding makes it, and the binding starts from the row
	/// GTK last moved to itself: wx's SetCurrentItem is silent and ignored.
	#[cfg(target_os = "linux")]
	fn go_to(&self, id: usize) {
		let mut rows = Vec::new();
		self.visible(0, &mut rows);
		let target = rows.iter().position(|r| *r == id);
		let here = self
			.current()
			.and_then(|c| rows.iter().position(|r| *r == c));
		let (Some(target), Some(here)) = (target, here) else {
			return self.select_item(&TreeItemId(id));
		};
		let key = if target > here {
			GDK_KEY_DOWN
		} else {
			GDK_KEY_UP
		};
		let view = self.view();
		if view.is_null() {
			return;
		}
		let inner = self.inner();
		inner.moving.set(true);
		for _ in 0..target.abs_diff(here) {
			// SAFETY: a live GtkTreeView.
			unsafe { gtk_bindings_activate(view, key, 0) };
		}
		inner.moving.set(false);
		self.report_selection(id);
	}

	/// Moves the cursor and selection to `id`. Unlike GTK, the macOS
	/// outline view takes the control's own current-item and selection
	/// calls and VoiceOver follows the selected row, so no key binding
	/// has to be replayed row by row.
	#[cfg(target_os = "macos")]
	fn go_to(&self, id: usize) {
		let Some(item) = self.row(id) else {
			return;
		};
		// SAFETY: the control is a wxDataViewCtrl and the item a live one of its own.
		unsafe { ffi::wxd_DataViewCtrl_SetCurrentItem(self.handle_ptr(), *item) };
		self.ctrl.select(&item);
		self.ctrl.ensure_visible(&item);
		self.report_selection(id);
	}

	/// Runs the selection handlers once per change, for both the user's
	/// moves and `select_item`.
	fn report_selection(&self, id: usize) {
		let inner = self.inner();
		if id == 0
			|| inner.moving.get()
			|| self.is_placeholder(id)
			|| inner.last_selection.replace(id) == id
		{
			return;
		}
		let handlers = inner.selection_handlers.borrow().clone();
		for handler in handlers {
			handler(TreeEvent {
				item: Some(TreeItemId(id)),
				event: TreeEventSource(None),
			});
		}
	}

	// --- keyboard ---

	fn current(&self) -> Option<usize> {
		self.get_focused_item()
			.or_else(|| self.get_selection())
			.map(|i| i.0)
	}

	/// Windows tree arrows: Right expands, then enters the branch; Left
	/// collapses, then goes up to the parent.
	fn navigate(&self, e: &Event) -> bool {
		if e.control_down() || e.alt_down() || e.shift_down() {
			return false;
		}
		let Some(code) = e.get_key_code() else {
			return false;
		};
		if code != WXK_RIGHT && code != WXK_LEFT {
			return false;
		}
		let Some(id) = self.current() else {
			return false;
		};
		let item = TreeItemId(id);
		if code == WXK_RIGHT {
			if !self.item_has_children(&item) {
				return true;
			}
			if !self.is_expanded(&item) {
				self.expand(&item);
			} else if let Some(&first) = self.children(id).first() {
				self.go_to(first);
			}
		} else if self.item_has_children(&item) && self.is_expanded(&item) {
			self.collapse(&item);
		} else if let Some(parent) = self.get_item_parent(&item).filter(|p| p.0 != 0) {
			self.go_to(parent.0);
		}
		true
	}

	/// The rows a user can arrow to, in order.
	fn visible(&self, id: usize, out: &mut Vec<usize>) {
		for child in self.children(id) {
			out.push(child);
			if self.is_expanded(&TreeItemId(child)) {
				self.visible(child, out);
			}
		}
	}

	/// A typed character jumps to the next row starting with it, wrapping.
	fn type_ahead(&self, e: &Event) -> bool {
		if e.control_down() || e.alt_down() {
			return false;
		}
		let Some(typed) = e
			.get_unicode_key()
			.and_then(|c| char::from_u32(c as u32))
			.filter(|c| !c.is_control() && *c != ' ')
		else {
			return false;
		};
		let typed: String = typed.to_lowercase().collect();
		let mut rows = Vec::new();
		self.visible(0, &mut rows);
		let start = self
			.current()
			.and_then(|id| rows.iter().position(|r| *r == id))
			.map_or(0, |at| at + 1);
		let hit = rows[start..]
			.iter()
			.chain(&rows[..start])
			.find(|r| {
				self.get_item_text(&TreeItemId(**r))
					.unwrap_or_default()
					.trim_start()
					.to_lowercase()
					.starts_with(&typed)
			})
			.copied();
		if let Some(hit) = hit {
			self.go_to(hit);
		}
		true
	}

	// --- events ---

	pub fn on_selection_changed<F: Fn(TreeEvent) + 'static>(&self, callback: F) {
		self.inner()
			.selection_handlers
			.borrow_mut()
			.push(Rc::new(callback));
	}

	pub fn on_item_activated<F: Fn(TreeEvent) + 'static>(&self, callback: F) {
		self.ctrl.on_item_activated(move |e| {
			callback(TreeEvent {
				item: e.get_item().map(|i| TreeItemId(id_of(&i))),
				event: TreeEventSource(Some(e.event)),
			})
		});
	}

	pub fn on_item_expanding<F: Fn(TreeEvent) + 'static>(&self, callback: F) {
		self.ctrl.on_item_expanding(move |e| {
			callback(TreeEvent {
				item: e.get_item().map(|i| TreeItemId(id_of(&i))),
				event: TreeEventSource(Some(e.event)),
			})
		});
	}

	pub fn on_item_collapsed<F: Fn(TreeEvent) + 'static>(&self, callback: F) {
		self.ctrl.on_item_collapsed(move |e| {
			callback(TreeEvent {
				item: e.get_item().map(|i| TreeItemId(id_of(&i))),
				event: TreeEventSource(Some(e.event)),
			})
		});
	}
}

#[cfg(test)]
mod tests {
	use super::slot_after;

	#[test]
	fn insert_lands_after_previous() {
		// Before the next sibling: wx puts the row before the item it gets.
		assert_eq!(slot_after(&[10, 20, 30], 10), Some(Some(20)));
		// After the last: appended.
		assert_eq!(slot_after(&[10, 20, 30], 30), Some(None));
		// Not a child of this parent (deleted, or elsewhere): no insert.
		assert_eq!(slot_after(&[10, 20], 99), None);
		assert_eq!(slot_after(&[], 10), None);
	}
}
