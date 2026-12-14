//! mac-hdr (fork feature): HDR (EDR) video on macOS.
//!
//! While an HDR stream plays on a screen with EDR headroom, mpv renders PQ /
//! BT.2020 into a half-float target, `gl_macos` hands it over as an 'RGhA'
//! surface, and the patched GPUI renderer (vendor/gpui-pre-apple) shows it
//! brighter than SDR white. Everything else keeps the 8-bit SDR path.

use std::sync::atomic::Ordering;

/// What the player last asked for, and the screen it is on.
#[derive(Default)]
pub struct HdrState {
    /// `maximumPotentialExtendedDynamicRangeColorComponentValue` of the player
    /// window's screen: 1.0 without EDR, up to 16 on XDR displays
    pub headroom: f32,
    /// the last load asked for an HDR stream
    pub requested: bool,
    /// an HDR stream plays with HDR output on
    pub active: bool,
}

/// The patched renderer can show HDR frames, unless making one failed.
pub fn supported() -> bool {
    !super::mpv::gl_macos::HDR_BROKEN.load(Ordering::Relaxed)
}

/// Whether a screen can show more than SDR white.
pub fn screen_has_edr(headroom: f32) -> bool {
    headroom > 1.0
}

pub struct Situation {
    pub enabled: bool,
    pub headroom: f32,
    pub gl_path: bool,
    pub in_pip: bool,
    pub audio_only: bool,
    pub is_short: bool,
    pub is_live: bool,
    pub hls_only: bool,
    pub offers_hdr: bool,
}

/// Whether to play this video in HDR: only regular (not live, not Shorts)
/// videos with an HDR format, on the GPU path, in the main window.
pub fn wants(s: &Situation) -> bool {
    s.enabled
        && screen_has_edr(s.headroom)
        && s.gl_path
        && !s.in_pip
        && !s.audio_only
        && !s.is_short
        && !s.is_live
        && !s.hls_only
        && s.offers_hdr
        && supported()
}

/// mpv options for HDR output (PQ, BT.2020, peak from the screen's headroom
/// with 203 nits as SDR white) or for the usual SDR output.
pub fn mpv_options(on: bool, headroom: f32) -> [(&'static str, String); 3] {
    if on {
        let peak = (203.0 * headroom.max(1.0)).round().clamp(203.0, 10000.0) as u32;
        [("target-trc", "pq".into()), ("target-prim", "bt.2020".into()), ("target-peak", peak.to_string())]
    } else {
        [("target-trc", "auto".into()), ("target-prim", "auto".into()), ("target-peak", "auto".into())]
    }
}

/// " HDR" / " SDR" after the quality in the gear menu, for videos that offer HDR.
pub fn range_label(active: bool, offers_hdr: bool) -> &'static str {
    match (offers_hdr, active) {
        (false, _) => "",
        (true, true) => " HDR",
        (true, false) => " SDR",
    }
}

/// The EDR headroom of the screen `window` is on (1.0 if unknown).
pub fn window_headroom(window: &gpui_kit::Window) -> f32 {
    use objc2::msg_send;
    use objc2::runtime::AnyObject;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let Ok(handle) = HasWindowHandle::window_handle(window) else { return 1.0 };
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else { return 1.0 };
    // SAFETY: GPUI's live AppKit handle points to its NSView, used on the main thread;
    // `window`, `screen` and the headroom are plain AppKit getters.
    unsafe {
        let view = handle.ns_view.as_ptr().cast::<AnyObject>();
        let ns_window: *mut AnyObject = msg_send![view, window];
        if ns_window.is_null() {
            return 1.0;
        }
        let screen: *mut AnyObject = msg_send![ns_window, screen];
        if screen.is_null() {
            return 1.0;
        }
        let value: f64 = msg_send![screen, maximumPotentialExtendedDynamicRangeColorComponentValue];
        value as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn situation() -> Situation {
        Situation {
            enabled: true,
            headroom: 16.0,
            gl_path: true,
            in_pip: false,
            audio_only: false,
            is_short: false,
            is_live: false,
            hls_only: false,
            offers_hdr: true,
        }
    }

    #[test]
    fn hdr_only_for_regular_hdr_videos_on_edr_screens() {
        assert!(wants(&situation()));
        let off: [fn(&mut Situation); 9] = [
            |s| s.enabled = false,
            |s| s.headroom = 1.0,
            |s| s.gl_path = false,
            |s| s.in_pip = true,
            |s| s.audio_only = true,
            |s| s.is_short = true,
            |s| s.is_live = true,
            |s| s.hls_only = true,
            |s| s.offers_hdr = false,
        ];
        for change in off {
            let mut s = situation();
            change(&mut s);
            assert!(!wants(&s));
        }
    }

    #[test]
    fn mpv_options_follow_the_screen() {
        let on = mpv_options(true, 16.0);
        assert_eq!(on[0].1, "pq");
        assert_eq!(on[1].1, "bt.2020");
        assert_eq!(on[2].1, "3248");
        assert_eq!(mpv_options(true, 0.0)[2].1, "203");
        assert!(mpv_options(false, 16.0).iter().all(|(_, v)| v == "auto"));
    }

    #[test]
    fn labels() {
        assert_eq!(range_label(true, true), " HDR");
        assert_eq!(range_label(false, true), " SDR");
        assert_eq!(range_label(true, false), "");
    }
}
