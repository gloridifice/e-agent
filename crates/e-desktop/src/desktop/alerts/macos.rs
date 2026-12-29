use super::{Feedback, Sender};
use block2::{DynBlock, RcBlock};
use objc2::{
    AnyThread, DefinedClass, define_class, msg_send,
    rc::Retained,
    runtime::{Bool, ProtocolObject},
};
use objc2_foundation::{NSArray, NSBundle, NSError, NSObject, NSObjectProtocol, NSString};
use objc2_user_notifications::{
    UNAuthorizationOptions as Authorization, UNMutableNotificationContent, UNNotification,
    UNNotificationPresentationOptions as Presentation, UNNotificationRequest,
    UNNotificationResponse, UNNotificationSound, UNUserNotificationCenter as Center,
    UNUserNotificationCenterDelegate,
};
use std::collections::HashMap;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

define_class!(
    // SAFETY: NSObject has no subclassing requirements. Cocoa may call these methods
    // off the main thread; the only ivar is a thread-safe channel back to GPUI.
    #[unsafe(super = NSObject)]
    #[ivars = Sender<Feedback>]
    struct ESessionAlertDelegate;
    unsafe impl NSObjectProtocol for ESessionAlertDelegate {}
    unsafe impl UNUserNotificationCenterDelegate for ESessionAlertDelegate {
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn present(&self, _center: &Center, _note: &UNNotification, done: &DynBlock<dyn Fn(Presentation)>) {
            done.call((Presentation::Banner | Presentation::List | Presentation::Sound,));
        }
        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn clicked(&self, _center: &Center, response: &UNNotificationResponse, done: &DynBlock<dyn Fn()>) {
            if let Some(token) = response.notification().request().identifier().to_string().strip_prefix("session-").and_then(|s| s.parse().ok()) {
                let _ = self.ivars().try_send(Feedback::Click(token));
            }
            done.call(());
        }
    }
);

#[derive(Default)]
pub(super) struct Adapter {
    delegate: Option<Retained<ESessionAlertDelegate>>,
    active: HashMap<u64, Arc<AtomicBool>>,
}

fn identifier(token: u64) -> Retained<NSString> {
    NSString::from_str(&format!("session-{token}"))
}

fn withdraw(token: u64) {
    let ids = NSArray::from_retained_slice(&[identifier(token)]);
    let center = Center::currentNotificationCenter();
    center.removePendingNotificationRequestsWithIdentifiers(&ids);
    center.removeDeliveredNotificationsWithIdentifiers(&ids);
}

impl Adapter {
    pub(super) fn show(
        &mut self,
        token: u64,
        title: &str,
        body: &str,
        sender: Sender<Feedback>,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            NSBundle::mainBundle().bundleIdentifier().is_some(),
            "System notifications require the e Desktop application bundle"
        );
        let center = Center::currentNotificationCenter();
        if self.delegate.is_none() {
            let allocated = ESessionAlertDelegate::alloc().set_ivars(sender.clone());
            // SAFETY: initialize the allocated NSObject once and retain the weak delegate.
            let delegate: Retained<ESessionAlertDelegate> =
                unsafe { msg_send![super(allocated), init] };
            center.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            self.delegate = Some(delegate);
        }
        let active = Arc::new(AtomicBool::new(true));
        if let Some(old) = self.active.insert(token, active.clone()) {
            old.store(false, Ordering::Release);
        }
        let title = title.to_owned();
        let body = body.to_owned();
        let granted = RcBlock::new(move |allowed: Bool, _: *mut NSError| {
            let _ = sender.try_send(Feedback::Permission(allowed.as_bool()));
            if !allowed.as_bool() || !active.load(Ordering::Acquire) {
                return;
            }
            let content = UNMutableNotificationContent::new();
            content.setTitle(&NSString::from_str(&title));
            content.setBody(&NSString::from_str(&body));
            content.setSound(Some(&UNNotificationSound::defaultSound()));
            let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
                &identifier(token),
                &content,
                None,
            );
            let sender = sender.clone();
            let valid = active.clone();
            let done = RcBlock::new(move |error: *mut NSError| {
                if !valid.load(Ordering::Acquire) {
                    withdraw(token);
                } else if !error.is_null() {
                    let _ = sender.try_send(Feedback::Error(
                        "macOS could not deliver the notification".into(),
                    ));
                }
            });
            Center::currentNotificationCenter()
                .addNotificationRequest_withCompletionHandler(&request, Some(&done));
        });
        center.requestAuthorizationWithOptions_completionHandler(
            Authorization::Alert | Authorization::Sound,
            &granted,
        );
        Ok(())
    }

    pub(super) fn remove(&mut self, token: u64) {
        if let Some(active) = self.active.remove(&token) {
            active.store(false, Ordering::Release);
            withdraw(token);
        }
    }
}
