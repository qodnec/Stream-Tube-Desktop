//! fs-chapters (fork feature): the chapter list in fullscreen. Clicking the
//! chapter title in the player's controls slides it out from the right edge
//! while the video narrows to make room, like youtube.com.
//!
//! All of the logic lives here; the other files only have short hooks marked
//! `fs-chapters (fork feature)`. Outside fullscreen the watch page keeps its own
//! panel (`watch::toggle_chapters`), with its own open state.
use crate::i18n::t;
use crate::player::controller::player;
use crate::ui::widgets::nested_scroll;
use crate::ui::*;
use gpui_kit::*;
use std::cell::RefCell;
use std::time::{Duration, Instant};

const SLIDE: Duration = Duration::from_millis(240);

/// How far the panel is out (0 to 1), moving to `open` from where it was.
#[derive(Clone, Copy)]
struct Slide {
    open: bool,
    from: f32,
    since: Instant,
}

impl Slide {
    fn at(&self, now: Instant) -> f32 {
        let t = (now.saturating_duration_since(self.since).as_secs_f32() / SLIDE.as_secs_f32()).min(1.0);
        let to = if self.open { 1.0 } else { 0.0 };
        self.from + (to - self.from) * (1.0 - (1.0 - t).powi(3))
    }

    fn moving(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.since) < SLIDE
    }

    /// Turns around from where the panel is now, so a second click never jumps.
    fn set(&mut self, open: bool, now: Instant) {
        if self.open != open {
            *self = Slide { open, from: self.at(now), since: now };
        }
    }
}

struct State {
    slide: Slide,
    /// the video the panel was opened for: it closes when another one starts
    video: Option<String>,
    panel: Entity<Panel>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn current_video(cx: &App) -> Option<String> {
    player(cx).read(cx).video.as_ref().map(|v| v.id.clone())
}

/// A click on the player's chapter title. Returns false (do nothing) outside
/// fullscreen, where the watch page has its own panel.
pub(crate) fn toggle(window: &Window, cx: &mut App) -> bool {
    if !crate::ui::app::is_fullscreen(window, cx) {
        return false;
    }
    let now = Instant::now();
    let video = current_video(cx);
    let known = STATE.with(|s| s.borrow().is_some());
    if !known {
        let panel = cx.new(Panel::new);
        STATE.with(|s| *s.borrow_mut() = Some(State { slide: Slide { open: false, from: 0.0, since: now }, video: None, panel }));
    }
    let opened = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let s = s.as_mut()?;
        let open = !(s.slide.open && s.video == video);
        s.slide.set(open, now);
        s.video = video;
        open.then(|| s.panel.clone())
    });
    if let Some(panel) = opened {
        panel.update(cx, |p, cx| p.show_current(cx));
    }
    cx.refresh_windows();
    true
}

fn close(cx: &mut App) {
    STATE.with(|s| {
        if let Some(s) = s.borrow_mut().as_mut() {
            s.slide.set(false, Instant::now());
        }
    });
    cx.refresh_windows();
}

/// Out of fullscreen: the next time starts closed.
pub(crate) fn reset() {
    STATE.with(|s| *s.borrow_mut() = None);
}

/// The panel's width: a comfortable list, but never most of a small screen.
fn panel_width(viewport: f32, rem: f32) -> f32 {
    (rem * 25.0).min(viewport * 0.4)
}

/// The fullscreen page with the panel to its right, while it is out.
pub(crate) fn beside(page: Div, window: &mut Window, cx: &mut App) -> Div {
    let now = Instant::now();
    let video = current_video(cx);
    let still = cx.reduce_motion();
    let available = {
        let pl = player(cx).read(cx);
        pl.chapters.len() >= 2 && !crate::store::settings_snapshot().hide_chapters
    };
    let shown = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let s = s.as_mut()?;
        if s.video != video || !available {
            s.slide.set(false, now);
        }
        let moving = s.slide.moving(now) && !still;
        let out = if moving { s.slide.at(now) } else if s.slide.open { 1.0 } else { 0.0 };
        (moving || out > 0.0).then(|| (out, moving, s.panel.clone()))
    });
    let row = div().size_full().flex().child(page.flex_1().min_w_0().h_full());
    let Some((out, moving, panel)) = shown else { return row };
    if moving {
        window.request_animation_frame();
    }
    let width = panel_width(window.viewport_size().width.into(), window.rem_size().into());
    row.child(
        // the frame widens; the panel inside keeps its size, so it slides, not stretches
        div()
            .relative()
            .flex_none()
            .h_full()
            .w(px(width * out))
            .overflow_hidden()
            .child(div().absolute().top_0().left_0().w(px(width)).h_full().child(panel)),
    )
}

struct Panel {
    scroll: ScrollHandle,
    /// the chapter marked as playing, repainted when it changes
    shown: Option<usize>,
    /// the pointer is over the list: it isn't scrolled away from under it
    hovered: bool,
    _ticker: Task<()>,
}

fn chapter_at(chapters: &[crate::api::types::Chapter], time: f64) -> Option<usize> {
    chapters.iter().rposition(|c| c.start <= time + 0.01)
}

