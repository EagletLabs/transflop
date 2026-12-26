//! Transflop's page: the screens, drawn with egui in the browser (WebAssembly). The files and
//! everything about them stay on the server; this asks it over `/api`.
// (Outside the browser only the tests run: much is then used by nobody.)
#![cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]

use transflop_shared::branding::Bundle;
use std::sync::OnceLock;

// A WebAssembly instance belongs to a single page. Install the package before creating any widgets.
static BRANDING: OnceLock<Bundle> = OnceLock::new();

fn branding() -> &'static Bundle {
    BRANDING.get_or_init(Bundle::default)
}

mod admin;
mod app;
mod ask;
mod download;
mod frame;
#[cfg(debug_assertions)]
mod gallery;
mod lang;
mod link;
mod mail;
mod mine;
mod net;
mod photo;
mod pictures;
mod qr;
mod send;
mod settings;
mod terms;
mod text;
mod theme;
mod themes;
mod uploads;
mod widgets;

#[cfg(target_arch = "wasm32")]
pub use in_the_browser::WebHandle;

#[cfg(target_arch = "wasm32")]
mod in_the_browser {
    use crate::app;
    use wasm_bindgen::prelude::*;

    /// What `start.js` holds on to: the running page.
    #[wasm_bindgen]
    pub struct WebHandle {
        runner: eframe::WebRunner,
    }

    #[wasm_bindgen]
    impl WebHandle {
        #[allow(clippy::new_without_default)]
        #[wasm_bindgen(constructor)]
        pub fn new() -> Self {
            Self { runner: eframe::WebRunner::new() }
        }

        /// Starts drawing into the canvas.
        pub async fn start(&self, canvas: web_sys::HtmlCanvasElement, branding: &str) -> Result<(), JsValue> {
            let bundle = serde_json::from_str(branding).map_err(|e| JsValue::from_str(&e.to_string()))?;
            crate::BRANDING.set(bundle).map_err(|_| JsValue::from_str("branding already loaded"))?;
            self.runner.start(canvas, eframe::WebOptions::default(), Box::new(|cc| Ok(Box::new(app::TransferApp::new(&cc.egui_ctx))))).await
        }

        /// What went wrong, when the page stopped.
        pub fn panic_message(&self) -> Option<String> {
            self.runner.panic_summary().map(|s| s.message())
        }
    }
}
