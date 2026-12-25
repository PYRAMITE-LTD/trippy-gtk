//! The table of hops.

use crate::columns::{self, Status};
use crate::session::Session;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gio, glib, pango};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::OnceLock;
use trippy_gtk_protocol::Hop;

/// The displayed content of a row.
#[derive(Debug, Default, PartialEq)]
struct Row {
    ttl: u8,
    in_round: bool,
    status: Option<Status>,
    cells: HashMap<char, String>,
}

#[derive(Default)]
pub struct RowObjectImp {
    row: RefCell<Row>,
}

#[glib::object_subclass]
impl ObjectSubclass for RowObjectImp {
    const NAME: &'static str = "TrippyHopRow";
    type Type = RowObject;
}

impl ObjectImpl for RowObjectImp {
    fn signals() -> &'static [glib::subclass::Signal] {
        static SIGNALS: OnceLock<Vec<glib::subclass::Signal>> = OnceLock::new();
        SIGNALS.get_or_init(|| vec![glib::subclass::Signal::builder("changed").build()])
    }
}

glib::wrapper! {
    pub struct RowObject(ObjectSubclass<RowObjectImp>);
}

impl RowObject {
    fn set(&self, row: Row) {
        if *self.imp().row.borrow() != row {
            self.imp().row.replace(row);
            self.emit_by_name::<()>("changed", &[]);
        }
    }
}

pub struct HopsTable {
    pub view: gtk::ColumnView,
    store: gio::ListStore,
    selection: gtk::SingleSelection,
    /// The codes of the visible columns.
    columns: RefCell<String>,
    /// Set while the selection is changed by the program instead of the user.
    updating: Rc<Cell<bool>>,
}

impl HopsTable {
    pub fn new(on_select: impl Fn(Option<u8>) + 'static) -> Self {
        let store = gio::ListStore::new::<RowObject>();
        let selection = gtk::SingleSelection::builder()
            .model(&store)
            .autoselect(false)
            .can_unselect(true)
            .build();
        selection.set_selected(gtk::INVALID_LIST_POSITION);
        let updating = Rc::new(Cell::new(false));
        selection.connect_selected_item_notify({
            let updating = updating.clone();
            move |selection| {
                if !updating.get() {
                    let row = selection.selected_item().and_downcast::<RowObject>();
                    on_select(row.map(|row| row.imp().row.borrow().ttl));
                }
            }
        });
        let view = gtk::ColumnView::builder()
            .model(&selection)
            .css_classes(["data-table", "hops"])
            .hexpand(true)
            .vexpand(true)
            .build();
        Self {
            view,
            store,
            selection,
            columns: RefCell::default(),
            updating,
        }
    }

    pub fn update(&self, hops: &[Hop], target_ttl: Option<u8>, session: &Session) {
        let settings = session.settings();
        if *self.columns.borrow() != settings.tui.tui_custom_columns {
            self.rebuild_columns(&settings.tui.tui_custom_columns);
        }
        let codes = self.columns.borrow();
        self.updating.set(true);
        let count = self.store.n_items() as usize;
        if count > hops.len() {
            self.store.splice(
                hops.len() as u32,
                (count - hops.len()) as u32,
                &[] as &[RowObject],
            );
        }
        for (index, hop) in hops.iter().enumerate() {
            let row = Row {
                ttl: hop.ttl,
                in_round: hop.in_round,
                status: Some(Status::of(hop, Some(hop.ttl) == target_ttl)),
                cells: codes
                    .chars()
                    .map(|code| (code, columns::cell(code, hop, session)))
                    .collect(),
            };
            match self.store.item(index as u32).and_downcast::<RowObject>() {
                Some(object) => object.set(row),
                None => {
                    let object: RowObject = glib::Object::new();
                    object.set(row);
                    self.store.append(&object);
                }
            }
        }
        self.updating.set(false);
    }

    /// Show the given hop as selected, without reporting it.
    pub fn select(&self, ttl: Option<u8>) {
        let position = ttl.and_then(|ttl| {
            (0..self.store.n_items()).find(|&i| {
                self.store
                    .item(i)
                    .and_downcast::<RowObject>()
                    .is_some_and(|row| row.imp().row.borrow().ttl == ttl)
            })
        });
        let position = position.unwrap_or(gtk::INVALID_LIST_POSITION);
        if self.selection.selected() != position {
            self.updating.set(true);
            self.selection.set_selected(position);
            self.updating.set(false);
        }
    }

    fn rebuild_columns(&self, codes: &str) {
        let old = self.view.columns();
        while let Some(column) = old.item(0).and_downcast::<gtk::ColumnViewColumn>() {
            self.view.remove_column(&column);
        }
        for column in codes.chars().filter_map(columns::find) {
            let is_host = column.code == 'o';
            let view_column = gtk::ColumnViewColumn::builder()
                .title(column.title)
                .factory(&cell_factory(column.code))
                .expand(is_host)
                .resizable(true)
                .build();
            self.view.append_column(&view_column);
        }
        self.columns.replace(codes.to_string());
    }
}

fn cell_factory(code: char) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(move |_, item| {
        let label = gtk::Label::builder().valign(gtk::Align::Start).build();
        match code {
            'o' => {
                label.set_xalign(0.0);
                label.set_ellipsize(pango::EllipsizeMode::End);
                label.set_width_chars(24);
            }
            't' => label.set_xalign(0.5),
            _ => {
                label.set_xalign(1.0);
                label.add_css_class("numeric");
            }
        }
        if let Some(item) = item.downcast_ref::<gtk::ListItem>() {
            item.set_child(Some(&label));
        }
    });
    let handlers = Rc::new(RefCell::new(HashMap::<
        gtk::ListItem,
        (RowObject, glib::SignalHandlerId),
    >::new()));
    factory.connect_bind({
        let handlers = handlers.clone();
        move |_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let (Some(row), Some(label)) = (
                item.item().and_downcast::<RowObject>(),
                item.child().and_downcast::<gtk::Label>(),
            ) else {
                return;
            };
            show_cell(&label, &row, code);
            let handler = row.connect_local("changed", false, {
                let (label, row) = (label.downgrade(), row.downgrade());
                move |_| {
                    if let (Some(label), Some(row)) = (label.upgrade(), row.upgrade()) {
                        show_cell(&label, &row, code);
                    }
                    None
                }
            });
            handlers.borrow_mut().insert(item.clone(), (row, handler));
        }
    });
    factory.connect_unbind(move |_, item| {
        if let Some(item) = item.downcast_ref::<gtk::ListItem>()
            && let Some((row, handler)) = handlers.borrow_mut().remove(item)
        {
            row.disconnect(handler);
        }
    });
    factory
}

fn show_cell(label: &gtk::Label, row: &RowObject, code: char) {
    let row = row.imp().row.borrow();
    let text = row.cells.get(&code).map_or("", String::as_str);
    if label.text() != text {
        label.set_text(text);
    }
    let mut classes = Vec::new();
    match (code, row.status) {
        ('t', Some(status)) => {
            classes.push(status.css_class());
            label.set_tooltip_text(Some(status.description()));
        }
        _ => {
            if !matches!(code, 'o' | 't') {
                classes.push("numeric");
            }
            if !row.in_round {
                classes.push("dim-label");
            }
            if code == 'o' {
                label.set_tooltip_text(Some(text));
            }
        }
    }
    label.set_css_classes(&classes);
}
