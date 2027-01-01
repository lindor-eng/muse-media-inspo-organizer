//! Boards, tags and the Trash, down the left: 1.6.0's `Sidebar.tsx`.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use gpui::{
    Animation, AnimationExt as _, AnyElement, App, Bounds, Context, DragMoveEvent, ElementId,
    Entity, FocusHandle, MouseButton, PathBuilder, Pixels, Point, ScrollHandle, SharedString,
    Stateful, Subscription, Window, anchored, canvas, deferred, div, point, prelude::*, px,
};
use muse_core::db::{
    folders::{self, Folder},
    images,
};

use crate::input::{Input, Said};
use crate::parts::{self, Titled as _, choice};
use crate::store::{Store, View};
use crate::syncing::SyncIndicator;
use crate::tabbing::*;
use crate::theme::*;

/// A row of the lists.
const ROW: f32 = 32.;
const SLIDE: Duration = Duration::from_millis(200);

/// A board being dragged to another place among its siblings.
struct Carried;

/// What follows the pointer: the row itself, faintly.
struct Ghost {
    name: SharedString,
    count: i64,
    width: f32,
    grabbed: Point<Pixels>,
}

impl Render for Ghost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let _ = self.grabbed;
        div()
            .w(r(self.width))
            .h(r(ROW))
            .opacity(0.6)
            .flex()
            .items_center()
            .gap(r(8.))
            .px(r(12.))
            .sm()
            .text_color(c(GRAY_300))
            .child(icon("layout_grid", 14.).text_color(c(BLUE_400)))
            .child(line(self.name.clone()).flex_1())
            .child(
                div()
                    .xs()
                    .text_color(c(GRAY_500))
                    .child(self.count.to_string()),
            )
    }
}

enum Menu {
    Board(String),
    Trash,
}

struct Reorder {
    id: String,
    parent: Option<String>,
    order: Vec<String>,
    /// The last place it was put, so one place isn't asked for twice.
    at: Option<(String, bool)>,
    /// No new places until the rows have finished sliding to this one.
    settled: Instant,
}

pub struct Sidebar {
    store: Entity<Store>,
    user: SharedString,
    opened: HashSet<String>,
    menu: Option<(Menu, Point<Pixels>)>,
    renaming: Option<String>,
    name: Entity<Input>,
    rows: HashMap<String, Bounds<Pixels>>,
    reorder: Option<Reorder>,
    /// Rows on their way to a new place: how far off they started, and when.
    sliding: HashMap<String, (f32, Instant)>,
    help: (bool, bool),
    help_keys: FocusHandle,
    help_at: Bounds<Pixels>,
    resizing: bool,
    scroll: ScrollHandle,
    syncing: Entity<SyncIndicator>,
    _watch: Vec<Subscription>,
}

/// How long each row waits for the one before, so long lists open about as fast as short ones.
fn stagger(rows: usize) -> f32 {
    if rows <= 1 {
        0.
    } else {
        (200. / (rows - 1) as f32).clamp(4., 28.)
    }
}

