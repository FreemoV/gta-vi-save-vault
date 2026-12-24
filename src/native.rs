//! Native Windows host. WRY embeds the existing dashboard in Evergreen WebView2;
//! the local HTTP API remains its only connection to the Rust backend.
use crate::server::Session;
use std::path::Path;
use std::sync::Arc;
use url::Url;

#[derive(Clone)]
pub struct NavigationPolicy {
    origin: String,
    session: String,
}
impl NavigationPolicy {
    pub fn new(origin: &str, session: &str) -> Self {
        Self {
            origin: origin.into(),
            session: session.into(),
        }
    }
    fn local(&self, raw: &str) -> Option<Url> {
        let url = Url::parse(raw).ok()?;
        // Raw authority must match exactly (avoid URL parser's canonicalizing
        // alternative integer/hex IP forms or credentials).
        if !raw.starts_with(&(self.origin.clone() + "/"))
            || url.origin().ascii_serialization() != self.origin
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return None;
        }
        Some(url)
    }
    pub fn document(&self, raw: &str) -> bool {
        raw == self.session
            || self.local(raw).is_some_and(|u| {
                matches!(u.path(), "/" | "/index.html")
                    && u.query().is_none()
                    && matches!(u.fragment(), None | Some("" | "vault" | "stats" | "setup"))
            })
    }
    pub fn resource(&self, raw: &str) -> bool {
        self.local(raw).is_some() || raw == "data:," || raw.starts_with("data:image/jpeg;base64,")
    }
}
pub enum NativeOutcome {
    Closed,
    Unavailable(&'static str),
    Smoke(serde_json::Value),
}
#[cfg(not(windows))]
pub fn run(
    _session: Arc<Session>,
    _profile_parent: &Path,
    _smoke: Option<Arc<dyn Fn() -> usize + Send + Sync>>,
) -> NativeOutcome {
    NativeOutcome::Unavailable("WebView2 is only available on Windows.")
}
// Use the documented DWM non-client rendering attributes rather than replacing
// Windows decorations: caption buttons, Snap Layouts, keyboard system menu,
// resize hit testing, screen readers and DPI behavior stay owned by the OS.
// https://learn.microsoft.com/en-us/windows/win32/api/dwmapi/ne-dwmapi-dwmwindowattribute
#[cfg(windows)]
fn window_chrome_policy(window: &tao::window::Window) -> (bool, bool) {
    use std::mem::size_of;
    use tao::platform::windows::WindowExtWindows;
    use windows_sys::Win32::{
        Foundation::HWND,
        UI::WindowsAndMessaging::{GetForegroundWindow, SPI_GETHIGHCONTRAST, SystemParametersInfoW},
    };

    // HIGHCONTRASTW from WinUser.h, no additional Windows crate feature needed.
    #[repr(C)]
    struct HighContrast {
        size: u32,
        flags: u32,
        scheme: *mut u16,
    }
    const HIGH_CONTRAST_ON: u32 = 1;
    let mut hc = HighContrast {
        size: size_of::<HighContrast>() as u32,
        flags: 0,
        scheme: std::ptr::null_mut(),
    };
    // SAFETY: SPI only reads the system accessibility policy into the caller's
    // correctly sized structure; zero update flags cannot change settings.
    let use_system = unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            hc.size,
            (&mut hc as *mut HighContrast).cast(),
            0,
        ) == 0
    } || hc.flags & HIGH_CONTRAST_ON != 0;
    // Tao's focus event can go false when the WebView2 child receives input.
    // The true foreground top-level HWND avoids a dim title while typing.
    let active = unsafe { GetForegroundWindow() } == window.hwnd() as HWND;
    (active, use_system)
}

