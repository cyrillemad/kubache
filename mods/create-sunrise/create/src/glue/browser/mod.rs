//! Inventory-only recipe viewer. Input is hit-tested against the last painted frame.
use super::{drinks::catalog, processing::stacks, subsystem::Subsystem};
use crate::platform::*;
use std::cell::RefCell;
use std::time::Instant;
mod book;
mod draw;
use book::{Book, Card};

pub(crate) struct Browser;
thread_local! {static UI:RefCell<State>=RefCell::new(State::default());}
/// Draw the regular sidebar below vanilla item/effect tooltips and the carried stack.
/// The modal still takes the final layer when a recipe is open.
pub(crate) fn render_sidebar(h: &dyn ClientHost, e: &mut ScreenRenderForegroundEvent<'_>) {
    if enabled(e.screen) {
        UI.with_borrow_mut(|s| {
            if s.history.is_empty() {
                draw::render(h, e.screen, e.draw, s);
            }
        });
    }
}

/// The recipe window owns the entire inventory layer while open. In
/// particular neither the quick-build hammer nor a lock tab can cover it.
pub(crate) fn render_modal(h: &dyn ClientHost, e: &mut ScreenRenderPostEvent<'_>) -> bool {
    enabled(e.screen)
        && UI.with_borrow_mut(|s| {
            if s.history.is_empty() {
                return false;
            }
            draw::render(h, e.screen, e.draw, s);
            true
        })
}
pub(crate) fn reset() {
    UI.with_borrow_mut(|s| *s = State::default())
}
type Rect = [f32; 4];
fn inside([x, y, w, h]: Rect, [u, v]: [f32; 2]) -> bool {
    u >= x && u < x + w && v >= y && v < y + h
}
fn allowed(id: &str, menu: Option<&str>) -> bool {
    match id {
        "inventory" => menu.is_none_or(|m| {
            matches!(
                m,
                "minecraft:inventory"
                    | "minecraft:crafting"
                    | "minecraft:furnace"
                    | "minecraft:blast_furnace"
                    | "minecraft:smoker"
                    | "minecraft:stonecutter"
                    | "minecraft:smithing"
                    | "minecraft:hopper"
                    | "minecraft:shulker_box"
            ) || m.starts_with("minecraft:generic_")
        }),
        "creative" => menu.is_none(),
        _ => false,
    }
}
fn enabled(v: &ScreenView<'_>) -> bool {
    allowed(v.id, v.menu)
}
// A virtual fluid has recipes even when it has no bucket or drinkable form.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Subject {
    Item(ItemKey),
    Fluid(&'static str),
}
enum Icon {
    Stack(ItemStack),
    Fluid(&'static str),
}
struct Entry {
    icon: Icon,
    search: String,
}
fn matches_query(text: &str, query: &str) -> bool {
    query.split('|').any(|group| {
        group.split_whitespace().all(|word| {
            let term = word.strip_prefix('-').unwrap_or(word);
            let found = if let Some(prefix) = term.strip_prefix('@') {
                text.split(':').next().is_some_and(|s| s.contains(prefix))
            } else {
                text.contains(term)
            };
            found != word.starts_with('-')
        })
    })
}
#[derive(Clone, Copy, PartialEq, Debug)]
enum Hit {
    Recipe(Subject),
    Search,
    Page(i32),
    Group(usize),
    Category,
    Turn(i32),
    Back,
    Exit,
    Transfer,
    Panel,
}
#[derive(Default)]
struct Frame {
    menu: Option<String>,
    rect: Rect,
    hits: Vec<(Rect, Hit)>,
    pages: usize,
}
impl Frame {
    fn hit(&self, v: &ScreenView<'_>) -> Option<Hit> {
        if self.rect != v.rect || self.menu.as_deref() != v.menu {
            return None;
        }
        self.hits
            .iter()
            .rev()
            .find(|(r, _)| inside(*r, v.mouse))
            .map(|(_, a)| *a)
    }
}
struct Focus {
    subject: Subject,
    uses: bool,
    all: bool,
    groups: Vec<(&'static str, Vec<usize>)>,
    group: usize,
    page: usize,
}
impl Focus {
    fn current<'a>(&self, book: &'a Book) -> Option<&'a Card> {
        let i = self.groups.get(self.group)?.1.get(self.page)?;
        book.cards.get(*i)
    }
    fn turn(&mut self, by: i32) {
        if let Some((_, pages)) = self.groups.get(self.group) {
            self.page = wrap(self.page, by, pages.len());
        }
    }
}
fn wrap(n: usize, by: i32, len: usize) -> usize {
    (n as i32 + by).rem_euclid(len.max(1) as i32) as usize
}
#[derive(Default)]
struct State {
    entries: Vec<Entry>,
    requested: bool,
    results: Vec<usize>,
    query: String,
    typing: bool,
    page: usize,
    book: Option<Book>,
    history: Vec<Focus>,
    frame: Frame,
    pressed: Option<i32>,
    start: Option<Instant>,
    hidden: bool,
    select_all: bool,
    transfer: Option<(String, bool)>,
}
impl State {
    fn filter(&mut self) {
        let q = self.query.to_lowercase();
        self.results = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| matches_query(&e.search, &q))
            .map(|(i, _)| i)
            .collect();
        self.page = 0;
    }
    fn load(&mut self, h: &mut dyn ClientHost) {
        self.requested = false;
        let mut items = h.creative_search_items();
        if items.is_empty() {
            items = h.item_keys().into_iter().map(ItemStack::of).collect()
        } else {
            // Locks and some add-on items have no creative tab. Preserve the
            // creative order and its variants, then append missing mod entries.
            let known: std::collections::HashSet<_> = items.iter().map(ItemStack::item).collect();
            for key in h.item_keys() {
                if known.contains(&key) {
                    continue;
                }
                let stack = ItemStack::of(key);
                let id = stacks::id(h, &stack);
                if id.split_once(':').is_some_and(|(ns, _)| {
                    matches!(
                        ns,
                        "create"
                            | "kubache_locks"
                            | "kubache_printing"
                            | "kubache_drinks"
                            | "farmersdelight"
                            | "createdieselgenerators"
                            | "createoreexcavation"
                    )
                }) {
                    items.push(stack)
                }
            }
        }
        // Sheets use the normal writable-book item with a one-page component.
        if let Some(sheet) = h
            .recipes_of_type("minecraft:crafting")
            .iter()
            .find(|r| r.id == "kubache_printing:writing_sheet")
            .and_then(|r| r.results.first().cloned())
        {
            items.push(sheet);
        }
        self.entries = items
            .into_iter()
            .filter_map(|stack| {
                let id = stacks::id(h, &stack);
                // Keep partial servings addressable from recipes and inventory only.
                if id == "minecraft:air"
                    || catalog::vessel(&id).is_some_and(|v| v.sips > 0 && v.sips < v.capacity)
                    || catalog::bottle(&id).is_some_and(|b| b.partial())
                {
                    return None;
                }
                let name = super::item_name(h, &stack);
                Some(Entry {
                    icon: Icon::Stack(stack),
                    search: format!("{id} {name}").to_lowercase(),
                })
            })
            .collect();
        for &(id, _) in catalog::FLUIDS {
            if h.fluid_key(id).is_some() {
                self.entries.push(Entry {
                    icon: Icon::Fluid(id),
                    search: format!("{id} {}", h.fluid_name(id)).to_lowercase(),
                });
            }
        }
        self.filter();
    }
    fn open(&mut self, h: &dyn ClientHost, subject: Subject, uses: bool) {
        self.typing = false;
        let book = self.book.get_or_insert_with(|| Book::load(h));
        let index = if uses { &book.uses } else { &book.makes };
        let mut groups = Vec::new();
        if let Some(list) = index.get(&subject) {
            for &(kind, _, _) in book::TYPES {
                let pages: Vec<_> = list
                    .iter()
                    .copied()
                    .filter(|&i| book.cards[i].kind == kind)
                    .collect();
                if !pages.is_empty() {
                    groups.push((kind, pages))
                }
            }
        }
        if self
            .history
            .last()
            .is_some_and(|f| !f.all && f.subject == subject && f.uses == uses)
        {
            return;
        }
        if self.history.len() >= 64 {
            self.history.remove(0);
        }
        self.history.push(Focus {
            subject,
            uses,
            all: false,
            groups,
            group: 0,
            page: 0,
        });
    }
    fn click(&mut self, h: &dyn ClientHost, v: &ScreenView<'_>, button: i32, shift: bool) -> bool {
        let hit = self.frame.hit(v);
        self.typing = false;
        self.select_all = false;
        let modal = !self.history.is_empty();
        if hit.is_none() && !modal {
            return false;
        }
        self.pressed = Some(button);
        if !matches!(button, 0 | 1) {
            return true;
        }
        match hit {
            Some(Hit::Recipe(key)) => self.open(h, key, button == 1),
            Some(Hit::Page(by)) => self.page = wrap(self.page, by, self.frame.pages),
            Some(Hit::Search) => {
                self.typing = true;
                if button == 1 {
                    self.query.clear();
                    self.filter()
                }
            }
            Some(Hit::Turn(by)) => {
                if let Some(f) = self.history.last_mut() {
                    f.turn(by)
                }
            }
            Some(Hit::Group(idx)) => {
                if let Some(f) = self.history.last_mut()
                    && idx < f.groups.len()
                {
                    f.group = idx;
                    f.page = 0
                }
            }
            Some(Hit::Category) => {
                if let Some(f) = self.history.last()
                    && !f.all
                    && let Some((kind, _)) = f.groups.get(f.group)
                    && let Some(book) = self.book.as_ref()
                {
                    let pages = book
                        .cards
                        .iter()
                        .enumerate()
                        .filter(|(_, c)| c.kind == *kind)
                        .map(|(i, _)| i)
                        .collect();
                    self.history.push(Focus {
                        subject: f.subject,
                        uses: f.uses,
                        all: true,
                        groups: vec![(*kind, pages)],
                        group: 0,
                        page: 0,
                    });
                }
            }
            Some(Hit::Back) => {
                self.history.pop();
            }
            Some(Hit::Transfer) if button == 0 => {
                if let Some(card) = self
                    .history
                    .last()
                    .and_then(|f| f.current(self.book.as_ref()?))
                {
                    self.transfer = Some((card.id.clone(), shift));
                    self.history.clear();
                }
            }
            Some(Hit::Exit) | None => self.history.clear(),
            _ => {}
        }
        true
    }
    fn key(
        &mut self,
        h: &dyn ClientHost,
        v: &ScreenView<'_>,
        key: &str,
        ctrl: bool,
        repeat: bool,
    ) -> bool {
        let key = key.strip_prefix("key.keyboard.").unwrap_or(key);
        if self.typing {
            match key {
                "escape" | "enter" | "keypad.enter" => self.typing = false,
                "a" if ctrl => self.select_all = true,
                "backspace" | "delete" => {
                    if std::mem::take(&mut self.select_all) || ctrl {
                        self.query.clear()
                    } else {
                        self.query.pop();
                    }
                    self.filter();
                }
                _ => {}
            }
            return true;
        }
        let modal = !self.history.is_empty();
        let hit = self.frame.hit(v);
        if !modal && h.is_input_captured() && !matches!(hit, Some(Hit::Recipe(_))) {
            return false;
        }
        if ctrl && key == "o" && !repeat {
            self.hidden = !self.hidden;
            self.history.clear();
            self.frame = Frame::default();
            return true;
        }
        if self.hidden {
            return false;
        }
        if ctrl && key == "f" && !modal && self.frame.hits.iter().any(|(_, a)| *a == Hit::Search) {
            self.typing = true;
            self.select_all = true;
            return true;
        }
        if matches!(key, "r" | "u") && !repeat {
            let target = match hit {
                Some(Hit::Recipe(i)) => Some(i),
                None if !modal => h.screen_hovered_stack().map(|s| Subject::Item(s.item())),
                _ => None,
            };
            if let Some(i) = target {
                self.open(h, i, key == "u");
                return true;
            }
        }
        if let Some(f) = self.history.last_mut() {
            match key {
                "escape" | "e" => self.history.clear(),
                "backspace" => {
                    self.history.pop();
                }
                "left" | "page.up" => f.turn(-1),
                "right" | "page.down" => f.turn(1),
                _ => {}
            }
            return true;
        }
        false
    }
}
fn flow(block: bool) -> Flow {
    if block { Flow::Cancel } else { Flow::Continue }
}
impl Subsystem for Browser {
    fn client_reset(&self) {
        reset()
    }
    fn client_tick(&self, h: &mut dyn ClientHost) {
        UI.with_borrow_mut(|s| {
            if s.requested {
                s.load(h)
            }
            if let Some((id, max)) = s.transfer.take() {
                h.transfer_recipe_id(&id, max)
            }
        })
    }
    fn screen_closing(&self, _: &dyn ClientHost, _: &mut ScreenClosingEvent<'_>) {
        UI.with_borrow_mut(|s| {
            s.history.clear();
            s.typing = false;
            s.pressed = None;
            s.frame = Frame::default();
            s.transfer = None;
            s.requested = false;
        })
    }
    fn screen_mouse_pressed(
        &self,
        h: &dyn ClientHost,
        e: &mut ScreenMouseButtonPressedPreEvent<'_>,
    ) -> Flow {
        flow(
            enabled(e.screen)
                && UI.with_borrow_mut(|s| s.click(h, e.screen, e.button, e.modifiers & 1 != 0)),
        )
    }
    fn screen_mouse_released(
        &self,
        _: &dyn ClientHost,
        e: &mut ScreenMouseButtonReleasedPreEvent<'_>,
    ) -> Flow {
        flow(
            enabled(e.screen)
                && UI.with_borrow_mut(|s| {
                    if s.pressed == Some(e.button) {
                        s.pressed = None;
                        true
                    } else {
                        !s.history.is_empty()
                    }
                }),
        )
    }
    fn screen_mouse_scrolled(
        &self,
        _: &dyn ClientHost,
        e: &mut ScreenMouseScrolledPreEvent<'_>,
    ) -> Flow {
        flow(
            enabled(e.screen)
                && e.scroll[1] != 0.
                && UI.with_borrow_mut(|s| {
                    let by = if e.scroll[1] < 0. { 1 } else { -1 };
                    if let Some(f) = s.history.last_mut() {
                        f.turn(by);
                        true
                    } else if s.frame.hit(e.screen).is_some() {
                        s.page = wrap(s.page, by, s.frame.pages);
                        true
                    } else {
                        false
                    }
                }),
        )
    }
    fn screen_key_pressed(&self, h: &dyn ClientHost, e: &mut ScreenKeyPressedPreEvent<'_>) -> Flow {
        flow(
            enabled(e.screen)
                && UI
                    .with_borrow_mut(|s| s.key(h, e.screen, e.key, e.modifiers & 2 != 0, e.repeat)),
        )
    }
    fn screen_char_typed(&self, _: &dyn ClientHost, e: &mut ScreenCharTypedPreEvent<'_>) -> Flow {
        flow(
            enabled(e.screen)
                && UI.with_borrow_mut(|s| {
                    if s.typing && !e.c.is_control() {
                        if std::mem::take(&mut s.select_all) {
                            s.query.clear()
                        }
                        if s.query.chars().count() < 64 {
                            s.query.push(e.c);
                            s.filter()
                        }
                    }
                    s.typing || !s.history.is_empty()
                }),
        )
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn custom_forms_never_receive_browser_input() {
        assert!(!allowed("mod", None));
        assert!(!allowed("inventory", Some("create:toolbox")));
        assert!(!allowed("inventory", Some("kubache_locks:manage")));
        assert!(allowed("inventory", Some("minecraft:generic_9x3")));
        assert!(allowed("inventory", None));
    }
    #[test]
    fn search_and_paging() {
        let t = "create:iron_sheet железная пластина";
        assert!(matches_query(t, "@create желез пла"));
        assert!(!matches_query(t, "@iron"));
        assert!(matches_query(t, "steel|@create -gold"));
        assert!(!matches_query(t, "@create -iron"));
        assert_eq!(wrap(0, -1, 4), 3);
        assert_eq!(wrap(3, 1, 4), 0);
        assert_eq!(wrap(0, -1, 0), 0);
    }
}
