//! 系统通知。发什么由服务里的观察器决定（jobs/src/notify.rs），这里只管弹出来、点了打开哪个任务。
//! 用户没允许时系统不弹，菜单栏图标旁的数字不受影响。

use std::path::Path;

use atm_runtime::Notice;
use block2::{Block, RcBlock};
use objc2::rc::Retained;
use objc2::runtime::{Bool, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AnyThread, DefinedClass, define_class, msg_send};
use objc2_foundation::{NSError, NSString};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNMutableNotificationContent, UNNotification,
    UNNotificationPresentationOptions, UNNotificationRequest, UNNotificationResponse,
    UNNotificationSound, UNUserNotificationCenter, UNUserNotificationCenterDelegate,
};

/// 点了通知要做的事，参数是要打开的地方（`task:<项目代码>:<任务 key>`）；说的不是某个任务时是 None。
type OnClick = Box<dyn Fn(Option<String>) + Send + Sync>;

define_class!(
    // SAFETY: 父类是 NSObject，没有要守的约定；没有实现 Drop。
    #[unsafe(super(NSObject))]
    #[ivars = OnClick]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl UNUserNotificationCenterDelegate for Delegate {
        /// 不实现它，窗口在前台时系统就不弹。
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn will_present(
            &self,
            _center: &UNUserNotificationCenter,
            _notification: &UNNotification,
            done: &Block<dyn Fn(UNNotificationPresentationOptions)>,
        ) {
            done.call((UNNotificationPresentationOptions::Banner
                | UNNotificationPresentationOptions::List
                | UNNotificationPresentationOptions::Sound,));
        }

        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn clicked(
            &self,
            _center: &UNUserNotificationCenter,
            response: &UNNotificationResponse,
            done: &Block<dyn Fn()>,
        ) {
            let id = response.notification().request().identifier();
            (self.ivars())(route(&id.to_string()));
            done.call(());
        }
    }
);

/// 开始接收点击，直到进程结束。要在启动时就接上：通知中心里留着的通知，点了会先把程序打开。
pub fn receive_clicks(on_click: impl Fn(Option<String>) + Send + Sync + 'static) {
    let delegate = Delegate::alloc().set_ivars(Box::new(on_click));
    // SAFETY: NSObject 的 init。
    let delegate: Retained<Delegate> = unsafe { msg_send![super(delegate), init] };
    UNUserNotificationCenter::currentNotificationCenter()
        .setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    // 系统那边只是弱引用。
    std::mem::forget(delegate);
}

/// 让系统问一次要不要允许通知；答过以后什么都不发生。
pub fn ask() {
    UNUserNotificationCenter::currentNotificationCenter()
        .requestAuthorizationWithOptions_completionHandler(
            UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound,
            &RcBlock::new(|_: Bool, _: *mut NSError| {}),
        );
}

/// 日志只记系统收下没有，不记任务内容；用户没允许时它照样收下，只是不弹。
pub fn show(data_dir: &Path, notice: &Notice) {
    let content = UNMutableNotificationContent::new();
    content.setTitle(&NSString::from_str(&notice.title));
    content.setBody(&NSString::from_str(&notice.body));
    content.setSound(Some(&UNNotificationSound::defaultSound()));
    let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
        &NSString::from_str(&identifier(notice)),
        &content,
        None,
    );
    let data_dir = data_dir.to_owned();
    let done = RcBlock::new(move |error: *mut NSError| {
        // SAFETY: 系统给的要么是空，要么在这次调用里有效。
        match unsafe { error.as_ref() } {
            None => crate::log(&data_dir, "notification posted"),
            Some(error) => crate::log(
                &data_dir,
                &format!("notification failed: {}", error.localizedDescription()),
            ),
        }
    });
    UNUserNotificationCenter::currentNotificationCenter()
        .addNotificationRequest_withCompletionHandler(&request, Some(&done));
}

/// 通知的标识：说某个任务的就是打开它的地址。同一个任务的新通知换掉旧的那条。
fn identifier(notice: &Notice) -> String {
    match &notice.task {
        Some((project, key)) => format!("task:{project}:{key}"),
        None => notice.title.clone(),
    }
}

fn route(identifier: &str) -> Option<String> {
    identifier
        .starts_with("task:")
        .then(|| identifier.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_click_opens_the_task_the_notice_was_about() {
        let mut notice = Notice {
            title: "ATM · waiting".into(),
            body: String::new(),
            task: Some(("ATM".into(), "ATM-T-7".into())),
        };
        assert_eq!(
            route(&identifier(&notice)).as_deref(),
            Some("task:ATM:ATM-T-7")
        );
        notice.task = None;
        assert_eq!(route(&identifier(&notice)), None);
    }
}
