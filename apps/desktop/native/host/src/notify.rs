//! Windows toast notifications for events the core decided to show (desktop-observer.ts).
//!
//! The AppUserModelId is Squirrel's, which existing Start-menu shortcuts carry: Windows
//! keeps per-app notification settings under it, so the user's choices survive the move
//! off Electron. Text goes into the toast XML escaped; nothing else from the core does.

use std::ffi::c_void;
use std::path::Path;
use std::sync::Arc;

use windows::Data::Xml::Dom::XmlDocument;
use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};
use windows::Win32::Foundation::CLASS_E_NOAGGREGATION;
use windows::Win32::System::Com::{
    CLSCTX_LOCAL_SERVER, COINIT_MULTITHREADED, CoInitializeEx, CoRegisterClassObject,
    IClassFactory, IClassFactory_Impl, REGCLS_MULTIPLEUSE,
};
use windows::Win32::UI::Notifications::{
    INotificationActivationCallback, INotificationActivationCallback_Impl,
    NOTIFICATION_USER_INPUT_DATA,
};
use windows::core::{BOOL, GUID, HSTRING, IUnknown, Interface, PCWSTR, Ref, implement};

use crate::win::APP_USER_MODEL_ID;

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if c.is_control() && c != '\n' => {}
            c => out.push(c),
        }
    }
    out
}

/// `open`：点了它要打开的地方（`task:<项目代码>:<任务 key>`）；None 时只把窗口叫出来。
pub fn toast_xml(title: &str, body: &str, open: Option<&str>) -> String {
    format!(
        "<toast launch=\"{}\"><visual><binding template=\"ToastGeneric\"><text>{}</text><text>{}</text></binding></visual></toast>",
        escape(open.unwrap_or_default()),
        escape(title),
        escape(body)
    )
}

fn show_toast(title: &str, body: &str, open: Option<&str>) -> windows::core::Result<()> {
    let document = XmlDocument::new()?;
    document.LoadXml(&HSTRING::from(toast_xml(title, body, open)))?;
    let toast = ToastNotification::CreateToastNotification(&document)?;
    ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(APP_USER_MODEL_ID))?
        .Show(&toast)
}

/// Logs the outcome either way, never the text (task titles stay out of the log), so
/// whether a toast actually reached Windows can be checked.
pub fn show(data_dir: &Path, title: &str, body: &str, open: Option<&str>) {
    match show_toast(title, body, open) {
        Ok(()) => crate::log(data_dir, "toast shown"),
        Err(error) => crate::log(data_dir, &format!("toast failed: {error}")),
    }
}

/// 开始菜单快捷方式上登记的点击接收者（setup 的 `TOAST_ACTIVATOR_CLSID`）。快捷方式带着它，Windows 就把
/// 点击交给这个 COM 类；没人注册它，点了就没有反应。
const ACTIVATOR: GUID = GUID::from_u128(0x69f12b18_2bbb_5b7a_98b5_b8f0246b08a6);

/// 点了通知要做的事，参数是通知里的 `open`。在 COM 的线程上调用。
pub type OnClick = Arc<dyn Fn(Option<String>) + Send + Sync>;

#[implement(INotificationActivationCallback)]
struct Activator(OnClick);

impl INotificationActivationCallback_Impl for Activator_Impl {
    fn Activate(
        &self,
        _app: &PCWSTR,
        args: &PCWSTR,
        _inputs: *const NOTIFICATION_USER_INPUT_DATA,
        _count: u32,
    ) -> windows::core::Result<()> {
        let open = if args.is_null() {
            String::new()
        } else {
            // SAFETY: 调用方给的是以 NUL 结尾的字符串，这次调用期间有效。
            unsafe { args.to_string() }.unwrap_or_default()
        };
        (self.0)((!open.is_empty()).then_some(open));
        Ok(())
    }
}

#[implement(IClassFactory)]
struct Factory(OnClick);

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(
        &self,
        outer: Ref<'_, IUnknown>,
        iid: *const GUID,
        object: *mut *mut c_void,
    ) -> windows::core::Result<()> {
        if outer.is_some() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        let activator: IUnknown = Activator(self.0.clone()).into();
        // SAFETY: iid 与 object 由 COM 给出，在这次调用里有效。
        unsafe { activator.query(iid, object).ok() }
    }

    fn LockServer(&self, _lock: BOOL) -> windows::core::Result<()> {
        Ok(())
    }
}

/// 开始接收通知点击，直到进程结束。通知中心里以前留下的通知，点了也会送到这里。
pub fn receive_clicks(data_dir: &Path, on_click: OnClick) {
    receive_clicks_as(ACTIVATOR, data_dir, on_click);
}

