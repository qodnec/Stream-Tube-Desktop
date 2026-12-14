//! scroll-mini (fork feature): on a watch page scrolled down far enough that
//! the video is out of view (to read the comments, say), the video keeps
//! playing in a small player floating in a corner of the window, like
//! youtube.com. Scrolling back up puts it back in place.
//!
//! It reuses the mini player (`AppView::mini_view`, the same `Player`), so
//! playback never restarts: `Shell` draws that view over the floating frame
//! instead of drawing the main view over the page. All of the logic lives
//! here; the other files only have short hooks marked `scroll-mini (fork feature)`.
use crate::ui::*;
use gpui_kit::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

thread_local! {
    /// whether the floating player is shown (decided once per frame by `update`)
    static FLOATING: Cell<bool> = const { Cell::new(false) };
    /// the video whose floating player was closed with its x button
    static DISMISSED: RefCell<Option<String>> = const { RefCell::new(None) };
    /// scrolls the watch page on screen back to the top (see `register_page`)
    static BACK: RefCell<Option<Rc<dyn Fn(&mut App)>>> = const { RefCell::new(None) };
    /// the floating player just appeared or went: the mini view's hover is stale
    static HOVER_RESET: Cell<bool> = const { Cell::new(false) };
}

/// Taken by the mini player view as it renders (see `HOVER_RESET`).
pub(crate) fn take_hover_reset() -> bool {
    HOVER_RESET.with(|h| h.replace(false))
}

/// Show/hide decision from where the player slot is relative to the top of the
/// page area. Floats once three quarters of the player have scrolled away and
/// goes back once more than half of it is visible again (the gap keeps it from
/// flickering at the edge).
pub(crate) fn decide(was_floating: bool, slot_top: f32, slot_height: f32, view_top: f32) -> bool {
    if slot_height <= 0.0 {
        return false;
    }
    let hidden = ((view_top - slot_top) / slot_height).clamp(0.0, 1.0);
    if was_floating { hidden > 0.5 } else { hidden >= 0.75 }
}

/// Called by the watch page as it renders: how to scroll it back to the video.
pub(crate) fn register_page<T: 'static>(scroll: &ScrollHandle, page: WeakEntity<T>) {
    let scroll = scroll.clone();
    let back: Rc<dyn Fn(&mut App)> = Rc::new(move |cx: &mut App| {
        scroll.set_offset(point(px(0.), px(0.)));
        let _ = page.update(cx, |_, cx| cx.notify());
    });
    BACK.with(|b| *b.borrow_mut() = Some(back));
}

/// Decides, once per frame from `Shell`, whether the floating player shows.
/// `watch_video`: a watch page shows its video in place (not fullscreen, not
/// the music mode cover).
pub(crate) fn update(watch_video: bool, window: &Window, cx: &App) -> bool {
    let was = FLOATING.with(Cell::get);
    let now = watch_video && allowed(window, cx) && {
        let slot = cx.global::<crate::ui::slot::PlayerSlot>().0.get();
        let clip = cx.global::<crate::ui::slot::PageClip>().0.get();
        match (slot, clip) {
            (Some(s), Some(c)) => decide(was, s.origin.y.into(), s.size.height.into(), c.origin.y.into()),
            _ => false,
        }
    };
    if now != was {
        HOVER_RESET.with(|h| h.set(true));
    }
    FLOATING.with(|f| f.set(now));
    now
}

fn allowed(window: &Window, cx: &App) -> bool {
    if !crate::store::settings_snapshot().scroll_miniplayer
        || crate::ui::app::is_fullscreen(window, cx)
        || crate::ui::music::on(cx)
    {
        return false;
    }
    let pl = crate::player::controller::player(cx);
    if crate::ui::pip::owner(cx).as_ref() == Some(&pl) {
        return false;
    }
    let pl = pl.read(cx);
    match pl.video.as_ref() {
        Some(v) => !v.is_short && !pl.eof && DISMISSED.with(|d| d.borrow().as_deref() != Some(v.id.as_str())),
        None => false,
    }
}

