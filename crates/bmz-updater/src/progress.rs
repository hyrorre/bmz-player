//! Progress and messages while the helper applies a portable update.
//!
//! The player has already closed its window at this point. On Windows the helper shows its own
//! progress window until the restarted player is ready. The Linux helper cannot load a GUI
//! library, so the player starts its own progress window there, which shows what the helper
//! reports (`linux_tar::Report`). The player resolves the texts in its language and passes them
//! in the request, so the helper needs no message catalog. A request without texts uses the
//! English defaults.

use serde::{Deserialize, Serialize};
use std::path::Path;

/// Texts of the progress window and of the messages after it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ApplyTexts {
    pub title: String,
    /// The dialog does not wrap its lines, so the notice takes two short ones.
    pub notice: String,
    pub keep_closed: String,
    pub waiting: String,
    pub verifying: String,
    pub replacing: String,
    pub checking: String,
    /// Removing the files the update replaced (Linux).
    pub cleaning: String,
    pub starting: String,
    pub failed: String,
    pub unchanged: String,
    pub recovery: String,
    pub restart_failed: String,
    /// The helper stopped before it could finish or undo the update (Linux).
    pub interrupted: String,
    pub details: String,
    /// The button that closes a message in the Linux progress window.
    pub close: String,
}

impl Default for ApplyTexts {
    fn default() -> Self {
        Self {
            title: "BMZ Player Update".into(),
            notice: "BMZ Player restarts when the update is complete.".into(),
            keep_closed: "Do not start BMZ Player until this window closes.".into(),
            waiting: "Waiting for BMZ Player to close.".into(),
            verifying: "Checking the update files.".into(),
            replacing: "Replacing files.".into(),
            checking: "Checking that the new version starts.".into(),
            cleaning: "Removing the old files.".into(),
            starting: "Starting BMZ Player.".into(),
            failed: "BMZ Player could not be updated.".into(),
            unchanged: "You can keep using the previous version.".into(),
            recovery: "Run the following command in PowerShell to recover, then start BMZ Player."
                .into(),
            restart_failed: "The update is complete, but BMZ Player could not be started. \
                             Start BMZ Player manually."
                .into(),
            interrupted: "The update was interrupted. Start BMZ Player again: it finishes or \
                          undoes the update first."
                .into(),
            details: "Details:".into(),
            close: "Close".into(),
        }
    }
}

impl ApplyTexts {
    /// The line that a progress window shows for `stage`.
    pub fn stage(&self, stage: ApplyStage) -> &str {
        match stage {
            ApplyStage::Waiting => &self.waiting,
            ApplyStage::Verifying => &self.verifying,
            ApplyStage::Replacing => &self.replacing,
            ApplyStage::Checking => &self.checking,
            ApplyStage::Cleaning => &self.cleaning,
            ApplyStage::Starting => &self.starting,
        }
    }

    /// The message after a failed update. `recover` is the command to run when the rollback
    /// did not finish; without it the previous version is still in place.
    pub fn failure_message(&self, recover: Option<&str>, error: &anyhow::Error) -> String {
        let next = match recover {
            Some(command) => format!("{}\n{command}", self.recovery),
            None => self.unchanged.clone(),
        };
        format!("{}\n{next}\n\n{}\n{error:#}", self.failed, self.details)
    }