impl Sidebar {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = cx.new(|cx| Input::new("", window, cx));
        let help_keys = cx.focus_handle().tab_stop(true);
        let _watch = vec![
            cx.on_focus(&help_keys, window, |this, _, cx| {
                this.help.0 = true;
                cx.notify();
            }),
            cx.on_blur(&help_keys, window, |this, _, cx| {
                this.help = (false, false);
                cx.notify();
            }),
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.subscribe(&name, |this, _, said, cx| match said {
                Said::Enter | Said::Left => this.rename(cx),
                Said::Escape => {
                    this.renaming = None;
                    cx.notify();
                }
                _ => {}
            }),
        ];
        let syncing = cx.new(|cx| SyncIndicator::new(store.clone(), cx));
        let user = std::env::var("USER").unwrap_or_default();
        Self {
            store,
            user: if user.is_empty() {
                "Muse".into()
            } else {
                user.into()
            },
            opened: HashSet::new(),
            menu: None,
            renaming: None,
            name,
            rows: HashMap::new(),
            reorder: None,
            sliding: HashMap::new(),
            help: (false, false),
            help_keys,
            help_at: Bounds::default(),
            resizing: false,
            scroll: ScrollHandle::new(),
            syncing,
            _watch,
        }
    }

    // MARK: - Boards

    /// Each board on show, how deep it is and whether it has boards of its own.
    fn tree(&self, cx: &App) -> Vec<(Folder, usize, bool)> {
        fn walk(
            this: &Sidebar,
            parent: Option<&str>,
            depth: usize,
            all: &[Folder],
            out: &mut Vec<(Folder, usize, bool)>,
        ) {
            for board in this.siblings(parent, all) {
                let id = board.id.clone();
                let has_more = all
                    .iter()
                    .any(|other| other.parent_id.as_ref() == Some(&id));
                out.push((board, depth, has_more));
                if this.opened.contains(&id) {
                    walk(this, Some(&id), depth + 1, all, out);
                }
            }
        }
        let mut out = vec![];
        walk(self, None, 0, &self.store.read(cx).boards, &mut out);
        out
    }

    fn siblings(&self, parent: Option<&str>, all: &[Folder]) -> Vec<Folder> {
        let mut boards: Vec<_> = all
            .iter()
            .filter(|b| b.parent_id.as_deref() == parent)
            .cloned()
            .collect();
        match &self.reorder {
            Some(moving) if moving.parent.as_deref() == parent => {
                let place = |id: &str| moving.order.iter().position(|other| other == id);
                boards.retain(|board| place(&board.id).is_some());
                boards.sort_by_key(|board| place(&board.id));
            }
            _ => boards.sort_by_key(|board| board.sort_order),
        }
        boards
    }

    fn rename(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.renaming.take() else {
            return;
        };
        let name = self.name.read(cx).text().trim().to_string();
        if !name.is_empty() {
            self.store.update(cx, |store, cx| {
                store.change(cx, move |_, db| {
                    folders::update(
                        db,
                        &id,
                        folders::Changes {
                            name: Some(name),
                            ..Default::default()
                        },
                    )?;
                    Ok(())
                })
            });
        }
        cx.notify();
    }

    fn carry(&mut self, id: &str, cx: &mut Context<Self>) {
        let boards = &self.store.read(cx).boards;
        let Some(board) = boards.iter().find(|board| board.id == id) else {
            return;
        };
        let parent = board.parent_id.clone();
        let order = self
            .siblings(parent.as_deref(), boards)
            .into_iter()
            .map(|b| b.id)
            .collect();
        self.reorder = Some(Reorder {
            id: id.into(),
            parent,
            order,
            at: None,
            settled: Instant::now(),
        });
        cx.notify();
    }

    /// Makes room for the carried board before or after another.
    fn put(&mut self, over: &str, after: bool, cx: &mut Context<Self>) {
        let Some(moving) = &mut self.reorder else {
            return;
        };
        let at = Some((over.to_string(), after));
        if moving.id == over || Instant::now() < moving.settled || moving.at == at {
            return;
        }
        let mut order: Vec<_> = moving
            .order
            .iter()
            .filter(|id| **id != moving.id)
            .cloned()
            .collect();
        let Some(place) = order.iter().position(|id| id == over) else {
            return;
        };
        order.insert(place + usize::from(after), moving.id.clone());
        moving.at = at;
        if order == moving.order {
            return;
        }
        let was: Vec<_> = self
            .tree(cx)
            .into_iter()
            .map(|(board, ..)| board.id)
            .collect();
        let now = Instant::now();
        let moving = self.reorder.as_mut().expect("still moving");
        moving.order = order;
        moving.settled = now + SLIDE;
        let carried = moving.id.clone();
        for (to, (board, ..)) in self.tree(cx).into_iter().enumerate() {
            let from = was.iter().position(|id| *id == board.id).unwrap_or(to);
            if from != to && board.id != carried {
                self.sliding
                    .insert(board.id, ((from as f32 - to as f32) * ROW, now));
            }
        }
        cx.notify();
    }

    /// Lets go wherever it is, keeping the order shown.
    fn put_down(&mut self, cx: &mut Context<Self>) {
        let Some(moving) = self.reorder.take() else {
            return;
        };
        let boards = &self.store.read(cx).boards;
        let changed: Vec<(String, i64)> = moving
            .order
            .into_iter()
            .enumerate()
            .map(|(place, id)| (id, place as i64))
            .filter(|(id, place)| boards.iter().any(|b| b.id == *id && b.sort_order != *place))
            .collect();
        // Shown in its new place while that's being written.
        self.store.update(cx, |store, cx| {
            for (id, place) in &changed {
                if let Some(board) = store.boards.iter_mut().find(|board| board.id == *id) {
                    board.sort_order = *place;
                }
            }
            store.change(cx, move |_, db| {
                for (id, place) in changed {
                    folders::update(
                        db,
                        &id,
                        folders::Changes {
                            sort_order: Some(place),
                            ..Default::default()
                        },
                    )?;
                }
                Ok(())
            });
        });
        cx.notify();
    }

    /// The board a dragged picture is over.
    pub fn board_at(&self, at: Point<Pixels>, cx: &App) -> Option<String> {
        let shown =
            !self.store.read(cx).choices.boards_collapsed && self.scroll.bounds().contains(&at);
        let tree = if shown { self.tree(cx) } else { vec![] };
        tree.into_iter()
            .map(|(board, ..)| board.id)
            .find(|id| self.rows.get(id).is_some_and(|row| row.contains(&at)))
    }

    // MARK: - Drawing

    fn row(
        &self,
        id: impl Into<ElementId>,
        selected: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Stateful<gpui::Div> {
        hot(id, window, cx, |row, t| {
            row.w_full()
                .flex()
                .items_center()
                .gap(r(8.))
                .px(r(12.))
                .py(r(6.))
                .sm()
                .rounded(r(6.))
                .map(|row| {
                    if selected {
                        row.bg(ca(BLUE_600, 0.2)).text_color(c(BLUE_400))
                    } else {
                        row.bg(mix(white(0.), white(0.05), t))
                            .text_color(c(GRAY_300))
                    }
                })
        })
    }

    fn count(&self, n: i64) -> gpui::Div {
        div().xs().text_color(c(GRAY_500)).child(n.to_string())
    }

    fn filter(
        &self,
        view: View,
        picture: &str,
        label: &'static str,
        count: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<gpui::Div> {
        let selected = self.store.read(cx).view == view;
        let color = if selected { BLUE_400 } else { GRAY_300 };
        self.row(label, selected, window, cx)
            .child(icon(picture, 14.).text_color(c(color)))
            .child(div().flex_1().child(label))
            .child(self.count(count))
            .button()
            .on_click(cx.listener(move |this, _, _, cx| this.show(view.clone(), cx)))
    }

    fn show(&mut self, view: View, cx: &mut Context<Self>) {
        self.store.update(cx, |store, cx| store.show(view, cx));
    }

    fn board(
        &mut self,
        n: usize,
        stagger: f32,
        (board, depth, has_more): (Folder, usize, bool),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = board.id.clone();
        let selected = self.store.read(cx).view == View::Board(id.clone());
        let under = self.store.read(cx).over_board.as_ref() == Some(&id);
        let renaming = self.renaming.as_ref() == Some(&id);
        let carried = self.reorder.as_ref().is_some_and(|moving| moving.id == id);
        let name: SharedString = board.name.clone().into();
        let count = board.image_count.unwrap_or(0);
        let width = self.store.read(cx).choices.sidebar_width - 17.;
        let here = cx.entity();

        let mut row = self
            .row(
                SharedString::from(format!("board {id}")),
                selected,
                window,
                cx,
            )
            .pl(r(12. + depth as f32 * 16.))
            .when(under, |row| {
                row.bg(ca(BLUE_600, 0.3))
                    .relative()
                    .text_color(c(BLUE_300))
                    .child(ring(1., 0., 0., Some(6.), c(BLUE_500)))
            })
            .when(carried, |row| row.opacity(0.5))
            .child(icon("layout_grid", 14.).text_color(c(BLUE_400)));
        if renaming {
            let focused = self.name.read(cx).is_focused(window);
            row = row.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h(r(22.))
                    .px(r(4.))
                    .bg(c(GRAY_800))
                    .border(r(1.))
                    .border_color(c(if focused { BLUE_500 } else { GRAY_700 }))
                    .rounded(r(4.))
                    .text_color(c(GRAY_200))
                    .child(self.name.clone()),
            );
        } else {
            row = row
                .child(line(name.clone()).flex_1())
                .child(self.count(count))
                .when(has_more, |row| {
                    let open = self.opened.contains(&id);
                    let toggled = id.clone();
                    row.child(
                        div()
                            .id("arrow")
                            .p(r(2.))
                            .mr(r(-2.))
                            .rounded(r(4.))
                            .hover(|arrow| arrow.bg(white(0.1)))
                            .child(
                                icon(
                                    if open {
                                        "chevron_down"
                                    } else {
                                        "chevron_right"
                                    },
                                    12.,
                                )
                                .text_color(c(GRAY_500)),
                            )
                            .button()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                if !this.opened.remove(&toggled) {
                                    this.opened.insert(toggled.clone());
                                }
                                cx.notify();
                            })),
                    )
                })
                .on_drag(Carried, {
                    let (here, id) = (here.clone(), id.clone());
                    move |_, grabbed, _, cx| {
                        here.update(cx, |this, cx| this.carry(&id, cx));
                        cx.new(|_| Ghost {
                            name: name.clone(),
                            count,
                            width,
                            grabbed,
                        })
                    }
                });
        }
        let over = id.clone();
        let menu = id.clone();
        let shown = id.clone();
        let row = row
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<Carried>, _, cx| {
                    if event.bounds.contains(&event.event.position) {
                        this.put(&over, event.event.position.y >= event.bounds.center().y, cx);
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                    this.menu = Some((Menu::Board(menu.clone()), event.position));
                    cx.notify();
                }),
            )
            .button()
            .on_click(cx.listener(move |this, _, _, cx| this.show(View::Board(shown.clone()), cx)));

        let measured = id.clone();
        let slide = self.sliding.get(&id).map_or(0., |(from, since)| {
            let t = since.elapsed().as_secs_f32() / SLIDE.as_secs_f32();
            if t < 1. { from * (1. - swift(t)) } else { 0. }
        });
        if slide != 0. {
            window.request_animation_frame();
        }
        cascade(
            div()
                .relative()
                .top(r(slide))
                .child(
                    canvas(
                        move |bounds, _, cx| {
                            here.update(cx, |this, _| {
                                this.rows.insert(measured, bounds);
                            })
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .size_full(),
                )
                .child(row),
            SharedString::from(format!("row {id}")),
            n,
            stagger,
        )
    }

    fn heading(
        &self,
        label: &'static str,
        collapsed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
        toggle: fn(&mut crate::choices::Choices),
    ) -> impl IntoElement + use<> {
        let turn = ease_to(
            (ElementId::from(label), "turn"),
            if collapsed { -90. } else { 0. },
            Duration::from_millis(200),
            ease_out,
            window,
            cx,
        );
        let over = window.use_keyed_state((ElementId::from(label), "over"), cx, |_, _| false);
        let color = c(if *over.read(cx) { GRAY_300 } else { GRAY_500 });
        div()
            .id(label)
            .flex()
            .items_center()
            .gap(r(4.))
            .xs()
            .medium()
            .text_color(color)
            .on_hover(move |hovered, _, cx| {
                over.update(cx, |over, cx| {
                    *over = *hovered;
                    cx.notify()
                })
            })
            .child(spaced(&label.to_uppercase(), 0.6))
            .child(turned(icon("chevron_down", 12.), turn).text_color(color))
            .button()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.store
                    .update(cx, |store, cx| store.set_choices(toggle, cx))
            }))
    }

    fn help_card(&self, shown: f32) -> AnyElement {
        let key = |text: &'static str| {
            div()
                .font_family(crate::theme::MONO)
                .text_size(r(11.))
                .line_height(r(15.))
                .px(r(6.))
                .py(r(2.))
                .rounded(r(4.))
                .border(r(1.))
                .border_color(c(GRAY_700))
                .bg(c(GRAY_800))
                .text_color(c(GRAY_200))
                .child(text)
        };
        let row = |what: &'static str, keys: Vec<AnyElement>| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(r(12.))
                .child(what)
                .child(div().flex().items_center().gap(r(4.)).children(keys))
        };
        let title = |text: &str| {
            div()
                .text_size(r(10.))
                .line_height(r(13.33))
                .semibold()
                .text_color(c(GRAY_500))
                .mb(r(8.))
                .child(spaced(&text.to_uppercase(), 0.5))
        };
        let one = |text| vec![key(text).into_any_element()];
        let tail = canvas(
            |_, _, _| {},
            |bounds, _, window, _| {
                // A square on its corner, its middle on the card's edge.
                let u = f32::from(window.rem_size()) / 16.;
                let at = |x: f32, y: f32| bounds.origin + point(px(x * u), px(y * u));
                let half = 5. * std::f32::consts::SQRT_2;
                let mut inside = PathBuilder::fill();
                inside.add_polygon(
                    &[
                        at(1., 8. - half),
                        at(1. - half, 8.),
                        at(1., 8. + half),
                        at(2., 8. + half - 1.),
                        at(2., 8. - half + 1.),
                    ],
                    true,
                );
                if let Ok(path) = inside.build() {
                    window.paint_path(path, ca(GRAY_900, 0.95));
                }
                let mut edge = PathBuilder::stroke(px(u));
                edge.move_to(at(1., 8. - half + 0.7));
                edge.line_to(at(1. - half + 0.7, 8.));
                edge.line_to(at(1., 8. + half - 0.7));
                if let Ok(path) = edge.build() {
                    window.paint_path(path, c(GRAY_700));
                }
            },
        );
        let at = self.help_at;
        let place = anchored().position(point(at.right() + px(12.), at.top()));
        deferred(
            place.child(
                div()
                    .relative()
                    .w(r(288.))
                    .opacity(shown)
                    .child(
                        div()
                            .id("help")
                            .occlude()
                            .rounded(r(8.))
                            .rounded_tl(r(0.))
                            .border(r(1.))
                            .border_color(c(GRAY_700))
                            .bg(ca(GRAY_900, 0.95))
                            .drop_xl()
                            .px(r(16.))
                            .py(r(12.))
                            .xs()
                            .text_color(c(GRAY_300))
                            .child(title("Main Grid"))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(r(6.))
                                    .mb(r(12.))
                                    .child(row("Bigger thumbnails", one("+")))
                                    .child(row("Smaller thumbnails", one("−")))
                                    .child(row(
                                        "Multi-select",
                                        vec![
                                            key(CONTROL).into_any_element(),
                                            div()
                                                .text_color(c(GRAY_500))
                                                .child("+ click")
                                                .into_any_element(),
                                        ],
                                    )),
                            )
                            .child(title("Image Focus"))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(r(6.))
                                    .child(row("Previous image", one("←")))
                                    .child(row("Next image", one("→")))
                                    .child(row(
                                        "Copy image",
                                        vec![
                                            key(CONTROL).into_any_element(),
                                            key("C").into_any_element(),
                                        ],
                                    ))
                                    .child(row("Close focus view", one("Esc"))),
                            ),
                    )
                    .child(tail.absolute().top_0().left(r(0.)).size(r(16.))),
            ),
        )
        .with_priority(99)
        .into_any_element()
    }

    fn menu(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (menu, at) = self.menu.as_ref()?;
        let here = cx.weak_entity();
        let close = {
            let here = here.clone();
            move |_: &mut Window, cx: &mut App| {
                here.update(cx, |this, cx| {
                    this.menu = None;
                    cx.notify();
                })
                .ok();
            }
        };
        let act = |what: fn(&mut Self, &mut Window, &mut Context<Self>)| {
            let here = here.clone();
            move |window: &mut Window, cx: &mut App| {
                here.update(cx, |this, cx| {
                    what(this, window, cx);
                    this.menu = None;
                    cx.notify();
                })
                .ok();
            }
        };
        let items = match menu {
            Menu::Board(_) => vec![
                choice(
                    "rename",
                    Some("pencil"),
                    "Rename",
                    GRAY_300,
                    window,
                    cx,
                    act(|this, window, cx| {
                        let Some((Menu::Board(id), _)) = &this.menu else {
                            return;
                        };
                        let boards = &this.store.read(cx).boards;
                        let Some(board) = boards.iter().find(|board| board.id == *id) else {
                            return;
                        };
                        let name = board.name.clone();
                        this.renaming = Some(id.clone());
                        this.name.update(cx, |input, cx| {
                            input.set_text(&name, cx);
                            input.focus(window, cx);
                        });
                    }),
                ),
                choice(
                    "delete",
                    Some("trash"),
                    "Delete",
                    RED_400,
                    window,
                    cx,
                    act(|this, _, cx| {
                        if let Some((Menu::Board(id), _)) = &this.menu {
                            let id = id.clone();
                            this.store
                                .update(cx, |store, cx| store.delete_board(id, cx));
                        }
                    }),
                ),
            ],
            Menu::Trash => vec![
                choice(
                    "restore",
                    None,
                    "Restore All",
                    GRAY_300,
                    window,
                    cx,
                    act(|this, _, cx| {
                        this.store.update(cx, |store, cx| {
                            store.change(cx, |_, db| {
                                images::restore_all(db)?;
                                Ok(())
                            })
                        })
                    }),
                ),
                choice(
                    "empty",
                    None,
                    "Empty Trash",
                    RED_400,
                    window,
                    cx,
                    act(|this, _, cx| {
                        this.store.update(cx, |store, cx| {
                            store.change(cx, |_, db| {
                                images::empty_trash(db)?;
                                Ok(())
                            })
                        })
                    }),
                ),
            ],
        };
        let width = if matches!(menu, Menu::Trash) {
            160.
        } else {
            140.
        };
        Some(parts::menu(*at, width, part::SIDEBAR_MENU, items, close))
    }

    fn header(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let button =
            |id: &'static str, picture: &'static str, window: &mut Window, cx: &mut App| {
                hot(id, window, cx, |button, t| {
                    button
                        .p(r(2.))
                        .m(r(-2.))
                        .rounded(r(4.))
                        .child(icon(picture, 14.).text_color(mix(c(GRAY_500), c(GRAY_300), t)))
                })
            };
        let here = cx.entity();
        div()
            .h(r(48.))
            .flex_none()
            .flex()
            .items_center()
            .px(r(20.))
            .border_b(r(1.))
            .border_color(c(GRAY_800))
            .child(
                line(self.user.clone())
                    .flex_1()
                    .sm()
                    .semibold()
                    .text_color(c(GRAY_200)),
            )
            .child(self.syncing.clone())
            .child(
                button("settings", "settings", window, cx)
                    .mr(r(10.))
                    .title(if cfg!(windows) {
                        "Settings (Ctrl+,)"
                    } else {
                        "Settings (⌘,)"
                    })
                    .button()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.store
                            .update(cx, |store, cx| store.open_settings(None, cx))
                    })),
            )
            .child(
                div()
                    .id("help button")
                    .relative()
                    .on_hover(cx.listener(|this, hovered, _, cx| {
                        this.help.0 = *hovered;
                        cx.notify()
                    }))
                    .child(
                        button("help icon", "help_circle", window, cx)
                            .button()
                            .track_focus(&self.help_keys),
                    )
                    .child(
                        canvas(
                            move |bounds, _, cx| here.update(cx, |this, _| this.help_at = bounds),
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .top(r(-2.))
                        .left(r(-2.))
                        .right(r(-2.))
                        .bottom(r(-2.)),
                    ),
            )
    }
}

