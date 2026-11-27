// SPDX-License-Identifier: GPL-3.0-or-later

//! Library and search, rendered as a virtualized grid.
//!
//! Only the rows around the viewport own card widgets. A library with
//! thousands of games therefore keeps a constant number of textures alive and
//! starts instantly, while navigation remains completely predictable because
//! the column count is known from the card width.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;

use launcherx_core::i18n::{self, Lang};

use crate::app::Filter;
use crate::gamepad::Direction;

use super::cards::Card;
use super::{BigPicture, BpSize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum BrowserMode {
    Library,
    Search,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SortMode {
    Title,
    LastPlayed,
    Added,
}

impl SortMode {
    fn next(self) -> Self {
        match self {
            SortMode::Title => SortMode::LastPlayed,
            SortMode::LastPlayed => SortMode::Added,
            SortMode::Added => SortMode::Title,
        }
    }

    fn label(self) -> &'static str {
        match self {
            SortMode::Title => "bp_sort_title",
            SortMode::LastPlayed => "bp_sort_recent",
            SortMode::Added => "bp_sort_added",
        }
    }
}

const ROW_GAP: i32 = 16;
const CARD_GAP: i32 = 10;
/// Room inside the scroller for the focus outline painted outside each card.
const GRID_EDGE: i32 = 6;
const PREFETCH_ROWS: usize = 2;

pub(crate) struct Browser {
    pub(crate) page: gtk::Box,
    title: gtk::Label,
    count: gtk::Label,
    search: gtk::SearchEntry,
    sort_button: gtk::Button,
    chips: [gtk::ToggleButton; 5],
    chips_row: gtk::Box,
    updating_chips: Cell<bool>,
    scroller: gtk::ScrolledWindow,
    rows_box: gtk::Box,
    empty: gtk::Label,
    grid_stack: gtk::Stack,
    mode: Cell<BrowserMode>,
    filter: Cell<Filter>,
    sort: Cell<SortMode>,
    query: RefCell<String>,
    queries: RefCell<HashMap<BrowserMode, String>>,
    suppress_search: Cell<bool>,
    search_source: RefCell<Option<glib::SourceId>>,
    items: RefCell<Vec<String>>,
    selected: Cell<usize>,
    selected_by_mode: RefCell<HashMap<BrowserMode, String>>,
    cols: Cell<i32>,
    card_w: Cell<i32>,
    card_h: Cell<i32>,
    cover_w: Cell<i32>,
    cover_h: Cell<i32>,
    rows: RefCell<Vec<gtk::Box>>,
    rendered: RefCell<HashMap<usize, Vec<Rc<Card>>>>,
    pool: RefCell<Vec<Rc<Card>>>,
    last_range: Cell<(usize, usize)>,
    render_source: RefCell<Option<glib::SourceId>>,
    scroll_token: Cell<u64>,
    dirty: Cell<bool>,
    weak_bp: RefCell<Option<std::rc::Weak<BigPicture>>>,
}

impl Browser {
    pub(crate) fn new(lang: Lang) -> Self {
        let page = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .hexpand(true)
            .vexpand(true)
            .build();

        let header = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .css_classes(["bp-browser-header"])
            .build();
        let title_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(4)
            .valign(gtk::Align::Center)
            .build();
        let title = gtk::Label::builder()
            .label(i18n::tr(lang, "bp_library"))
            .xalign(0.0)
            .css_classes(["bp-browser-title"])
            .build();
        let count = gtk::Label::builder()
            .label("")
            .xalign(0.0)
            .css_classes(["bp-count"])
            .build();
        let spacer = gtk::Box::builder().hexpand(true).build();
        let search = gtk::SearchEntry::builder()
            .placeholder_text(i18n::tr(lang, "bp_search_placeholder"))
            .width_chars(26)
            .css_classes(["bp-search"])
            .build();
        let sort_button = gtk::Button::builder()
            .label(i18n::tr(lang, "bp_sort_title"))
            .tooltip_text(i18n::tr(lang, "bp_sort"))
            .css_classes(["flat", "bp-sort-button"])
            .build();
        title_row.append(&title);
        title_row.append(&count);
        title_row.append(&spacer);
        title_row.append(&search);
        title_row.append(&sort_button);
        header.append(&title_row);

        let chips_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .css_classes(["bp-chips"])
            .build();
        let chip_labels = [
            i18n::tr(lang, "bp_all"),
            i18n::tr(lang, "steam"),
            i18n::tr(lang, "epic"),
            i18n::tr(lang, "local"),
            i18n::tr(lang, "online_fix"),
        ];
        let chips: [gtk::ToggleButton; 5] = std::array::from_fn(|index| {
            let chip = gtk::ToggleButton::builder()
                .label(chip_labels[index])
                .css_classes(["bp-chip"])
                .build();
            chips_row.append(&chip);
            chip
        });
        header.append(&chips_row);
        page.append(&header);

        let rows_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(ROW_GAP)
            .halign(gtk::Align::Fill)
            .valign(gtk::Align::Start)
            .vexpand(false)
            .margin_start(GRID_EDGE)
            .margin_end(GRID_EDGE)
            .margin_top(4)
            .margin_bottom(12)
            .build();
        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::External)
            .hexpand(true)
            .vexpand(true)
            .child(&rows_box)
            .build();

        let empty = gtk::Label::builder()
            .label("")
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .justify(gtk::Justification::Center)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .hexpand(true)
            .vexpand(true)
            .css_classes(["bp-empty"])
            .build();
        let empty_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .hexpand(true)
            .vexpand(true)
            .build();
        empty_box.append(&empty);

        let grid_stack = gtk::Stack::builder()
            .hexpand(true)
            .vexpand(true)
            .transition_type(gtk::StackTransitionType::Crossfade)
            .transition_duration(320)
            .build();
        grid_stack.add_named(&scroller, Some("results"));
        grid_stack.add_named(&empty_box, Some("empty"));
        page.append(&grid_stack);

        Self {
            page,
            title,
            count,
            search,
            sort_button,
            chips,
            chips_row,
            updating_chips: Cell::new(false),
            scroller,
            rows_box,
            empty,
            grid_stack,
            mode: Cell::new(BrowserMode::Library),
            filter: Cell::new(Filter::All),
            sort: Cell::new(SortMode::Title),
            query: RefCell::new(String::new()),
            queries: RefCell::new(HashMap::new()),
            suppress_search: Cell::new(false),
            search_source: RefCell::new(None),
            items: RefCell::new(Vec::new()),
            selected: Cell::new(0),
            selected_by_mode: RefCell::new(HashMap::new()),
            cols: Cell::new(0),
            card_w: Cell::new(220),
            card_h: Cell::new(350),
            cover_w: Cell::new(198),
            cover_h: Cell::new(297),
            rows: RefCell::new(Vec::new()),
            rendered: RefCell::new(HashMap::new()),
            pool: RefCell::new(Vec::new()),
            last_range: Cell::new((usize::MAX, usize::MAX)),
            render_source: RefCell::new(None),
            scroll_token: Cell::new(0),
            dirty: Cell::new(true),
            weak_bp: RefCell::new(None),
        }
    }

    pub(crate) fn connect(&self, bp: &Rc<BigPicture>) {
        *self.weak_bp.borrow_mut() = Some(Rc::downgrade(bp));
        // The grid tracks the real content width, not only the card metrics,
        // so covers keep filling both edges while the window is resized.
        let weak = Rc::downgrade(bp);
        self.scroller
            .connect_notify_local(Some("width"), move |_, _| {
                if let Some(bp) = weak.upgrade()
                    && bp.browser.scroller.width() > 1
                {
                    bp.browser.layout_changed(&bp);
                }
            });
        let weak = Rc::downgrade(bp);
        self.search.connect_search_changed(move |entry| {
            let Some(bp) = weak.upgrade() else {
                return;
            };
            if bp.browser.suppress_search.get() {
                return;
            }
            if let Some(source) = bp.browser.search_source.borrow_mut().take() {
                source.remove();
            }
            let weak = Rc::downgrade(&bp);
            let entry = entry.clone();
            let source = glib::timeout_add_local_once(Duration::from_millis(140), move || {
                let Some(bp) = weak.upgrade() else {
                    return;
                };
                bp.browser.search_source.borrow_mut().take();
                *bp.browser.query.borrow_mut() = entry.text().to_string();
                let mode = bp.browser.mode.get();
                bp.browser
                    .queries
                    .borrow_mut()
                    .insert(mode, entry.text().to_string());
                bp.browser.refresh_items(&bp);
            });
            *bp.browser.search_source.borrow_mut() = Some(source);
        });

        let weak = Rc::downgrade(bp);
        self.search.connect_activate(move |_| {
            if let Some(bp) = weak.upgrade() {
                bp.browser.focus_results(&bp);
            }
        });

        let weak = Rc::downgrade(bp);
        self.sort_button.connect_clicked(move |_| {
            if let Some(bp) = weak.upgrade() {
                bp.browser.cycle_sort(&bp);
            }
        });

        for (index, chip) in self.chips.iter().enumerate() {
            let weak = Rc::downgrade(bp);
            chip.connect_clicked(move |_| {
                let Some(bp) = weak.upgrade() else {
                    return;
                };
                if bp.browser.updating_chips.get() {
                    return;
                }
                let filters = [
                    Filter::All,
                    Filter::Steam,
                    Filter::Epic,
                    Filter::Local,
                    Filter::Fixed,
                ];
                bp.browser.filter.set(filters[index]);
                bp.browser.update_chips();
                bp.browser.refresh_items(&bp);
                bp.browser.focus_results(&bp);
            });
        }

        let weak = Rc::downgrade(bp);
        let retune = Rc::new(move || {
            let Some(bp) = weak.upgrade() else {
                return;
            };
            if bp.browser.render_source.borrow().is_some() {
                return;
            }
            let weak = Rc::downgrade(&bp);
            let source = glib::timeout_add_local_once(Duration::from_millis(16), move || {
                let Some(bp) = weak.upgrade() else {
                    return;
                };
                bp.browser.render_source.borrow_mut().take();
                bp.browser.render_visible(&bp, false);
            });
            *bp.browser.render_source.borrow_mut() = Some(source);
        });
        let retune_scroll = retune.clone();
        self.scroller
            .vadjustment()
            .connect_value_changed(move |_| retune_scroll());
        let retune_map = retune.clone();
        self.scroller.connect_map(move |_| retune_map());
        let retune_height = retune.clone();
        self.scroller
            .connect_notify_local(Some("height"), move |_, _| retune_height());

        self.update_chips();
        self.sort_button
            .set_label(i18n::tr(bp.lang(), SortMode::Title.label()));
    }

    pub(crate) fn mark_dirty(&self) {
        self.dirty.set(true);
    }

    /// Keeps the results/empty crossfade in step with the reduced-motion switch.
    pub(crate) fn set_motion(&self, reduce: bool) {
        self.grid_stack.set_transition_type(if reduce {
            gtk::StackTransitionType::None
        } else {
            gtk::StackTransitionType::Crossfade
        });
        self.grid_stack
            .set_transition_duration(if reduce { 0 } else { 320 });
    }

    pub(crate) fn set_mode(&self, bp: &Rc<BigPicture>, mode: BrowserMode) {
        let changed = self.mode.get() != mode;
        if changed {
            let previous = self.mode.get();
            let current_query = self.query.borrow().clone();
            self.queries.borrow_mut().insert(previous, current_query);
            let next_query = self
                .queries
                .borrow()
                .get(&mode)
                .cloned()
                .unwrap_or_default();
            self.suppress_search.set(true);
            self.search.set_text(&next_query);
            self.suppress_search.set(false);
            *self.query.borrow_mut() = next_query;
        }
        self.mode.set(mode);
        // Source filters belong to the full library only.
        self.chips_row.set_visible(mode == BrowserMode::Library);
        self.title.set_label(match mode {
            BrowserMode::Library => i18n::tr(bp.lang(), "bp_library"),
            BrowserMode::Search => i18n::tr(bp.lang(), "bp_search"),
        });
        self.sort_button
            .set_label(i18n::tr(bp.lang(), self.sort.get().label()));
        if changed || self.dirty.get() {
            self.refresh_items(bp);
        }
    }

    pub(crate) fn refresh_items(&self, bp: &Rc<BigPicture>) {
        self.dirty.set(false);
        let previous_id = self.selected_id();
        let needle = self.query.borrow().trim().to_lowercase();
        let mode = self.mode.get();
        let filter = if mode == BrowserMode::Library {
            self.filter.get()
        } else {
            Filter::All
        };
        let mut items: Vec<(String, String, i64, i64)> = {
            let state = bp.ui.state.borrow();
            state
                .library
                .games()
                .iter()
                .filter(|game| !game.hidden)
                .filter(|game| match filter {
                    Filter::All => true,
                    Filter::Steam => game.source == launcherx_core::model::Source::Steam,
                    Filter::Epic => game.source == launcherx_core::model::Source::Epic,
                    Filter::Local => game.source == launcherx_core::model::Source::Local,
                    Filter::Fixed => game.online_fix,
                })
                .filter(|game| {
                    needle.is_empty()
                        || game.name.to_lowercase().contains(&needle)
                        || game.search_title().to_lowercase().contains(&needle)
                })
                .map(|game| {
                    (
                        game.id.clone(),
                        game.name.to_lowercase(),
                        game.last_played,
                        game.added,
                    )
                })
                .collect()
        };
        match self.sort.get() {
            SortMode::Title => items.sort_by(|a, b| a.1.cmp(&b.1)),
            SortMode::LastPlayed => items.sort_by(|a, b| {
                b.2.cmp(&a.2)
                    .then_with(|| b.3.cmp(&a.3))
                    .then_with(|| a.1.cmp(&b.1))
            }),
            SortMode::Added => items.sort_by(|a, b| b.3.cmp(&a.3).then_with(|| a.1.cmp(&b.1))),
        }
        let ids: Vec<String> = items.into_iter().map(|item| item.0).collect();
        let total = ids.len();
        *self.items.borrow_mut() = ids;

        let empty_key = if bp.ui.state.borrow().library.games().is_empty() {
            "bp_empty_library"
        } else if mode == BrowserMode::Search && needle.is_empty() {
            "bp_search_prompt"
        } else {
            "no_matches"
        };
        self.empty.set_label(i18n::tr(bp.lang(), empty_key));
        if total == 0 {
            self.count.set_label("");
            self.grid_stack.set_visible_child_name("empty");
            self.unrender_all();
            self.rebuild_rows(bp, 0);
            bp.clear_background();
            return;
        }
        self.grid_stack.set_visible_child_name("results");
        self.count.set_label(&format!(
            "{} {}",
            total,
            i18n::tr(bp.lang(), "bp_game_count")
        ));
        self.rebuild_rows(bp, total);

        let selected = previous_id
            .as_deref()
            .and_then(|id| self.items.borrow().iter().position(|item| item == id))
            .unwrap_or(0)
            .min(total - 1);
        self.select_index(bp, selected, false);
    }

    fn rebuild_rows(&self, bp: &Rc<BigPicture>, total: usize) {
        self.unrender_all();
        let size = bp.size.get();
        let (cols, cover_w, cover_h, slot_w, slot_h, gap) = self.grid_metrics(bp, size);
        self.cols.set(cols);
        self.card_w.set(slot_w);
        self.card_h.set(slot_h);
        self.cover_w.set(cover_w);
        self.cover_h.set(cover_h);
        let rows_needed = total.div_ceil(cols.max(1) as usize);

        for child in self.rows.borrow_mut().drain(..) {
            self.rows_box.remove(&child);
        }
        self.last_range.set((usize::MAX, usize::MAX));
        if rows_needed == 0 {
            return;
        }
        let row_width = cols * slot_w + (cols.saturating_sub(1)) * gap;
        for _ in 0..rows_needed {
            let row = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(gap)
                .halign(gtk::Align::Start)
                .valign(gtk::Align::Start)
                .width_request(row_width)
                .height_request(slot_h)
                .build();
            self.rows_box.append(&row);
            self.rows.borrow_mut().push(row);
        }
    }

    /// Fits the grid to the exact content width: the column count follows the
    /// preferred cover size, then the covers grow or shrink so the row touches
    /// both content edges.
    fn grid_metrics(&self, bp: &Rc<BigPicture>, size: BpSize) -> (i32, i32, i32, i32, i32, i32) {
        let window_width = bp.ui.window.width();
        // Always derive the grid from the shared content axis. Using the
        // scroller width here creates a feedback loop: the row raises the
        // page minimum width, the page grows, the row grows again.
        let available = (window_width as f64 - 2.0 * super::home::content_padding(window_width))
            .round()
            .max(320.0) as i32
            - 2 * GRID_EDGE;
        let available_f = available.max(320) as f64;
        let target = (size.grid_w as f64).max(96.0);
        let cols = (((available_f + CARD_GAP as f64) / (target + CARD_GAP as f64)).floor() as i32)
            .clamp(1, 12);
        let gap_total = (cols.saturating_sub(1)) as f64 * CARD_GAP as f64;
        // Covers fill the content axis exactly: the visible artwork is the cell.
        let slot_w = ((available_f - gap_total) / cols as f64).floor() as i32;
        let cover_w = slot_w.max(84);
        let cover_h = (cover_w as f64 * 1.5).floor() as i32;
        let slot_h = cover_h;
        // Spread the rounding remainder into the gaps so the last cover ends
        // exactly on the right content edge.
        let extra = available - (cols * slot_w + (cols.saturating_sub(1)) * CARD_GAP);
        let gap = if cols > 1 {
            (CARD_GAP as f64 + extra as f64 / (cols - 1) as f64)
                .round()
                .max(CARD_GAP as f64) as i32
        } else {
            0
        };
        (cols, cover_w, cover_h, slot_w, slot_h, gap)
    }

    pub(crate) fn layout_changed(&self, bp: &Rc<BigPicture>) {
        let size = bp.size.get();
        let (cols, cover_w, cover_h, slot_w, slot_h, _) = self.grid_metrics(bp, size);
        if cols == self.cols.get()
            && cover_w == self.cover_w.get()
            && cover_h == self.cover_h.get()
            && slot_w == self.card_w.get()
            && slot_h == self.card_h.get()
        {
            return;
        }
        let selected = self.selected_id();
        self.rebuild_rows(bp, self.items.borrow().len());
        if let Some(id) = selected
            && let Some(index) = self.items.borrow().iter().position(|item| item == &id)
        {
            self.select_index(bp, index, false);
        }
        self.render_visible(bp, true);
    }

    pub(crate) fn navigate(&self, bp: &Rc<BigPicture>, direction: Direction) {
        if self.items.borrow().is_empty() {
            return;
        }
        if self.text_focused() {
            if direction == Direction::Down {
                self.focus_results(bp);
            }
            return;
        }
        let cols = self.cols.get().max(1);
        let index = self.selected.get();
        let col = index % cols as usize;
        let next = match direction {
            Direction::Left if col > 0 => Some(index - 1),
            Direction::Right
                if col + 1 < cols as usize && index + 1 < self.items.borrow().len() =>
            {
                Some(index + 1)
            }
            Direction::Up if index >= cols as usize => Some(index - cols as usize),
            Direction::Down if index + (cols as usize) < self.items.borrow().len() => {
                Some(index + cols as usize)
            }
            _ => None,
        };
        if let Some(next) = next {
            self.select_index(bp, next, true);
        }
    }

    pub(crate) fn focus_results(&self, bp: &Rc<BigPicture>) {
        let total = self.items.borrow().len();
        if total == 0 {
            return;
        }
        let selected = self.selected.get().min(total - 1);
        self.selected.set(selected);
        let id = self.items.borrow()[selected].clone();
        self.render_visible(bp, true);
        if let Some(card) = self.card_for_id(&id) {
            card.button.grab_focus();
        }
    }

    pub(crate) fn select_index(&self, bp: &Rc<BigPicture>, index: usize, focus: bool) {
        let total = self.items.borrow().len();
        if total == 0 {
            return;
        }
        let index = index.min(total - 1);
        self.selected.set(index);
        let Some(id) = self.items.borrow().get(index).cloned() else {
            return;
        };
        self.selected_by_mode
            .borrow_mut()
            .insert(self.mode.get(), id.clone());
        self.scroll_to_index(index, !bp.reduce_motion());
        self.render_visible(bp, true);
        self.apply_selection_classes(!bp.reduce_motion() && focus);
        if focus
            && !self.text_focused()
            && let Some(card) = self.card_for_id(&id)
        {
            card.button.grab_focus();
        }
        if bp.screen.get().browser_mode().is_some() {
            bp.preview_game(&id);
        }
    }

    pub(crate) fn set_selected_by_id(&self, bp: &Rc<BigPicture>, game_id: &str) {
        if let Some(index) = self.items.borrow().iter().position(|id| id == game_id) {
            self.selected.set(index);
            self.selected_by_mode
                .borrow_mut()
                .insert(self.mode.get(), game_id.to_string());
            self.apply_selection_classes(!bp.reduce_motion());
            if bp.screen.get().browser_mode().is_some() {
                bp.preview_game(game_id);
            }
        }
    }

    pub(crate) fn focus_selected(&self, bp: &Rc<BigPicture>) {
        if self.dirty.get() {
            self.refresh_items(bp);
        }
        if self.items.borrow().is_empty() {
            return;
        }
        let index = self.selected.get();
        self.select_index(bp, index, true);
        // A section change may move GTK's focus to the search field while the
        // previous page is hidden. Explicitly focus the selected card so D-pad
        // navigation works immediately after switching section.
        self.focus_results(bp);
    }

    pub(crate) fn focus_search(&self) {
        self.search.grab_focus();
    }

    pub(crate) fn selected_id(&self) -> Option<String> {
        self.items.borrow().get(self.selected.get()).cloned()
    }

    pub(crate) fn text_focused(&self) -> bool {
        if self.search.has_focus() {
            return true;
        }
        let Some(bp) = self
            .weak_bp
            .borrow()
            .as_ref()
            .and_then(std::rc::Weak::upgrade)
        else {
            return false;
        };
        gtk::prelude::RootExt::focus(&bp.ui.window)
            .is_some_and(|focus| focus.is_ancestor(&self.search))
    }

    pub(crate) fn cycle_sort(&self, bp: &Rc<BigPicture>) {
        self.sort.set(self.sort.get().next());
        self.sort_button
            .set_label(i18n::tr(bp.lang(), self.sort.get().label()));
        let selected = self.selected_id();
        self.refresh_items(bp);
        if let Some(id) = selected
            && let Some(index) = self.items.borrow().iter().position(|item| item == &id)
        {
            self.select_index(bp, index, true);
        } else {
            self.focus_results(bp);
        }
        bp.ui.toast(i18n::tr(bp.lang(), "bp_sort_changed"));
    }

    pub(crate) fn shift_filter(&self, bp: &Rc<BigPicture>, delta: i32) {
        let filters = [
            Filter::All,
            Filter::Steam,
            Filter::Epic,
            Filter::Local,
            Filter::Fixed,
        ];
        let current = filters
            .iter()
            .position(|filter| *filter == self.filter.get())
            .unwrap_or(0) as i32;
        let next = (current + delta).rem_euclid(filters.len() as i32) as usize;
        self.filter.set(filters[next]);
        self.update_chips();
        self.refresh_items(bp);
        self.focus_results(bp);
        bp.ui.toast(i18n::tr(bp.lang(), "bp_filter_changed"));
    }

    fn update_chips(&self) {
        self.updating_chips.set(true);
        let filters = [
            Filter::All,
            Filter::Steam,
            Filter::Epic,
            Filter::Local,
            Filter::Fixed,
        ];
        for (chip, filter) in self.chips.iter().zip(filters) {
            chip.set_active(filter == self.filter.get());
        }
        self.updating_chips.set(false);
    }

    fn scroll_to_index(&self, index: usize, animate: bool) {
        let cols = self.cols.get().max(1) as usize;
        let row = index / cols;
        let row_top = row as f64 * (self.card_h.get() + ROW_GAP) as f64;
        let row_bottom = row_top + self.card_h.get() as f64;
        let adjustment = self.scroller.vadjustment();
        let top = adjustment.value();
        let bottom = top + adjustment.page_size().max(1.0);
        let target = if row_top < top {
            (row_top - 8.0).max(adjustment.lower())
        } else if row_bottom > bottom {
            (row_bottom - adjustment.page_size() + 8.0)
                .min(adjustment.upper() - adjustment.page_size())
        } else {
            return;
        };
        if animate {
            self.animate_scroll(adjustment, target);
        } else {
            adjustment.set_value(target);
        }
    }

    fn animate_scroll(&self, adjustment: gtk::Adjustment, target: f64) {
        let token = self.scroll_token.get() + 1;
        self.scroll_token.set(token);
        let from = adjustment.value();
        if (from - target).abs() < 0.5 {
            adjustment.set_value(target);
            return;
        }
        let cell = self.scroll_token.clone();
        let mut step = 0u32;
        const STEPS: u32 = 20;
        glib::timeout_add_local(Duration::from_millis(16), move || {
            if cell.get() != token {
                return glib::ControlFlow::Break;
            }
            step += 1;
            let progress = (step as f64 / STEPS as f64).min(1.0);
            let eased = 1.0 - (1.0 - progress).powi(3);
            adjustment.set_value(from + (target - from) * eased);
            if step >= STEPS {
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        });
    }

    fn render_visible(&self, bp: &Rc<BigPicture>, force: bool) {
        let total = self.items.borrow().len();
        if total == 0 || self.rows.borrow().is_empty() {
            return;
        }
        let cols = self.cols.get().max(1) as usize;
        let row_height = (self.card_h.get() + ROW_GAP).max(1) as f64;
        let adjustment = self.scroller.vadjustment();
        let top = adjustment.value().max(0.0);
        let viewport = self.scroller.height().max(1) as f64;
        let bottom = top + viewport;
        let first = ((top / row_height).floor() as usize).saturating_sub(PREFETCH_ROWS);
        let last = (((bottom / row_height).ceil() as usize) + PREFETCH_ROWS)
            .min(self.rows.borrow().len().saturating_sub(1));
        if !force && self.last_range.get() == (first, last) {
            return;
        }
        self.last_range.set((first, last));

        let stale: Vec<usize> = {
            let rendered = self.rendered.borrow();
            rendered
                .keys()
                .copied()
                .filter(|row| *row < first || *row > last)
                .collect()
        };
        for row in stale {
            if let Some(cards) = self.rendered.borrow_mut().remove(&row)
                && let Some(row_box) = self.rows.borrow().get(row).cloned()
            {
                for card in cards {
                    row_box.remove(&card.button);
                    card.set_selected(false, false);
                    card.unbind();
                    self.pool.borrow_mut().push(card);
                }
            }
        }

        for row_index in first..=last {
            if self.rendered.borrow().contains_key(&row_index) {
                continue;
            }
            let Some(row_box) = self.rows.borrow().get(row_index).cloned() else {
                continue;
            };
            let mut cards = Vec::with_capacity(cols);
            for col in 0..cols {
                let index = row_index * cols + col;
                if index >= total {
                    break;
                }
                let id = self.items.borrow()[index].clone();
                let Some(game) = bp.ui.state.borrow().library.game(&id).cloned() else {
                    continue;
                };
                let card = self.take_card(bp);
                card.bind(bp, &game, self.cover_w.get(), self.cover_h.get());
                card.set_selected(false, false);
                row_box.append(&card.button);
                cards.push(card);
            }
            self.rendered.borrow_mut().insert(row_index, cards);
        }
        self.apply_selection_classes(false);
    }

    fn take_card(&self, bp: &Rc<BigPicture>) -> Rc<Card> {
        if let Some(card) = self.pool.borrow_mut().pop() {
            return card;
        }
        Card::new(bp)
    }

    fn apply_selection_classes(&self, animate: bool) {
        let Some(selected_id) = self.selected_id() else {
            return;
        };
        for cards in self.rendered.borrow().values() {
            for card in cards {
                let selected = card.game_id().as_deref() == Some(selected_id.as_str());
                card.set_selected(selected, animate);
            }
        }
    }

    fn card_for_id(&self, game_id: &str) -> Option<Rc<Card>> {
        for cards in self.rendered.borrow().values() {
            for card in cards {
                if card.game_id().as_deref() == Some(game_id) {
                    return Some(card.clone());
                }
            }
        }
        None
    }

    fn unrender_all(&self) {
        let rows = self.rendered.borrow_mut().drain().collect::<Vec<_>>();
        for (row, cards) in rows {
            if let Some(row_box) = self.rows.borrow().get(row).cloned() {
                for card in cards {
                    row_box.remove(&card.button);
                    card.set_selected(false, false);
                    card.unbind();
                    self.pool.borrow_mut().push(card);
                }
            }
        }
        self.last_range.set((usize::MAX, usize::MAX));
    }

    pub(crate) fn update_statuses(&self, bp: &Rc<BigPicture>) {
        let lang = bp.lang();
        for cards in self.rendered.borrow().values() {
            for card in cards {
                if let Some(id) = card.game_id() {
                    card.set_status(lang, bp.ui.game_status(&id), bp.reduce_motion());
                }
            }
        }
    }

    pub(crate) fn apply_thumbnail(
        &self,
        game_id: &str,
        generation: u64,
        path: Option<&Path>,
        color: Option<u32>,
    ) {
        for cards in self.rendered.borrow().values() {
            for card in cards {
                if card.game_id().as_deref() == Some(game_id) && card.generation() == generation {
                    if let Some(path) = path {
                        card.apply_thumbnail(path);
                    }
                    card.set_ring_color(color);
                }
            }
        }
    }

    pub(crate) fn refresh_game(&self, bp: &Rc<BigPicture>, game_id: &str) {
        let Some(game) = bp.ui.state.borrow().library.game(game_id).cloned() else {
            return;
        };
        let size = bp.size.get();
        for cards in self.rendered.borrow().values() {
            for card in cards {
                if card.game_id().as_deref() == Some(game_id) {
                    card.reload(bp, &game, size.grid_w, size.grid_h);
                }
            }
        }
    }
}
