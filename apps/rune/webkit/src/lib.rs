//! The AppKit calls Wry does not expose: an isolated script world, view-only
//! snapshots, and a never-ordered host for opt-in offscreen rendering.
use block2::RcBlock;
use objc2::{AnyThread, MainThreadMarker, rc::Retained, runtime::AnyObject};
use objc2_app_kit::{
    NSApplication, NSBackingStoreType, NSBitmapImageFileType, NSBitmapImageRep, NSImage, NSView,
    NSWindow, NSWindowStyleMask,
};
use objc2_foundation::{
    NSDate, NSDictionary, NSError, NSNumber, NSPoint, NSRect, NSRunLoop, NSSize, NSString,
};
use objc2_web_kit::{WKContentWorld, WKSnapshotConfiguration};
use raw_window_handle::{AppKitWindowHandle, HandleError, HasWindowHandle, WindowHandle};
use wry::{WebView, WebViewExtMacOS};
mod navigation;
pub use navigation::{Navigation, Progress};

pub struct Offscreen {
    _window: Retained<NSWindow>,
    root: Retained<NSView>,
}
impl Offscreen {
    pub fn new(w: f64, h: f64) -> Self {
        let mtm = MainThreadMarker::new().expect("AppKit runs on the main thread");
        NSApplication::sharedApplication(mtm);
        let rect = NSRect::new(NSPoint::new(0., 0.), NSSize::new(w, h));
        let root = NSView::initWithFrame(mtm.alloc(), rect);
        // SAFETY: created and retained on the main thread. Never ordered,
        // and ownership stays with Retained rather than AppKit's close path.
        let window = unsafe {
            let window = NSWindow::initWithContentRect_styleMask_backing_defer(
                mtm.alloc(),
                rect,
                NSWindowStyleMask::Borderless,
                NSBackingStoreType::Buffered,
                true,
            );
            window.setReleasedWhenClosed(false);
            window
        };
        window.setContentView(Some(&root));
        Self {
            _window: window,
            root,
        }
    }
    pub fn step(&self) {
        NSRunLoop::mainRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.012));
    }
}
impl HasWindowHandle for Offscreen {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        let handle = AppKitWindowHandle::new(std::ptr::NonNull::from(&*self.root).cast());
        // SAFETY: this borrowed handle is valid for the lifetime of self.root.
        Ok(unsafe { WindowHandle::borrow_raw(handle.into()) })
    }
}

/// `body` returns JSON as a string. Page JS cannot access this WKContentWorld.
pub fn isolated(web: &WebView, body: &str, done: impl Fn(Option<String>) + 'static) {
    let mtm = MainThreadMarker::new().expect("WebKit runs on the main thread");
    let callback = RcBlock::new(move |value: *mut AnyObject, _: *mut NSError| {
        // SAFETY: WebKit lends a nullable Objective-C result during this block.
        let text = unsafe { value.as_ref() }
            .and_then(|v| v.downcast_ref::<NSString>())
            .map(|s| s.to_string());
        done(text)
    });
    // SAFETY: the view, isolated world and callback all belong to this thread;
    // WebKit copies the block, which owns its captures, until completion.
    unsafe {
        let world =
            WKContentWorld::worldWithName(&NSString::from_str("dev.opencodex.rune.review"), mtm);
        web.webview()
            .callAsyncJavaScript_arguments_inFrame_inContentWorld_completionHandler(
                &NSString::from_str(body),
                None,
                None,
                &world,
                Some(&callback),
            )
    }
}
pub fn snapshot(web: &WebView, crop: Option<[f64; 4]>, done: impl Fn(Option<Vec<u8>>) + 'static) {
    let mtm = MainThreadMarker::new().expect("WebKit runs on the main thread");
    let view = web.webview();
    let bounds = view.bounds();
    let [x, y, w, h] = crop.unwrap_or([0., 0., bounds.size.width, bounds.size.height]);
    let w = w.min(bounds.size.width - x);
    let h = h.min(bounds.size.height - y);
    if x < 0. || y < 0. || w < 1. || h < 1. || ![x, y, w, h].iter().all(|f| f.is_finite()) {
        return done(None);
    }
    let callback = RcBlock::new(move |image: *mut NSImage, _: *mut NSError| {
        // SAFETY: WKWebView supplies the borrowed image on the main thread;
        // PNG encoding uses the default properties and copies the resulting data.
        let png = unsafe { image.as_ref() }
            .and_then(|v| v.TIFFRepresentation())
            .and_then(|data| NSBitmapImageRep::initWithData(NSBitmapImageRep::alloc(), &data))
            .and_then(|bitmap| unsafe {
                bitmap.representationUsingType_properties(
                    NSBitmapImageFileType::PNG,
                    &NSDictionary::new(),
                )
            });
        done(png.map(|v| v.to_vec()))
    });
    // SAFETY: the finite rectangle is inside this view. Both the configuration
    // and the escaping block are retained by WebKit until its callback runs.
    unsafe {
        let config = WKSnapshotConfiguration::new(mtm);
        config.setRect(NSRect::new(NSPoint::new(x, y), NSSize::new(w, h)));
        config.setSnapshotWidth(Some(&NSNumber::new_f64(w * (2000. / w.max(h)).min(1.))));
        view.takeSnapshotWithConfiguration_completionHandler(Some(&config), &callback)
    }
}