/// A row that drops into place after those above it, when its section opens.
fn cascade(row: gpui::Div, id: SharedString, n: usize, stagger: f32) -> AnyElement {
    let wait = n as f32 * stagger;
    let length = wait + 160.;
    div()
        .relative()
        .child(row)
        .with_animation(
            id,
            Animation::new(Duration::from_secs_f32(length / 1000.)),
            move |row, t| {
                let t = css_ease_out(((t * length - wait) / 160.).clamp(0., 1.));
                row.opacity(t).top(r(-4. * (1. - t)))
            },
        )
        .into_any_element()
}

impl Render for Sidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.reorder.is_some() && !cx.has_active_drag() {
            self.put_down(cx);
        }
        self.sliding.retain(|_, (_, since)| since.elapsed() < SLIDE);
        let store = self.store.read(cx);
        let (counts, choices, view) = (store.counts, store.choices.clone(), store.view.clone());
        let tags = if choices.tags_collapsed {
            vec![]
        } else {
            store.tags.clone()
        };
        let tree = self.tree(cx);
        let gap = stagger(tree.len());

        let all = self.filter(View::All, "images", "All", counts.total, window, cx);
        let untagged = self.filter(
            View::Untagged,
            "tag",
            "Untagged",
            counts.untagged,
            window,
            cx,
        );
        let trash = self
            .filter(View::Trash, "trash2", "Trash", counts.trashed, window, cx)
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                    this.menu = Some((Menu::Trash, event.position));
                    cx.notify();
                }),
            );
        let boards_heading =
            self.heading("Boards", choices.boards_collapsed, window, cx, |choices| {
                choices.boards_collapsed ^= true
            });
        let tags_heading = self.heading("Tags", choices.tags_collapsed, window, cx, |choices| {
            choices.tags_collapsed ^= true
        });
        let boards: Vec<_> = if choices.boards_collapsed {
            vec![]
        } else {
            tree.into_iter()
                .enumerate()
                .map(|(n, board)| self.board(n, gap, board, window, cx))
                .collect()
        };
        let tags: Vec<_> = tags
            .into_iter()
            .enumerate()
            .map(|(n, tag)| {
                let id = tag.id.clone();
                let dot = tag
                    .color
                    .as_deref()
                    .and_then(hex)
                    .unwrap_or_else(|| srgb(0x6b7280));
                let row = self
                    .row(
                        SharedString::from(format!("tag {id}")),
                        view == View::Tag(id.clone()),
                        window,
                        cx,
                    )
                    .child(div().size(r(10.)).rounded_full().flex_none().bg(dot))
                    .child(line(tag.name).flex_1())
                    .child(self.count(tag.image_count.unwrap_or(0)))
                    .button()
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.show(View::Tag(id.clone()), cx)),
                    );
                cascade(
                    div().child(row),
                    SharedString::from(format!("row {}", tag.id)),
                    n,
                    gap,
                )
            })
            .collect();

        let help = self.help.0 || self.help.1;
        let shown = ease_to(
            "help shown",
            if help { 1. } else { 0. },
            Duration::from_millis(200),
            ease_out,
            window,
            cx,
        );
        let menu = self.menu(window, cx);
        let resize = self.store.clone();
        let here = cx.entity();
        let header = self.header(window, cx);
        let plus = div()
            .id("new board")
            .rounded(r(4.))
            .group("plus")
            .p(r(2.))
            .mr(r(-6.))
            .child(
                icon("plus", 14.)
                    .text_color(c(GRAY_500))
                    .group_hover("plus", |plus| plus.text_color(c(GRAY_300))),
            )
            .button()
            .on_click(cx.listener(|this, _, _, cx| {
                this.store.update(cx, |store, cx| {
                    store.new_board = true;
                    cx.notify()
                })
            }));

        div()
            .id("sidebar panel")
            .starts(false)
            .relative()
            .w(r(choices.sidebar_width))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .bg(c(GRAY_900))
            .border_r(r(1.))
            .border_color(c(GRAY_800))
            .child(header)
            .child(div().flex_1().min_h_0().child(parts::scroller(
                "sidebar",
                &self.scroll,
                window,
                cx,
                |room| {
                    div()
                        .px(r(8.))
                        .py(r(8.))
                        .mr(room)
                        .flex()
                        .flex_col()
                        .child(all)
                        .child(untagged.mt(r(2.)))
                        .child(trash.mt(r(2.)))
                        .child(
                            div()
                                .mt(r(2.))
                                .pt(r(16.))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .px(r(12.))
                                        .pb(r(4.))
                                        .child(boards_heading)
                                        .child(plus),
                                )
                                .children(boards),
                        )
                        .child(
                            div()
                                .mt(r(2.))
                                .pt(r(16.))
                                .child(div().flex().px(r(12.)).pb(r(4.)).child(tags_heading))
                                .children(tags),
                        )
                },
            )))
            .children(menu)
            .when(shown > 0., |sidebar| {
                sidebar.child(
                    div()
                        .id("help area")
                        .on_hover(cx.listener(|this, hovered, _, cx| {
                            this.help.1 = *hovered;
                            cx.notify()
                        }))
                        .child(self.help_card(shown)),
                )
            })
            .child(
                div()
                    .id("resize")
                    .absolute()
                    .top_0()
                    .right_0()
                    .h_full()
                    .w(r(4.))
                    .cursor_col_resize()
                    .hover(|edge| edge.bg(ca(BLUE_500, 0.4)))
                    .when(self.resizing, |edge| edge.bg(ca(BLUE_500, 0.6)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.resizing = true;
                            cx.notify();
                        }),
                    ),
            )
            .when(self.resizing, |sidebar| {
                sidebar.child(parts::while_held(
                    move |at, window, cx| {
                        let width = f32::from(at.x) * 16. / f32::from(window.rem_size());
                        resize.update(cx, |store, cx| {
                            store.set_choices(|choices| choices.sidebar_width = width, cx)
                        });
                    },
                    move |_, cx| {
                        here.update(cx, |this, cx| {
                            this.resizing = false;
                            cx.notify()
                        })
                    },
                ))
            })
    }
}
