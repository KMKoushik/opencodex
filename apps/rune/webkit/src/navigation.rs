//! Wry reports committed loads, but a connection failure can precede commit.
//! Forward everything else (especially navigation policy) to its own delegate.
use objc2::{
    ClassType, DeclaredClass, MainThreadOnly, Message, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject, Sel},
};
use objc2_foundation::{
    NSDictionary, NSError, NSKeyValueChangeKey, NSKeyValueObservingOptions,
    NSObjectNSKeyValueObserverRegistration, NSString, NSURL, NSURLErrorCancelled,
    NSURLErrorFailingURLErrorKey, ns_string,
};
use objc2_web_kit::{WKNavigation, WKNavigationDelegate, WKWebView};
use std::cell::RefCell;
use wry::{WebView, WebViewExtMacOS};

pub enum Progress {
    Started,
    AddressChanged,
    Failed(Option<String>, String),
}
struct Observer {
    original: Retained<ProtocolObject<dyn WKNavigationDelegate>>,
    current: RefCell<Option<Retained<WKNavigation>>>,
    report: Box<dyn Fn(Progress)>,
}
define_class!(
    #[unsafe(super(NSObject))]
    #[name = "OpenCodexNavigationObserver"]
    #[thread_kind = MainThreadOnly]
    #[ivars = Observer]
    struct Delegate;

    // SAFETY: matching NSObject selectors; the original delegate stays alive
    // for the lifetime of this forwarding object.
    unsafe impl NSObjectProtocol for Delegate {
        #[unsafe(method(respondsToSelector:))]
        fn responds(&self, sel: Sel) -> bool {
            Self::class().responds_to(sel) || self.ivars().original.respondsToSelector(sel)
        }
    }
    impl Delegate {
        // SAFETY: all observations are on a main-thread WKWebView. No
        // change data or context pointers are dereferenced.
        #[unsafe(method(observeValueForKeyPath:ofObject:change:context:))]
        fn url_changed(
            &self,
            _: Option<&NSString>,
            _: Option<&AnyObject>,
            _: Option<&NSDictionary<NSKeyValueChangeKey, AnyObject>>,
            _: *mut std::ffi::c_void,
        ) {
            (self.ivars().report)(Progress::AddressChanged)
        }
        #[unsafe(method(forwardingTargetForSelector:))]
        fn forward(&self, _: Sel) -> &ProtocolObject<dyn WKNavigationDelegate> {
            &self.ivars().original
        }
    }
    // SAFETY: the three optional WebKit callbacks match WKNavigationDelegate;
    // WebKit delivers them on the main thread, with nullable navigation.
    unsafe impl WKNavigationDelegate for Delegate {
        #[unsafe(method(webView:didStartProvisionalNavigation:))]
        fn started(&self, _: &WKWebView, nav: Option<&WKNavigation>) {
            self.ivars().current.replace(nav.map(Message::retain));
            (self.ivars().report)(Progress::Started)
        }
        #[unsafe(method(webView:didFailProvisionalNavigation:withError:))]
        fn initial_failure(&self, _: &WKWebView, nav: Option<&WKNavigation>, error: &NSError) {
            self.failed(nav, error)
        }
        #[unsafe(method(webView:didFailNavigation:withError:))]
        fn failure(&self, _: &WKWebView, nav: Option<&WKNavigation>, error: &NSError) {
            self.failed(nav, error)
        }
    }
);
impl Delegate {
    fn failed(&self, nav: Option<&WKNavigation>, error: &NSError) {
        let state = self.ivars();
        if error.code() == NSURLErrorCancelled
            || !state
                .current
                .borrow()
                .as_deref()
                .zip(nav)
                .is_some_and(|(a, b)| std::ptr::eq(a, b))
        {
            return;
        }
        state.current.take();
        // SAFETY: this Foundation key is available on every supported macOS.
        let url = error
            .userInfo()
            .objectForKey(unsafe { NSURLErrorFailingURLErrorKey })
            .and_then(|v| v.downcast_ref::<NSURL>()?.absoluteString())
            .map(|v| v.to_string());
        (state.report)(Progress::Failed(
            url,
            error.localizedDescription().to_string(),
        ))
    }
}
pub struct Navigation {
    delegate: Retained<Delegate>,
    view: Retained<WKWebView>,
}
fn observed() -> [&'static NSString; 3] {
    [
        ns_string!("URL"),
        ns_string!("canGoBack"),
        ns_string!("canGoForward"),
    ]
}
impl Drop for Navigation {
    fn drop(&mut self) {
        // SAFETY: both objects are retained here. Unregister each key
        // before either side can be released.
        unsafe {
            for key in observed() {
                self.view.removeObserver_forKeyPath_context(
                    &self.delegate,
                    key,
                    std::ptr::null_mut(),
                );
            }
        }
    }
}
impl Navigation {
    pub fn observe(web: &WebView, report: impl Fn(Progress) + 'static) -> Option<Self> {
        let view = web.webview();
        // SAFETY: main-thread WKWebView, initialized with Wry's delegate.
        // WebKit's delegate reference is weak. The caller holds Navigation.
        unsafe {
            let original = view.navigationDelegate()?;
            let delegate = Delegate::alloc(view.mtm()).set_ivars(Observer {
                original,
                current: RefCell::default(),
                report: Box::new(report),
            });
            let delegate: Retained<Delegate> = msg_send![super(delegate), init];
            view.setNavigationDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            // WKNavigationDelegate doesn't report history.pushState or hash
            // changes. Observe WebKit's main-frame URL without page scripts.
            for key in observed() {
                view.addObserver_forKeyPath_options_context(
                    &delegate,
                    key,
                    NSKeyValueObservingOptions::empty(),
                    std::ptr::null_mut(),
                );
            }
            Some(Self {
                delegate,
                view: view.into_super(),
            })
        }
    }
    pub fn stop(&self) {
        self.delegate.ivars().current.take();
        // SAFETY: WKWebView stays retained for this main-thread call.
        unsafe { self.view.stopLoading() }
    }
}