/// A click on the floating player: back up to the video. Returns false (do
/// nothing) when it isn't showing.
pub(crate) fn back_to_video(cx: &mut App) -> bool {
    if !FLOATING.with(Cell::get) {
        return false;
    }
    if let Some(back) = BACK.with(|b| b.borrow().clone()) {
        back(cx);
    }
    true
}

/// The x on the floating player: hides it for the current video (playback
/// goes on in the page). Returns false (do nothing) when it isn't showing.
pub(crate) fn dismiss(cx: &App) -> bool {
    if !FLOATING.with(Cell::get) {
        return false;
    }
    let id = crate::player::controller::player(cx).read(cx).video.as_ref().map(|v| v.id.clone());
    DISMISSED.with(|d| *d.borrow_mut() = id);
    true
}

/// The floating frame (anchored like the mini player, `geom` = right, bottom,
/// width) and the mini player view drawn over it. Called only while `update`
/// says it floats.
pub(crate) fn overlay(mini_view: AnyView, geom: (f32, f32, f32), cx: &App) -> [AnyElement; 2] {
    let p = pal(cx);
    let (right, bottom, w) = geom;
    let h = w * 9.0 / 16.0;
    let pl = crate::player::controller::player(cx).read(cx);
    let (title, channel) = pl
        .video
        .as_ref()
        .map(|v| (v.title.clone(), v.channel_name.clone()))
        .unwrap_or_default();
    let slot = cx.global::<crate::ui::slot::MiniSlot>().0.clone();
    let frame = div()
        .absolute()
        .right(px(right))
        .bottom(px(bottom))
        .w(px(w))
        .rounded(crate::player::view::mini_player_radius())
        .overflow_hidden()
        .bg(p.surface2)
        .shadow_2xl()
        .border_1()
        .border_color(p.border)
        .occlude()
        .child(div().w_full().h(px(h)).child(crate::ui::slot::slot_canvas(slot.clone())))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .pl_3()
                .pr_1()
                .py_1()
                .child(
                    div()
                        .id("scroll-mini-info")
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .cursor_pointer()
                        .on_click(|_, window, cx| {
                            back_to_video(cx);
                            window.refresh();
                        })
                        .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(p.text).truncate().child(title))
                        .child(div().text_xs().text_color(p.text2).truncate().child(channel)),
                )
                .child(icon_button("scroll-mini-close", "x", cx).on_click(|_, window, cx| {
                    cx.stop_propagation();
                    dismiss(cx);
                    window.refresh();
                })),
        )
        .into_any_element();
    let video = crate::ui::slot::SlotFollower::with_slot(slot, mini_view).into_any_element();
    [frame, video]
}

#[cfg(test)]
mod tests {
    use super::decide;

    #[test]
    fn floats_only_once_the_player_has_mostly_scrolled_away() {
        // player 400px tall, page area starts at y = 100
        assert!(!decide(false, 100.0, 400.0, 100.0)); // fully visible
        assert!(!decide(false, -150.0, 400.0, 100.0)); // 250px gone: not yet
        assert!(decide(false, -200.0, 400.0, 100.0)); // 300px gone (3/4)
        assert!(decide(false, -900.0, 400.0, 100.0)); // far down in the comments
    }

    #[test]
    fn goes_back_once_more_than_half_is_visible_again() {
        assert!(decide(true, -150.0, 400.0, 100.0)); // 250px gone: stays floating
        assert!(!decide(true, -50.0, 400.0, 100.0)); // 150px gone: back in place
        assert!(!decide(true, 100.0, 400.0, 0.0)); // fully visible
    }

    #[test]
    fn no_player_no_float() {
        assert!(!decide(false, -500.0, 0.0, 100.0));
        assert!(!decide(true, -500.0, 0.0, 100.0));
    }
}