fn receive_clicks_as(class: GUID, data_dir: &Path, on_click: OnClick) {
    let data_dir = data_dir.to_owned();
    // 这个线程只为留住多线程套间：点击在 COM 自己的线程上到，不等界面线程。
    std::thread::spawn(move || {
        let factory: IClassFactory = Factory(on_click).into();
        // SAFETY: 本线程先初始化 COM 再注册；登记与 factory 都活到进程结束。
        let registered = unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED)
                .ok()
                .and_then(|()| {
                    CoRegisterClassObject(&class, &factory, CLSCTX_LOCAL_SERVER, REGCLS_MULTIPLEUSE)
                })
        };
        if let Err(error) = registered {
            crate::log(&data_dir, &format!("toast clicks unavailable: {error}"));
            return;
        }
        loop {
            std::thread::park();
        }
    });
}

/// Taskbar grouping and toasts attribute to the same identity as the shortcut.
pub fn set_process_identity() {
    use windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;
    let _ = unsafe { SetCurrentProcessExplicitAppUserModelID(&HSTRING::from(APP_USER_MODEL_ID)) };
}

#[cfg(test)]
mod tests {
    use std::sync::{Mutex, mpsc};
    use std::time::{Duration, Instant};

    use windows::Win32::System::Com::CoCreateInstance;

    use super::*;

    #[test]
    fn task_text_cannot_inject_toast_markup() {
        let hostile = "</text><action content='x'/> & \"q\"";
        let xml = toast_xml("A · 任务受阻", hostile, Some(hostile));
        let escaped = "&lt;/text&gt;&lt;action content=&apos;x&apos;/&gt; &amp; &quot;q&quot;";
        assert_eq!(xml.matches(escaped).count(), 2);
        assert_eq!(xml.matches("<text>").count(), 2);
        XmlDocument::new()
            .unwrap()
            .LoadXml(&HSTRING::from(xml))
            .unwrap();
    }

    /// 接收者的编号就是安装器写在快捷方式上的那个：两边不一致，点了通知就没有反应。
    #[test]
    fn the_receiver_is_the_one_on_the_shortcut() {
        let setup = include_str!("../../setup/src/env.rs");
        let id = format!("{ACTIVATOR:?}").to_lowercase();
        let line = format!("TOAST_ACTIVATOR_CLSID: &str = \"{{{id}}}\"");
        assert!(setup.contains(&line), "{line}");
    }

    /// 宿主启动时真的开始接收，并把任务地址交给「打开任务」：只写接收者不接上，点了照样没有反应。
    #[test]
    fn the_app_listens_and_opens_the_task() {
        let app = include_str!("app.rs");
        let from = app
            .find("crate::notify::receive_clicks(")
            .expect("receive_clicks");
        let wiring = &app[from..from + 400];
        for part in [
            "Some(route) => UserEvent::OpenTask(route)",
            "None => UserEvent::Second(Command::Show)",
        ] {
            assert!(wiring.contains(part), "{part}");
        }
        assert!(
            app.contains("UserEvent::OpenTask(route) => self.request_show(Some(&route), target)")
        );
        assert!(app.contains("format!(\"task:{project}:{key}\")"));
    }

    /// 和 Windows 送点击走同一条路：按编号向系统要接收者（没有写注册表），再把通知里的参数交给它。
    #[test]
    fn a_click_reaches_the_app_with_its_target() {
        let class = GUID::new().unwrap();
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        receive_clicks_as(
            class,
            &std::env::temp_dir(),
            Arc::new(move |open| tx.lock().unwrap().send(open).unwrap()),
        );
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).unwrap() };
        let deadline = Instant::now() + Duration::from_secs(10);
        let receiver: INotificationActivationCallback = loop {
            match unsafe { CoCreateInstance(&class, None, CLSCTX_LOCAL_SERVER) } {
                Ok(receiver) => break receiver,
                Err(error) if Instant::now() > deadline => panic!("{error}"),
                Err(_) => std::thread::sleep(Duration::from_millis(20)),
            }
        };
        let app = HSTRING::from(APP_USER_MODEL_ID);
        for open in [Some("task:ATM:ATM-T-1341".to_owned()), None] {
            let args = HSTRING::from(open.as_deref().unwrap_or_default());
            unsafe { receiver.Activate(&app, &args, &[]) }.unwrap();
            assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), open);
        }
    }

    /// Manual check on a machine with ATM installed: the Start-menu shortcut registers the
    /// AUMID, so the notifier resolves and reports whether the user allows notifications.
    #[test]
    #[ignore]
    fn installed_identity_resolves_to_a_notifier() {
        let notifier =
            ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(APP_USER_MODEL_ID))
                .unwrap();
        println!("notification setting: {:?}", notifier.Setting().unwrap());
    }
}
