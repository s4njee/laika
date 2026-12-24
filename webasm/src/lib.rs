//! Silverprint's Develop module in the browser: the proof of concept (see ../plan.md).

use std::borrow::Cow;

use gpui_pre::{App, AppContext, WindowOptions};
use mkit::core::theme::{ControlTokens, SHADCN_DARK, SpacingTokens, Theme, TypographyTokens};
use wasm_bindgen::prelude::*;

mod checks;
mod page;
mod view;

/// The Mac app's develop pipeline, the same files. This page uses a part of it.
#[allow(dead_code, unused_imports)]
#[path = "../../src/imaging/mod.rs"]
mod imaging;

/// The faces the page draws with. The web platform starts with no fonts at all.
pub const SANS: &str = "Inter Variable";
pub const MONO: &str = "Fira Mono";

/// The Mac app's theme (`COMPACT_DARK` in `src/ui.rs`).
const COMPACT_DARK: Theme = Theme {
    typography: TypographyTokens { caption: 11.0, body: 13.0, body_emphasis: 13.0, heading_small: 14.0, heading: 17.0, heading_large: 24.0 },
    spacing: SpacingTokens { none: 0.0, xsmall: 3.0, small: 6.0, medium: 8.0, large: 12.0, xlarge: 16.0, xxlarge: 24.0 },
    controls: ControlTokens { xsmall: 24.0, small: 26.0, medium: 28.0, large: 32.0 },
    ..SHADCN_DARK
};

#[wasm_bindgen(start)]
pub fn start() {
    gpui_platform::web_init();
    gpui_platform::single_threaded_web().run(|cx: &mut App| {
        cx.text_system()
            .add_fonts(vec![
                Cow::Borrowed(include_bytes!("../assets/fonts/InterVariable.ttf").as_slice()),
                Cow::Borrowed(include_bytes!("../assets/fonts/FiraMono-Medium.ttf").as_slice()),
            ])
            .expect("the embedded fonts load");
        mkit::core::theme::set_theme(cx, COMPACT_DARK);
        cx.bind_keys(mkit::button::default_key_bindings());
        cx.bind_keys(mkit::precision_slider::default_key_bindings());
        cx.bind_keys(mkit::segmented_control::default_key_bindings());
        cx.open_window(WindowOptions::default(), |_, cx| cx.new(view::Develop::new)).expect("open the window");
    });
}