#[cfg(windows)]
fn apply_window_chrome(window: &tao::window::Window, (active, use_system): (bool, bool)) -> [i32; 4] {
    use std::ffi::c_void;
    use tao::platform::windows::WindowExtWindows;
    use windows_sys::Win32::Foundation::HWND;

    // The dwmapi ABI is available on supported Windows; unsupported individual
    // attributes on earlier systems return an HRESULT and leave system defaults.
    #[link(name = "dwmapi")]
    unsafe extern "system" {
        fn DwmSetWindowAttribute(
            hwnd: HWND,
            attribute: u32,
            value: *const c_void,
            value_size: u32,
        ) -> i32;
    }

    const USE_IMMERSIVE_DARK_MODE: u32 = 20;
    const BORDER_COLOR: u32 = 34;
    const CAPTION_COLOR: u32 = 35;
    const TEXT_COLOR: u32 = 36;
    const SYSTEM_DEFAULT: u32 = 0xffff_ffff;
    const fn rgb(r: u32, g: u32, b: u32) -> u32 {
        r | (g << 8) | (b << 16)
    }
    // COLORREF is 0x00bbggrr, not CSS RGB. Use a quieter inactive frame to
    // retain visible activation feedback instead of a generic accent blue.
    let (dark, caption, text, border) = if use_system {
        (0u32, SYSTEM_DEFAULT, SYSTEM_DEFAULT, SYSTEM_DEFAULT)
    } else if active {
        (1, rgb(29, 24, 37), rgb(247, 241, 234), rgb(125, 81, 113))
    } else {
        (1, rgb(27, 24, 33), rgb(188, 184, 196), rgb(59, 49, 65))
    };
    let hwnd = window.hwnd() as HWND;
    [
        (USE_IMMERSIVE_DARK_MODE, dark),
        (CAPTION_COLOR, caption),
        (TEXT_COLOR, text),
        (BORDER_COLOR, border),
    ].map(|(attribute, value)| {
        // SAFETY: the live Tao window owns this HWND; the documented DWM
        // attributes take a 4-byte BOOL or COLORREF. No window hooks or globals.
        unsafe {
            DwmSetWindowAttribute(hwnd, attribute, (&value as *const u32).cast(), 4)
        }
    })
}

// Use the very same embedded multiresolution resource as Explorer. Tao manages
// HICON lifetimes; Windows selects/resamples the closest resource for each DPI.
#[cfg(windows)]
fn set_window_icons(window: &tao::window::Window, scale: f64) {
    use tao::{
        dpi::PhysicalSize,
        platform::windows::{IconExtWindows, WindowExtWindows},
        window::Icon,
    };
    let side = |base: f64| (base * scale).round().clamp(16., 256.) as u32;
    let load = |base: f64| {
        let n = side(base);
        Icon::from_resource(101, Some(PhysicalSize::new(n, n))).ok()
    };
    if let Some(icon) = load(16.) {
        window.set_window_icon(Some(icon));
    }
    if let Some(icon) = load(32.) {
        window.set_taskbar_icon(Some(icon));
    }
}

