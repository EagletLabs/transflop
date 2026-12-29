//! Asking the server, and the few things only the browser can do (`static/start.js` has the other half). Outside
//! the browser, where only the tests run, all of it does nothing. Screens ask through `View` in `app.rs`, which
//! notices a session that ended; what is here is for the rest.
//!
//! | For | |
//! | --- | --- |
//! | files | `pick`, `pick_folder` (they come to `Screen::files`), `read` some bytes, `make_file` from bytes and parts of another, `send_part`, `picture_of` |
//! | the server | `ask`, `get`, `bytes`, `spawn`, `pause`, `online` |
//! | giving something | `copy`, `download` an address, `save` bytes as a file, `go` (`mailto:`), `open_tab` |
//! | the clock | `now`; as words: `Words::when`, `day`, `time` in `lang.rs` |
//! | chance | `random` |

use transflop_shared::{Problem, Why};

/// What came back; `status` 0: the server couldn't be reached.
pub struct Answer {
    pub status: u16,
    pub body: String,
}

/// Why something didn't work out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum No {
    Unreachable,
    Why(Why),
}

impl Answer {
    pub fn read<T: serde::de::DeserializeOwned>(&self) -> Result<T, No> {
        match self.status {
            0 => Err(No::Unreachable),
            200 => serde_json::from_str(&self.body).map_err(|_| No::Why(Why::Failed)),
            // (An error that isn't the server's own comes from a proxy in front of it.)
            502..=504 => Err(serde_json::from_str::<Problem>(&self.body).map(|p| No::Why(p.why)).unwrap_or(No::Unreachable)),
            _ => Err(No::Why(serde_json::from_str::<Problem>(&self.body).map(|p| p.why).unwrap_or(Why::Failed))),
        }
    }
}

/// A file someone chose, dropped or pasted; nothing of it is read yet.
#[derive(Clone)]
pub struct Picked {
    pub file: File,
    pub name: String,
    /// The folders it is in ("Photos/2026"), or empty.
    pub path: String,
    pub size: u64,
    /// What the browser says it is ("image/png"), or empty.
    pub kind: String,
    /// When it was changed last, in seconds since 1970.
    pub changed: u64,
    pub pasted: bool,
}

/// How a moment is said: "Sun 27 Dec, 14:40", "24 December 2026", "14:52".
#[derive(Clone, Copy)]
pub enum Said {
    When,
    Day,
    Time,
}