    pub fn restart_failure_message(&self, error: &anyhow::Error) -> String {
        format!("{}\n\n{}\n{error:#}", self.restart_failed, self.details)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApplyStage {
    /// Waiting until every BMZ process has released the installation.
    Waiting,
    Verifying,
    Replacing,
    /// Starting the new executable once to check that its libraries load.
    Checking,
    /// Removing the backups of replaced files that the user did not change (Linux).
    Cleaning,
    /// Waiting until the restarted player can take input.
    Starting,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ApplyProgress {
    pub stage: ApplyStage,
    pub done: u64,
    pub total: u64,
}

impl ApplyProgress {
    /// A stage without a measurable amount of work. The bar shows it as empty or full.
    pub fn at(stage: ApplyStage, complete: bool) -> Self {
        Self { stage, done: u64::from(complete), total: 1 }
    }
}

/// The progress window. Without a desktop session it shows nothing and the update continues.
pub struct ProgressWindow {
    #[cfg(windows)]
    inner: window::Window,
}

impl ProgressWindow {
    pub fn open(texts: &ApplyTexts) -> Self {
        #[cfg(windows)]
        {
            Self { inner: window::Window::open(texts) }
        }
        #[cfg(not(windows))]
        {
            let _ = texts;
            Self {}
        }
    }

    pub fn update(&self, progress: ApplyProgress) {
        #[cfg(windows)]
        self.inner.update(progress);
        #[cfg(not(windows))]
        let _ = progress;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageKind {
    Warning,
    Error,
}

/// Shows a message box. The message also goes to stderr for logs and non-Windows test runs.
pub fn show_message(title: &str, message: &str, kind: MessageKind) {
    eprintln!("{message}");
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            MB_ICONERROR, MB_ICONWARNING, MB_OK, MB_SETFOREGROUND, MB_TOPMOST, MessageBoxW,
        };
        let icon = match kind {
            MessageKind::Warning => MB_ICONWARNING,
            MessageKind::Error => MB_ICONERROR,
        };
        // The message has no owner window: the progress window has just closed, and BMZ starts
        // again only after the message. It asks to come to the front so it is not left behind.
        let style = MB_OK | icon | MB_TOPMOST | MB_SETFOREGROUND;
        let message: Vec<u16> = message.encode_utf16().chain(Some(0)).collect();
        let title: Vec<u16> = title.encode_utf16().chain(Some(0)).collect();
        // SAFETY: both strings are NUL-terminated UTF-16 that outlive the call.
        unsafe {
            MessageBoxW(std::ptr::null_mut(), message.as_ptr(), title.as_ptr(), style);
        }
    }
    #[cfg(not(windows))]
    let _ = (title, kind);
}

/// Draws this process's windows at the display's scale instead of stretching them.
/// The per-monitor API is missing on Windows 8.1, so the helper uses the system scale.
pub fn use_display_scale() {
    #[cfg(windows)]
    // SAFETY: no arguments; it only changes how windows of this process are scaled.
    unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::SetProcessDPIAware();
    }
}

/// A path as people type it: without the `\\?\` prefix of a canonical Windows path.
pub(crate) fn display_path(path: &Path) -> String {
    let text = path.display().to_string();
    if let Some(unc) = text.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else if let Some(local) = text.strip_prefix(r"\\?\") {
        local.to_owned()
    } else {
        text
    }
}

#[cfg(windows)]
mod window {
    use super::{ApplyProgress, ApplyStage, ApplyTexts};
    use std::sync::mpsc::{self, Receiver, Sender};
    use std::thread::JoinHandle;
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize,
    };
    use windows::Win32::UI::Shell::{
        CLSID_ProgressDialog, IProgressDialog, PROGDLG_NOCANCEL, PROGDLG_NOMINIMIZE,
    };
    use windows::core::HSTRING;

    /// The dialog lives on its own thread with its own COM apartment, so the file operations
    /// never wait for it.
    pub(super) struct Window {
        sender: Option<Sender<ApplyProgress>>,
        thread: Option<JoinHandle<()>>,
    }

    impl Window {
        pub(super) fn open(texts: &ApplyTexts) -> Self {
            let (sender, receiver) = mpsc::channel();
            let texts = texts.clone();
            let thread = std::thread::Builder::new()
                .name("bmz-update-progress".to_string())
                .spawn(move || run(&receiver, &texts))
                .ok();
            Self { sender: thread.is_some().then_some(sender), thread }
        }

        pub(super) fn update(&self, progress: ApplyProgress) {
            if let Some(sender) = &self.sender {
                let _ = sender.send(progress);
            }
        }
    }

    impl Drop for Window {
        fn drop(&mut self) {
            // Closing the channel ends the thread, which closes the dialog.
            self.sender.take();
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    fn run(receiver: &Receiver<ApplyProgress>, texts: &ApplyTexts) {
        // SAFETY: the thread initializes its own STA and pairs it with CoUninitialize below.
        let initialized = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
        // Without a dialog, keep draining the channel so the update never waits for it.
        let dialog = if initialized { open_dialog(texts) } else { None };
        let mut shown: Option<ApplyStage> = None;
        while let Ok(mut latest) = receiver.recv() {
            // Only the newest of the queued updates matters.
            while let Ok(progress) = receiver.try_recv() {
                latest = progress;
            }
            let Some(dialog) = &dialog else { continue };
            // SAFETY: the dialog was created on this thread; strings outlive each call.
            unsafe {
                if shown != Some(latest.stage) {
                    let line = HSTRING::from(texts.stage(latest.stage));
                    let _ = dialog.SetLine(1, &line, false, None);
                    shown = Some(latest.stage);
                }
                let _ = dialog.SetProgress64(latest.done, latest.total.max(1));
            }
        }
        if let Some(dialog) = dialog {
            // SAFETY: as above.
            unsafe {
                let _ = dialog.StopProgressDialog();
            }
            drop(dialog);
        }
        if initialized {
            // SAFETY: pairs with the successful CoInitializeEx; the dialog is already released.
            unsafe { CoUninitialize() };
        }
    }

    fn open_dialog(texts: &ApplyTexts) -> Option<IProgressDialog> {
        // SAFETY: called on the STA thread; strings outlive each call.
        unsafe {
            let dialog: IProgressDialog =
                CoCreateInstance(&CLSID_ProgressDialog, None, CLSCTX_INPROC_SERVER).ok()?;
            let _ = dialog.SetTitle(&HSTRING::from(texts.title.as_str()));
            let _ = dialog.SetLine(1, &HSTRING::from(texts.waiting.as_str()), false, None);
            let _ = dialog.SetLine(2, &HSTRING::from(texts.notice.as_str()), false, None);
            let _ = dialog.SetLine(3, &HSTRING::from(texts.keep_closed.as_str()), false, None);
            dialog
                .StartProgressDialog(None, None, PROGDLG_NOCANCEL | PROGDLG_NOMINIMIZE, None)
                .ok()?;
            Some(dialog)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_without_texts_uses_english_and_partial_texts_keep_the_rest() {
        let texts: ApplyTexts = serde_json::from_str("{}").unwrap();
        assert_eq!(texts, ApplyTexts::default());
        let texts: ApplyTexts =
            serde_json::from_str(r#"{"failed": "更新できませんでした。"}"#).unwrap();
        assert_eq!(texts.failed, "更新できませんでした。");
        assert_eq!(texts.unchanged, ApplyTexts::default().unchanged);
        assert!(serde_json::from_str::<ApplyTexts>(r#"{"unknown": ""}"#).is_err());
    }

    #[test]
    fn failure_messages_say_whether_the_previous_version_remains() {
        let texts = ApplyTexts::default();
        let error =
            anyhow::anyhow!("disk full").context("update failed; previous version restored");
        let message = texts.failure_message(None, &error);
        assert_eq!(
            message,
            "BMZ Player could not be updated.\nYou can keep using the previous version.\n\n\
             Details:\nupdate failed; previous version restored: disk full"
        );
        let message =
            texts.failure_message(Some(r"& 'C:\BMZ\helper.exe' --recover 'C:\BMZ'"), &error);
        assert!(message.contains("Run the following command in PowerShell to recover"));
        assert!(message.contains(r"& 'C:\BMZ\helper.exe' --recover 'C:\BMZ'"));
        assert!(!message.contains(&texts.unchanged));
    }

    #[test]
    fn displayed_paths_drop_the_verbatim_prefix() {
        assert_eq!(display_path(Path::new(r"\\?\C:\Games\BMZ Player")), r"C:\Games\BMZ Player");
        assert_eq!(display_path(Path::new(r"\\?\UNC\server\share\BMZ")), r"\\server\share\BMZ");
        assert_eq!(display_path(Path::new("/opt/bmz")), "/opt/bmz");
    }
}