#[cfg(windows)]
pub fn run(
    session: Arc<Session>,
    profile_parent: &Path,
    smoke: Option<Arc<dyn Fn() -> usize + Send + Sync>>,
) -> NativeOutcome {
    use std::{
        sync::atomic::{AtomicBool, AtomicUsize, Ordering},
        sync::mpsc,
        time::{Duration, Instant},
    };
    use tao::{
        dpi::LogicalSize,
        event::{Event, WindowEvent},
        event_loop::{ControlFlow, EventLoop},
        platform::run_return::EventLoopExtRunReturn,
        window::WindowBuilder,
    };
    use webview2_com::{
        Microsoft::Web::WebView2::Win32::*, NavigationStartingEventHandler,
        WebResourceRequestedEventHandler, take_pwstr,
    };
    use windows::core::{Interface, PWSTR, w};
    use wry::{
        NewWindowResponse, PageLoadEvent, PermissionResponse, WebContext, WebViewBuilder,
        WebViewBuilderExtWindows, WebViewExtWindows,
    };
    let version = match wry::webview_version() {
        Ok(v)
            if v.split('.').count() == 4 && v.bytes().all(|b| b.is_ascii_digit() || b == b'.') =>
        {
            v
        }
        _ => {
            return NativeOutcome::Unavailable(
                "WebView2 Runtime is missing or not a production version.",
            );
        }
    };
    if crate::config::check_dir(profile_parent).is_err() {
        return NativeOutcome::Unavailable(
            "Native profile parent is not an ordinary local directory.",
        );
    }
    let profile = match tempfile::Builder::new()
        .prefix(".webview2-session-")
        .tempdir_in(profile_parent)
    {
        Ok(p) => p,
        Err(_) => {
            return NativeOutcome::Unavailable("Could not create the private WebView2 profile.");
        }
    };
    // Dedicated profile; removal on ordinary exit. Incognito would ignore this
    // custom profile directory, so explicitly isolate via WebContext instead.
    let mut context = WebContext::new(Some(profile.path().to_owned()));
    let mut event_loop = EventLoop::new();
    let test = smoke.is_some();
    let mut window = WindowBuilder::new()
        .with_title("Vice City Save Vault")
        .with_inner_size(LogicalSize::new(1230., 850.))
        .with_min_inner_size(LogicalSize::new(420., 420.))
        .with_visible(false);
    if test {
        window = window.with_position(tao::dpi::PhysicalPosition::new(-32000, -32000));
    }
    let Ok(window) = window.build(&event_loop) else {
        return NativeOutcome::Unavailable("Could not create a native Windows window.");
    };
    let mut chrome = window_chrome_policy(&window);
    apply_window_chrome(&window, chrome);
    set_window_icons(&window, window.scale_factor());
    let policy = NavigationPolicy::new(&session.origin, &session.url);
    let nav = policy.clone();
    let res_policy = policy.clone();
    let blocked = Arc::new(AtomicUsize::new(0));
    let nav_blocked = blocked.clone();
    let loaded = Arc::new(AtomicBool::new(false));
    let load_marker = loaded.clone();
    let load_origin = policy.clone();
    // WRY's default arguments disable SmartScreen, so override with only
    // no-proxy-server for exact loopback networking. Keep SmartScreen enabled.
    let builder = WebViewBuilder::new_with_web_context(&mut context)
        .with_additional_browser_args("--no-proxy-server")
        .with_devtools(false)
        .with_default_context_menus(false)
        .with_browser_accelerator_keys(false)
        .with_browser_extensions_enabled(false)
        .with_general_autofill_enabled(false)
        .with_clipboard(false)
        .with_autoplay(false)
        .with_back_forward_navigation_gestures(false)
        .with_drag_drop_handler(|_| true)
        .with_permission_handler(|_| PermissionResponse::Deny)
        .with_download_started_handler(|_, _| false)
        .with_navigation_handler(move |uri| {
            let allowed = nav.document(&uri);
            if !allowed {
                nav_blocked.fetch_add(1, Ordering::Relaxed);
            }
            allowed
        })
        .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
        .with_on_page_load_handler(move |ev, uri| {
            if matches!(ev, PageLoadEvent::Finished) && load_origin.document(&uri) {
                load_marker.store(true, Ordering::Release)
            }
        })
        .with_focused(false);
    // Build blank window, attach actual WebView2 security policy before any
    // dashboard document is loaded. No IPC handler or init scripts are registered.
    let Ok(webview) = builder.build(&window) else {
        return NativeOutcome::Unavailable("WebView2 controller initialization failed.");
    };
    let core = webview.webview();
    let env = webview.environment();
    // SAFETY: all COM calls and callbacks remain on the owning STA UI thread;
    // COM wrapper manages refcounts, PWSTR returned by COM is freed via helper.
    let guards: windows::core::Result<()> = (|| unsafe {
        let settings = core.Settings()?;
        settings.SetIsWebMessageEnabled(false)?;
        settings.SetAreHostObjectsAllowed(false)?;
        let advanced = settings.cast::<ICoreWebView2Settings4>()?;
        advanced.SetIsPasswordAutosaveEnabled(false)?;
        advanced.SetIsGeneralAutofillEnabled(false)?;
        let mut frame_token = 0i64;
        core.add_FrameNavigationStarting(
            &NavigationStartingEventHandler::create(Box::new(|_, args| {
                if let Some(args) = args {
                    args.SetCancel(true)?;
                }
                Ok(())
            })),
            &mut frame_token,
        )?;
        // Runtime 22+ catches all request source kinds incl workers. Older
        // production versions get legacy filter plus the strict CSP.
        if let Ok(v22) = core.cast::<ICoreWebView2_22>() {
            v22.AddWebResourceRequestedFilterWithRequestSourceKinds(
                w!("*"),
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
            )?;
        } else {
            core.AddWebResourceRequestedFilter(w!("*"), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL)?;
        }
        let mut resource_token = 0i64;
        core.add_WebResourceRequested(
            &WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let request = args.Request()?;
                let mut raw = PWSTR::null();
                request.Uri(&mut raw)?;
                let target = take_pwstr(raw);
                if !res_policy.resource(&target) {
                    let denied = env.CreateWebResourceResponse(
                        None,
                        403,
                        w!("Forbidden"),
                        w!("Content-Type: text/plain"),
                    )?;
                    args.SetResponse(&denied)?;
                }
                Ok(())
            })),
            &mut resource_token,
        )?;
        Ok(())
    })();
    if guards.is_err() {
        return NativeOutcome::Unavailable("WebView2 security policy initialization failed.");
    }
    // The production parent must be visible before WebView2 starts navigating.
    // Hidden-window initialization succeeded in smoke, but a normal launch
    // must not depend on a hidden parent receiving a page-load event first.
    if !test {
        window.set_title("Vice City Save Vault - Loading...");
        window.set_visible(true);
        let _ = webview.focus();
    }
    if webview.load_url(&session.url).is_err() {
        return NativeOutcome::Unavailable("Could not navigate the native dashboard.");
    }
    // Smoke only evaluates a tiny fixed DOM probe and explicit Stats button.
    // Test config is disposable; it never consults real game/account files.
    let (send, recv) = mpsc::channel::<String>();
    let mut smoke_stage = 0u8;
    let mut pending = false;
    let mut report = None;
    let mut viewport = serde_json::Value::Null;
    let mut normal_close = false;
    let mut shown = false;
    let mut fallback = false;
    let start = Instant::now();
    let mut last_chrome_check = Instant::now();
    event_loop.run_return(|event,_,flow|{
        // Reuse the host's existing event-loop wakeup. This also catches
        // contrast-theme changes that don't emit Tao's light/dark theme event.
        // Limit polling while rendering; theme notification reapplies the palette
        // even if the OS reset it without a focus or contrast transition.
        let theme_changed = matches!(&event, Event::WindowEvent {
            event: WindowEvent::ThemeChanged(_), ..
        });
        let focus_changed = matches!(&event, Event::WindowEvent {
            event: WindowEvent::Focused(_), ..
        });
        if theme_changed || focus_changed || (matches!(&event, Event::NewEvents(_))
            && last_chrome_check.elapsed() >= Duration::from_millis(250)) {
            last_chrome_check = Instant::now();
            let policy = window_chrome_policy(&window);
            if theme_changed || policy != chrome {
                chrome = policy;
                apply_window_chrome(&window, chrome);
            }
        }
        if let Event::WindowEvent {
            event: WindowEvent::ScaleFactorChanged { scale_factor, .. }, ..
        } = &event {
            set_window_icons(&window, *scale_factor);
        }
        *flow=ControlFlow::WaitUntil(Instant::now()+Duration::from_millis(if test{100}else{250}));
        if matches!(event,Event::WindowEvent{event:WindowEvent::CloseRequested,..}){
            normal_close=true;session.stop.store(true,Ordering::Release);*flow=ControlFlow::Exit;return
        }
        if session.stop.load(Ordering::Acquire){normal_close=true;*flow=ControlFlow::Exit;return}
        if start.elapsed()>Duration::from_secs(if test{40}else{25})&&!shown{
            fallback=true;*flow=ControlFlow::Exit;return
        }
        if !loaded.load(Ordering::Acquire){return}
        if !shown&&!test{window.set_title("Vice City Save Vault");shown=true;}
        let Some(count)=smoke.as_ref()else{return};
        if start.elapsed()>Duration::from_secs(40){*flow=ControlFlow::Exit;return}
        if let Ok(raw)=recv.try_recv(){
            pending=false;
            let value:serde_json::Value=serde_json::from_str(&raw).unwrap_or_default();
            if smoke_stage==0 && value["ready"]==true{
                if count()!=0{*flow=ControlFlow::Exit;return}
                viewport=serde_json::json!({"width":value["width"],"scrollWidth":value["scrollWidth"]});
                smoke_stage=1;
                let tx=send.clone();
                if webview.evaluate_script_with_callback("document.getElementById('open-stats').click();true",move|v|{let _=tx.send(v);}).is_err(){*flow=ControlFlow::Exit;return}
                pending=true;
            }else if smoke_stage==1{smoke_stage=2;}
            else if smoke_stage==2&&value==true&&count()==1{
                smoke_stage=3;
                // Invalid origin should be cancelled before a document request.
                let _=webview.load_url("https://example.invalid/vault-native-smoke");
            }else if smoke_stage==3&&value==session.origin&&blocked.load(Ordering::Acquire)>0{
                report=Some(serde_json::json!({"renderer":"Microsoft WebView2","runtime":version,
                    "statsRequests":count(),"externalNavigationBlocked":true,"bridgeDisabled":true,
                    "viewport":viewport}));
                normal_close=true;session.stop.store(true,Ordering::Release);*flow=ControlFlow::Exit;return
            }
        }
        if !pending{
            let script=match smoke_stage{
                0=>r#"({ready:document.readyState==='complete'&&!!document.getElementById('open-stats')&&!document.getElementById('open-stats').disabled&&!document.getElementById('v-vault').hidden,width:innerWidth,scrollWidth:document.documentElement.scrollWidth})"#,
                2=>"!document.getElementById('v-stats').hidden",
                3=>"location.origin",
                _=>return,
            };
            let tx=send.clone();
            if webview.evaluate_script_with_callback(script,move|v|{let _=tx.send(v);}).is_err(){*flow=ControlFlow::Exit;return}
            pending=true;
        }
    });
    drop(core);
    drop(webview);
    drop(window);
    drop(context);
    // Runtime may keep profile files briefly locked while its child process exits.
    // Retry removal via TempDir's normal cleanup; never remove a foreign path.
    let cleanup_path = profile.path().to_owned();
    if profile.close().is_err() {
        for _ in 0..10 {
            std::thread::sleep(Duration::from_millis(100));
            match std::fs::symlink_metadata(&cleanup_path) {
                Ok(m) if m.is_dir() && crate::config::ordinary(&m) => {
                    if std::fs::remove_dir_all(&cleanup_path).is_ok() {
                        break;
                    }
                }
                _ => break,
            }
        }
    }
    if test {
        return report
            .map(NativeOutcome::Smoke)
            .unwrap_or(NativeOutcome::Unavailable("Native smoke did not complete."));
    }
    if normal_close {
        NativeOutcome::Closed
    } else if fallback || !shown {
        NativeOutcome::Unavailable("The native dashboard did not finish loading.")
    } else {
        NativeOutcome::Closed
    }
}
/// No implicit browser fallback. A visible dialog asks for explicit permission
/// with No selected by default; diagnostics contain no path, URL or token.
#[cfg(windows)]
pub fn choose_browser_fallback(reason: &str) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        IDYES, MB_DEFBUTTON2, MB_ICONWARNING, MB_YESNO, MessageBoxW,
    };
    let body = format!(
        "\u{41d}\u{435} \u{443}\u{434}\u{430}\u{43b}\u{43e}\u{441}\u{44c} \u{43e}\u{442}\u{43a}\u{440}\u{44b}\u{442}\u{44c} \u{432}\u{441}\u{442}\u{440}\u{43e}\u{435}\u{43d}\u{43d}\u{43e}\u{435} \u{43e}\u{43a}\u{43d}\u{43e} WebView2.\n\n{reason}\n\n\u{41e}\u{442}\u{43a}\u{440}\u{44b}\u{442}\u{44c} \u{43f}\u{430}\u{43d}\u{435}\u{43b}\u{44c} \u{432} \u{431}\u{440}\u{430}\u{443}\u{437}\u{435}\u{440}\u{435} \u{432}\u{43c}\u{435}\u{441}\u{442}\u{43e} \u{432}\u{441}\u{442}\u{440}\u{43e}\u{435}\u{43d}\u{43d}\u{43e}\u{433}\u{43e} \u{43e}\u{43a}\u{43d}\u{430}?\n\u{41d}\u{438}\u{447}\u{435}\u{433}\u{43e} \u{43d}\u{435} \u{443}\u{441}\u{442}\u{430}\u{43d}\u{43e}\u{432}\u{43b}\u{435}\u{43d}\u{43e} \u{430}\u{432}\u{442}\u{43e}\u{43c}\u{430}\u{442}\u{438}\u{447}\u{435}\u{441}\u{43a}\u{438}."
    );
    let body: Vec<u16> = body.encode_utf16().chain(Some(0)).collect();
    let title: Vec<u16> = "Vice City Save Vault"
        .encode_utf16()
        .chain(Some(0))
        .collect();
    // SAFETY: null-terminated buffers live for the duration of the modal dialog.
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            body.as_ptr(),
            title.as_ptr(),
            MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
        ) == IDYES
    }
}
#[cfg(not(windows))]
pub fn choose_browser_fallback(_reason: &str) -> bool {
    false
}
#[cfg(windows)]
pub fn show_startup_error(reason: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONWARNING, MB_OK, MessageBoxW};
    let body: Vec<u16> = format!("\u{41d}\u{435} \u{443}\u{434}\u{430}\u{43b}\u{43e}\u{441}\u{44c} \u{437}\u{430}\u{43f}\u{443}\u{441}\u{442}\u{438}\u{442}\u{44c} Vice City Save Vault.\n\n{reason}").encode_utf16().chain(Some(0)).collect();
    let title: Vec<u16> = "Vice City Save Vault"
        .encode_utf16()
        .chain(Some(0))
        .collect();
    // SAFETY: null-terminated buffers live for the duration of this modal dialog.
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            body.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONWARNING,
        );
    }
}
#[cfg(not(windows))]
pub fn show_startup_error(reason: &str) {
    eprintln!("{reason}");
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn narrow_origin_and_no_foreign_navigation() {
        let o = "http://127.0.0.1:12345";
        let u = format!("{o}/#token=abc");
        let p = NavigationPolicy::new(o, &u);
        assert!(p.document(&u));
        assert!(p.document(&format!("{o}/#stats")));
        assert!(!p.document(&format!("{o}/api/stats")));
        assert!(!p.document("http://127.0.0.1:12346/"));
        assert!(!p.document("http://127.0.0.1:12345@evil.invalid/"));
        assert!(!p.document("http://0x7f000001:12345/"));
        assert!(!p.document("https://accounts.google.com/"));
        assert!(!p.resource("https://example.invalid/image.jpg"));
        assert!(p.resource(&format!("{o}/club-duo.webp")));
        assert!(p.resource("data:image/jpeg;base64,AA"));
    }
}