/// A piece of a file that is made in the page.
pub enum Piece<'a> {
    Bytes(&'a [u8]),
    /// From the one place to the other in this file; it isn't read for that.
    Of(&'a File, u64, u64),
}

#[cfg(target_arch = "wasm32")]
pub use browser::*;
#[cfg(not(target_arch = "wasm32"))]
pub use nowhere::*;

#[cfg(target_arch = "wasm32")]
mod browser {
    use super::{Answer, Picked, Piece, Said};
    use transflop_shared::{HEADER, TOKEN_HEADER};
    use js_sys::{Array, Reflect, Uint8Array};
    use wasm_bindgen::prelude::*;
    use wasm_bindgen_futures::JsFuture;

    /// A file on this computer, not read yet.
    pub type File = web_sys::File;

    #[wasm_bindgen]
    extern "C" {
        #[wasm_bindgen(js_namespace = window, js_name = transferSend)]
        fn js_send(url: &str, headers: &JsValue, body: &JsValue, progress: &JsValue) -> js_sys::Promise;
        #[wasm_bindgen(js_namespace = window, js_name = transferDecode)]
        fn js_decode(blob: &JsValue, most: u32) -> js_sys::Promise;
        #[wasm_bindgen(js_namespace = window, js_name = transferRead)]
        fn js_read(file: &File, from: f64, to: f64) -> js_sys::Promise;
        #[wasm_bindgen(js_namespace = window, js_name = transferMake)]
        fn js_make(pieces: &Array, name: &str, kind: &str) -> File;
        #[wasm_bindgen(catch, js_namespace = window, js_name = transferEditNotice)]
        fn js_edit_notice() -> Result<js_sys::Promise, JsValue>;
        #[wasm_bindgen(js_namespace = window, js_name = transferCopy)]
        fn js_copy(text: &str) -> js_sys::Promise;
        #[wasm_bindgen(js_namespace = window, js_name = transferPick)]
        fn js_pick(folder: bool);
        #[wasm_bindgen(js_namespace = window, js_name = transferBusy)]
        fn js_busy(on: bool);
        #[wasm_bindgen(js_namespace = window, js_name = transferListen)]
        fn js_listen(files: &JsValue, address: &JsValue, back: &JsValue);
        #[wasm_bindgen(js_namespace = window, js_name = transferPush)]
        fn js_push(path: &str);
        #[wasm_bindgen(js_namespace = window, js_name = transferTitle)]
        fn js_title(title: &str);
        #[wasm_bindgen(js_namespace = window, js_name = transferLanguage)]
        fn js_language() -> String;
        #[wasm_bindgen(js_namespace = window, js_name = transferLanguagePinned)]
        pub fn language_pinned() -> bool;
        #[wasm_bindgen(js_namespace = window, js_name = transferTheme)]
        pub fn theme() -> String;
        #[wasm_bindgen(js_namespace = window, js_name = transferKeepTheme)]
        pub fn keep_theme(id: &str);
        #[wasm_bindgen(js_namespace = window, js_name = transferDark)]
        pub fn system_dark() -> bool;
        #[wasm_bindgen(js_namespace = window, js_name = transferKeepLanguage)]
        fn js_keep_language(code: &str);
        #[wasm_bindgen(js_namespace = window, js_name = transferSignIn)]
        fn js_sign_in(path: &str, aside: bool);
        #[wasm_bindgen(js_namespace = window, js_name = transferSignedOut)]
        fn js_signed_out() -> bool;
        #[wasm_bindgen(js_namespace = window, js_name = transferKeepSignedOut)]
        fn js_keep_signed_out(on: bool);
        #[wasm_bindgen(js_namespace = window, js_name = transferDownload)]
        fn js_download(url: &str);
        #[wasm_bindgen(js_namespace = window, js_name = transferSave)]
        fn js_save(name: &str, kind: &str, bytes: &Uint8Array);
        #[wasm_bindgen(js_namespace = window, js_name = transferSaid)]
        fn js_said(seconds: f64, language: &str, how: &str) -> String;
    }

    pub fn spawn(work: impl std::future::Future<Output = ()> + 'static) {
        wasm_bindgen_futures::spawn_local(work);
    }

    pub async fn edit_notice() -> bool {
        let Ok(dialog) = js_edit_notice() else { return false };
        JsFuture::from(dialog).await.is_ok()
    }

    async fn send(url: &str, token: Option<&str>, body: &JsValue, progress: &JsValue) -> Answer {
        let headers = js_sys::Object::new();
        let _ = Reflect::set(&headers, &HEADER.into(), &"1".into());
        if let Some(t) = token {
            let _ = Reflect::set(&headers, &TOKEN_HEADER.into(), &t.into());
        }
        let got = JsFuture::from(js_send(url, &headers, body, progress)).await.map(|v| Array::from(&v)).unwrap_or_default();
        Answer { status: got.get(0).as_f64().unwrap_or(0.0) as u16, body: got.get(1).as_string().unwrap_or_default() }
    }

    /// Asks the server something, in JSON.
    pub async fn ask<T: serde::Serialize>(url: &str, token: Option<&str>, what: &T) -> Answer {
        send(url, token, &serde_json::to_string(what).unwrap_or_default().into(), &JsValue::NULL).await
    }

    /// What the server says without being told anything.
    pub async fn get(url: &str) -> Answer {
        send(url, None, &JsValue::UNDEFINED, &JsValue::NULL).await
    }

    /// Sends the bytes of a file from `at` to `to`; `progress` hears how many of them are gone, and says whether the rest
    /// still has to go: with false it's broken off (status 0).
    pub async fn send_part(url: &str, token: &str, file: &File, at: u64, to: u64, progress: impl FnMut(f64) -> bool + 'static) -> Answer {
        let Ok(part) = file.slice_with_f64_and_f64(at as f64, to as f64) else { return Answer { status: 0, body: String::new() } };
        let progress = Closure::<dyn FnMut(f64) -> bool>::new(progress);
        send(url, Some(token), &part, progress.as_ref()).await
    }

    pub async fn pause(ms: i32) {
        let promise = js_sys::Promise::new(&mut |resolve, _| {
            if let Some(w) = web_sys::window() {
                let _ = w.set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, ms);
            }
        });
        let _ = JsFuture::from(promise).await;
    }

    /// The bytes behind an address, or None.
    pub async fn bytes(url: &str) -> Option<Vec<u8>> {
        let r: web_sys::Response = JsFuture::from(web_sys::window()?.fetch_with_str(url)).await.ok()?.dyn_into().ok()?;
        if r.status() != 200 {
            return None;
        }
        Some(Uint8Array::new(&JsFuture::from(r.array_buffer().ok()?).await.ok()?).to_vec())
    }

    /// The bytes of a file from `at` to `to`. None: it can't be read (it was moved, or changed since it was chosen).
    pub async fn read(file: &File, at: u64, to: u64) -> Option<Vec<u8>> {
        Some(JsFuture::from(js_read(file, at as f64, to as f64)).await.ok()?.dyn_into::<Uint8Array>().ok()?.to_vec())
    }

    /// A file put together in the page, to send like any other.
    pub fn make_file(pieces: &[Piece], name: &str, kind: &str) -> File {
        let all = Array::new();
        for p in pieces {
            match p {
                Piece::Bytes(b) => all.push(&Uint8Array::from(*b)),
                Piece::Of(f, at, to) => all.push(&f.slice_with_f64_and_f64(*at as f64, *to as f64).map(JsValue::from).unwrap_or_default()),
            };
        }
        js_make(&all, name, kind)
    }


    async fn decode(blob: &JsValue, most: u32) -> Option<egui::ColorImage> {
        let got = Array::from(&JsFuture::from(js_decode(blob, most)).await.ok()?);
        let (w, h) = (got.get(0).as_f64()? as usize, got.get(1).as_f64()? as usize);
        let pixels = got.get(2).dyn_into::<Uint8Array>().ok()?.to_vec();
        (pixels.len() == w * h * 4).then(|| egui::ColorImage::from_rgba_unmultiplied([w, h], &pixels))
    }

    /// A picture read by the browser, made smaller when it is wider or higher than `most`.
    pub async fn picture(bytes: &[u8], most: u32) -> Option<egui::ColorImage> {
        decode(&Uint8Array::from(bytes), most).await
    }

    pub async fn picture_of(file: &File, most: u32) -> Option<egui::ColorImage> {
        decode(file, most).await
    }

    pub async fn copy(text: &str) -> bool {
        JsFuture::from(js_copy(text)).await.is_ok_and(|v| v.is_truthy())
    }

    /// Asks the person for files; they come to the screen in view. Only right after something was pressed.
    pub fn pick() {
        js_pick(false);
    }

    /// The same for a folder with everything in it.
    pub fn pick_folder() {
        js_pick(true);
    }

    /// Whether leaving the page would throw something away: the browser then asks first. (`app.rs` calls it.)
    pub fn busy(on: bool) {
        js_busy(on);
    }

    fn picked(v: JsValue) -> Option<Picked> {
        let get = |k: &str| Reflect::get(&v, &k.into()).ok();
        let file: File = get("file")?.dyn_into().ok()?;
        Some(Picked {
            name: file.name(),
            path: get("path")?.as_string().unwrap_or_default(),
            size: file.size() as u64,
            kind: file.type_(),
            changed: (file.last_modified() / 1000.0) as u64,
            pasted: get("pasted")?.is_truthy(),
            file,
        })
    }

    /// `files`: what is chosen, dropped (also what is in a folder) or pasted. `address`: back or forward was pressed.
    /// `back`: the page came back into view, or someone signed in in the window beside it.
    pub fn listen(mut files: impl FnMut(Vec<Picked>) + 'static, address: impl FnMut() + 'static, back: impl FnMut() + 'static) {
        let files = Closure::<dyn FnMut(Array)>::new(move |all: Array| files(all.iter().filter_map(picked).collect()));
        let (address, back) = (Closure::<dyn FnMut()>::new(address), Closure::<dyn FnMut()>::new(back));
        js_listen(files.as_ref(), address.as_ref(), back.as_ref());
        files.forget();
        address.forget();
        back.forget();
    }

    pub fn online() -> bool {
        web_sys::window().is_none_or(|w| w.navigator().on_line())
    }

    /// The language someone chose here before (a two-letter code), or nothing.
    pub fn language() -> String {
        js_language()
    }

    /// Remembers it for a year, where the server can read it too; the whole page is in it now.
    pub fn keep_language(code: &str) {
        js_keep_language(code);
    }

    /// "https://transfer.example.com" and "/k3v9…"
    pub fn address() -> (String, String) {
        let l = web_sys::window().map(|w| w.location());
        let part = |f: fn(&web_sys::Location) -> Result<String, JsValue>| l.as_ref().and_then(|l| f(l).ok()).unwrap_or_default();
        (part(web_sys::Location::origin), part(web_sys::Location::pathname))
    }

    /// Another address in the bar; the page stays as it is.
    pub fn push(path: &str) {
        js_push(path);
    }

    pub fn page_title(title: &str) {
        js_title(title);
    }

    /// Leaves for the sign-in, which brings the person back to `path`. `aside`: in a window beside this page.
    pub fn sign_in(path: &str, aside: bool) {
        js_sign_in(path, aside);
    }

    /// Whether the person signed out in this tab, and nobody signed in since. A reload doesn't forget it.
    pub fn signed_out() -> bool {
        js_signed_out()
    }

    pub fn keep_signed_out(on: bool) {
        js_keep_signed_out(on);
    }

    /// Follows an address that isn't a page of ours (`mailto:…`).
    pub fn go(url: &str) {
        if let Some(w) = web_sys::window() {
            let _ = w.location().set_href(url);
        }
    }

    pub fn reload() {
        if let Some(w) = web_sys::window() {
            let _ = w.location().reload();
        }
    }

    pub fn open_tab(url: &str) {
        if let Some(w) = web_sys::window() {
            let _ = w.open_with_url_and_target_and_features(url, "_blank", "noopener");
        }
    }

    /// Downloads what is behind an address of ours; the page stays, also while files are on their way.
    pub fn download(url: &str) {
        js_download(url);
    }

    /// Gives the person a file made in the page.
    pub fn save(name: &str, kind: &str, bytes: &[u8]) {
        js_save(name, kind, &Uint8Array::from(bytes));
    }

    /// Bytes by chance, good enough for passwords. None: this browser has none; then nothing may be made with them.
    pub fn random(count: usize) -> Option<Vec<u8>> {
        let mut bytes = vec![0u8; count];
        web_sys::window()?.crypto().ok()?.get_random_values_with_u8_array(&mut bytes).ok()?;
        Some(bytes)
    }

    pub fn visible() -> bool {
        web_sys::window().and_then(|w| w.document()).is_some_and(|d| !d.hidden())
    }

    /// The local clock at the start of an activity bucket, including daylight saving.
    pub fn local_clock(at: u64) -> u64 {
        let date = js_sys::Date::new(&((at as f64 * 1000.0).into()));
        at.saturating_add_signed(-(date.get_timezone_offset() as i64) * 60)
    }

    /// Seconds since 1970, by this computer's clock.
    pub fn now() -> u64 {
        (js_sys::Date::now() / 1000.0) as u64
    }

    /// A moment in words, the time here. `Words` has this with its own language filled in.
    pub fn said(seconds: u64, language: &str, how: Said) -> String {
        let how = match how {
            Said::When => "when",
            Said::Day => "day",
            Said::Time => "time",
        };
        js_said(seconds as f64, language, how)
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod nowhere {
    use super::{Answer, Picked, Piece, Said};

    #[derive(Clone)]
    pub struct File;

    pub fn spawn(_: impl std::future::Future<Output = ()> + 'static) {}
    pub async fn edit_notice() -> bool { false }
    fn none() -> Answer {
        Answer { status: 0, body: String::new() }
    }
    pub async fn ask<T: serde::Serialize>(_: &str, _: Option<&str>, _: &T) -> Answer {
        none()
    }
    pub async fn get(_: &str) -> Answer {
        none()
    }
    pub async fn send_part(_: &str, _: &str, _: &File, _: u64, _: u64, _: impl FnMut(f64) -> bool + 'static) -> Answer {
        none()
    }
    pub async fn pause(_: i32) {}
    pub async fn bytes(_: &str) -> Option<Vec<u8>> {
        None
    }
    pub async fn read(_: &File, _: u64, _: u64) -> Option<Vec<u8>> {
        None
    }
    pub fn make_file(_: &[Piece], _: &str, _: &str) -> File {
        File
    }
    pub fn size_of(_: &File) -> u64 {
        0
    }
    pub async fn picture(_: &[u8], _: u32) -> Option<egui::ColorImage> {
        None
    }
    pub async fn picture_of(_: &File, _: u32) -> Option<egui::ColorImage> {
        None
    }
    pub async fn copy(_: &str) -> bool {
        false
    }
    pub fn pick() {}
    pub fn pick_folder() {}
    pub fn busy(_: bool) {}
    pub fn listen(_: impl FnMut(Vec<Picked>) + 'static, _: impl FnMut() + 'static, _: impl FnMut() + 'static) {}
    pub fn online() -> bool {
        true
    }
    pub fn language() -> String {
        String::new()
    }
    pub fn language_pinned() -> bool { false }
    pub fn keep_language(_: &str) {}
    pub fn theme() -> String { String::new() }
    pub fn keep_theme(_: &str) {}
    pub fn system_dark() -> bool { false }
    pub fn address() -> (String, String) {
        Default::default()
    }
    pub fn push(_: &str) {}
    pub fn page_title(_: &str) {}
    pub fn sign_in(_: &str, _: bool) {}
    thread_local!(static SIGNED_OUT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });
    pub fn signed_out() -> bool {
        SIGNED_OUT.get()
    }
    pub fn keep_signed_out(on: bool) {
        SIGNED_OUT.set(on);
    }
    pub fn go(_: &str) {}
    pub fn reload() {}
    pub fn open_tab(_: &str) {}
    pub fn download(_: &str) {}
    pub fn save(_: &str, _: &str, _: &[u8]) {}
    pub fn random(_: usize) -> Option<Vec<u8>> {
        None
    }
    pub fn visible() -> bool { true }
    pub fn local_clock(at: u64) -> u64 { at }
    pub fn now() -> u64 {
        1_798_119_600
    }
    /// (As long as the longest the browser says, for the test of the widths.)
    pub fn said(_: u64, _: &str, how: Said) -> String {
        match how {
            Said::When => "wo 30 sep, 20:48",
            Said::Day => "30 september 2026",
            Said::Time => "20:48",
        }
        .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_are_understood() {
        let a = |status, body: &str| Answer { status, body: body.into() }.read::<bool>();
        assert_eq!(a(200, "true"), Ok(true));
        assert_eq!(a(0, ""), Err(No::Unreachable));
        assert_eq!(a(502, "<html>"), Err(No::Unreachable));
        assert_eq!(a(503, r#"{"why":"busy"}"#), Err(No::Why(Why::Busy)));
        assert_eq!(a(401, r#"{"why":"wrong_password"}"#), Err(No::Why(Why::WrongPassword)));
        assert_eq!(a(401, r#"{"why":"sign_in"}"#), Err(No::Why(Why::SignIn)));
        assert_eq!(a(413, "<html>too large</html>"), Err(No::Why(Why::Failed)));
    }
}