impl Panel {
    fn new(cx: &mut Context<Self>) -> Self {
        let ticker = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(500)).await;
                let alive = this.update(cx, |this, cx| {
                    let now = Self::current(cx);
                    if now != this.shown {
                        if !this.hovered {
                            this.show_current(cx);
                        }
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        });
        Self { scroll: ScrollHandle::new(), shown: None, hovered: false, _ticker: ticker }
    }

    fn current(cx: &App) -> Option<usize> {
        let pl = player(cx).read(cx);
        chapter_at(&pl.chapters, pl.time)
    }

    /// Scrolls the chapter that is playing into view.
    fn show_current(&mut self, cx: &mut Context<Self>) {
        if let Some(i) = Self::current(cx) {
            self.scroll.scroll_to_item(i);
        }
        cx.notify();
    }
}

impl Render for Panel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = pal(cx);
        let (chapters, time) = {
            let pl = player(cx).read(cx);
            (pl.chapters.clone(), pl.time)
        };
        let current = chapter_at(&chapters, time);
        self.shown = current;
        let radius = rems(0.375 * thumbnail_corner_scale());
        let count = format!("{} / {}", current.map(|c| c + 1).unwrap_or(0), chapters.len());
        let list = div()
            .id("fs-chapters-list")
            .track_scroll(&self.scroll)
            .size_full()
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .pb_2()
            .children(chapters.into_iter().enumerate().map(|(i, c)| {
                let t = c.start;
                let active = current == Some(i);
                div()
                    .id(("fs-chapter", i))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_3()
                    .px_3()
                    .py_2()
                    .cursor_pointer()
                    .when(active, |d| d.bg(p.hover))
                    .hover(move |s| s.bg(p.hover))
                    .child(match c.thumbnail {
                        Some(th) => img(SharedString::from(th)).w(px(112.)).h(px(63.)).flex_none().rounded(radius).into_any_element(),
                        None => div()
                            .w(px(28.))
                            .flex_none()
                            .text_sm()
                            .text_center()
                            .text_color(if active { p.accent } else { p.text2 })
                            .child(if active { "▶".to_string() } else { (i + 1).to_string() })
                            .into_any_element(),
                    })
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(p.text).text_ellipsis().line_clamp(2).child(c.title))
                            .child(div().text_xs().font_weight(FontWeight::MEDIUM).text_color(p.link).child(crate::api::json::format_duration(t as u64))),
                    )
                    .on_click(move |_, _, cx| {
                        player(cx).update(cx, |pl, cx| {
                            pl.seek_to(t);
                            pl.set_paused(false, cx);
                            cx.notify();
                        });
                    })
            }));
        div()
            .id("fs-chapters")
            .size_full()
            .flex()
            .flex_col()
            .bg(p.bg)
            .border_l_1()
            .border_color(p.border)
            .on_hover(cx.listener(|this, over: &bool, _, _| this.hovered = *over))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_between()
                    .px_4()
                    .py_3()
                    .border_b_1()
                    .border_color(p.border)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(div().text_base().font_weight(FontWeight::BOLD).text_color(p.text).child(t("Chapters")))
                            .child(div().text_xs().text_color(p.text2).child(count)),
                    )
                    .child(icon_button("fs-chapters-close", "x", cx).on_click(|_, _, cx| close(cx))),
            )
            .child(nested_scroll("fs-chapters-wrap", list).flex_1().min_h_0())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn the_panel_slides_out_and_back_without_jumping() {
        let t0 = Instant::now();
        let mut s = Slide { open: false, from: 0.0, since: t0 };
        s.set(true, t0);
        assert_eq!(s.at(t0), 0.0);
        let mid = t0 + SLIDE / 2;
        let half = s.at(mid);
        assert!(half > 0.0 && half < 1.0);
        // closed half way: it turns around from there
        s.set(false, mid);
        assert!((s.at(mid) - half).abs() < 1e-5);
        assert!(s.moving(mid));
        assert!(s.at(mid + SLIDE).abs() < 1e-5);
        assert!(!s.moving(mid + SLIDE));
        // asking for what it already does changes nothing
        let before = s.since;
        s.set(false, mid + SLIDE);
        assert_eq!(s.since, before);
    }

    #[::core::prelude::v1::test]
    fn the_playing_chapter_is_marked() {
        let c = |start: f64| crate::api::types::Chapter { start, ..Default::default() };
        let list = [c(0.0), c(60.0), c(120.0)];
        assert_eq!(chapter_at(&list, 0.0), Some(0));
        assert_eq!(chapter_at(&list, 60.0), Some(1));
        assert_eq!(chapter_at(&list, 500.0), Some(2));
        assert_eq!(chapter_at(&[], 5.0), None);
    }

    #[::core::prelude::v1::test]
    fn the_video_keeps_most_of_a_small_screen() {
        assert_eq!(panel_width(1512.0, 16.0), 400.0);
        assert_eq!(panel_width(720.0, 16.0), 288.0);
    }
}
