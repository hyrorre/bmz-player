//! 旧AppDataからの移動中に出す進捗ウィンドウ（Windowsのシェル標準の進捗ダイアログ）。
//!
//! 移動は起動処理のスレッドで進め、ダイアログは専用のスレッドでCOMを初期化して扱う。
//! 起動処理のスレッドのCOM状態を変えないので、後で作るwinitのウィンドウに影響しない。
//! すぐに終わる移動では表示しないよう、始まってから少し待ってから出す。

use std::path::Path;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoUninitialize,
};
use windows::Win32::UI::Shell::{
    CLSID_ProgressDialog, IProgressDialog, PDTIMER_RESET, PROGDLG_AUTOTIME, PROGDLG_NOCANCEL,
    PROGDLG_NOMINIMIZE,
};
use windows::core::HSTRING;

use super::transfer::{ProgressSink, ProgressStage, ProgressUpdate};
use crate::i18n::AppLocale;

/// この時間で終わる移動（同じドライブでの`rename`など）ではウィンドウを出さない。
const SHOW_DELAY: Duration = Duration::from_millis(400);
const SEND_INTERVAL: Duration = Duration::from_millis(100);
const POLL_INTERVAL: Duration = Duration::from_millis(50);

struct Texts {
    title: String,
    moving: String,
    wait: String,
    rolling_back: String,
}

impl Texts {
    fn load() -> Self {
        let locale = AppLocale::system_default();
        Self {
            title: locale.text("data-migration-title"),
            moving: locale.text("data-migration-moving"),
            wait: locale.text("data-migration-wait"),
            rolling_back: locale.text("data-migration-rolling-back"),
        }
    }
}

pub(super) struct ProgressWindow {
    sender: Option<Sender<ProgressUpdate>>,
    thread: Option<JoinHandle<()>>,
    last_sent: Option<(Instant, ProgressStage)>,
}

impl ProgressWindow {
    pub(super) fn new() -> Self {
        let (sender, receiver) = mpsc::channel();
        let texts = Texts::load();
        let thread = std::thread::Builder::new()
            .name("bmz-data-migration-progress".to_string())
            .spawn(move || run_dialog_thread(&receiver, &texts))
            .ok();
        Self { sender: thread.as_ref().map(|_| sender), thread, last_sent: None }
    }
}

impl ProgressSink for ProgressWindow {
    fn update(&mut self, update: ProgressUpdate) {
        let Some(sender) = &self.sender else { return };
        let now = Instant::now();
        let due = match self.last_sent {
            None => true,
            Some((at, stage)) => {
                stage != update.stage
                    || update.done_bytes >= update.total_bytes
                    || now.duration_since(at) >= SEND_INTERVAL
            }
        };
        if due {
            self.last_sent = Some((now, update.stage));
            let _ = sender.send(update);
        }
    }
}

impl Drop for ProgressWindow {
    fn drop(&mut self) {
        // 送信側を閉じるとダイアログのスレッドが終わる。
        self.sender.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run_dialog_thread(receiver: &Receiver<ProgressUpdate>, texts: &Texts) {
    // SAFETY: このスレッド専用にSTAを初期化し、終了前に対になるCoUninitializeを呼ぶ。
    let initialized = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
    let started = Instant::now();
    let mut dialog: Option<IProgressDialog> = None;
    let mut latest: Option<ProgressUpdate> = None;
    let mut shown_stage: Option<ProgressStage> = None;
    loop {
        match receiver.recv_timeout(POLL_INTERVAL) {
            Ok(update) => {
                latest = Some(update);
                // 溜まっている更新は最後の1件だけを使う。
                while let Ok(update) = receiver.try_recv() {
                    latest = Some(update);
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        if dialog.is_none() && initialized && started.elapsed() >= SHOW_DELAY {
            dialog = open_dialog(texts);
        }
        if let (Some(dialog), Some(update)) = (&dialog, latest) {
            if shown_stage != Some(update.stage) {
                let line = match update.stage {
                    ProgressStage::RollingBack => &texts.rolling_back,
                    ProgressStage::Preparing | ProgressStage::Moving => &texts.moving,
                };
                // SAFETY: dialogはこのスレッドで作ったCOMオブジェクトで、文字列は呼び出し中有効。
                unsafe {
                    let _ = dialog.SetLine(1, &HSTRING::from(line.as_str()), false, None);
                    if update.stage == ProgressStage::RollingBack {
                        let _ = dialog.Timer(PDTIMER_RESET, None);
                    }
                }
                shown_stage = Some(update.stage);
            }
            // SAFETY: 同上。
            unsafe {
                let _ = dialog.SetProgress64(update.done_bytes, update.total_bytes.max(1));
            }
        }
    }
    if let Some(dialog) = dialog.take() {
        // SAFETY: 同上。
        unsafe {
            let _ = dialog.StopProgressDialog();
        }
    }
    if initialized {
        // SAFETY: 成功したCoInitializeExと対になる。COMオブジェクトは先に解放済み。
        unsafe { CoUninitialize() };
    }
}

fn open_dialog(texts: &Texts) -> Option<IProgressDialog> {
    // SAFETY: STAを初期化したスレッドから呼ぶ。文字列は各呼び出しの間だけ使われる。
    unsafe {
        let dialog: IProgressDialog =
            CoCreateInstance(&CLSID_ProgressDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let _ = dialog.SetTitle(&HSTRING::from(texts.title.as_str()));
        let _ = dialog.SetLine(1, &HSTRING::from(texts.moving.as_str()), false, None);
        let _ = dialog.SetLine(2, &HSTRING::from(texts.wait.as_str()), false, None);
        dialog
            .StartProgressDialog(
                None,
                None,
                PROGDLG_NOCANCEL | PROGDLG_NOMINIMIZE | PROGDLG_AUTOTIME,
                None,
            )
            .ok()?;
        let _ = dialog.Timer(PDTIMER_RESET, None);
        Some(dialog)
    }
}

/// 移動が途中で止まり、元にも戻せなかったことを知らせる。起動はこの後で中止する。
pub(super) fn show_incomplete_migration_error(
    data_dir: &Path,
    appdata_dir: &Path,
    error: &anyhow::Error,
) {
    let locale = AppLocale::system_default();
    let text = format!(
        "{}\n{}\n{}\n\n{}\n\n{error:#}",
        locale.text("data-migration-incomplete"),
        data_dir.display(),
        appdata_dir.display(),
        locale.text("data-migration-incomplete-retry"),
    );
    show_error_box(locale, &text);
}

/// 旧AppDataを別のインストールへ移している途中のため、起動できないことを知らせる。
pub(super) fn show_unfinished_migration_error(install_root: Option<&Path>, marker: &Path) {
    let locale = AppLocale::system_default();
    let mut text = locale.text("data-migration-in-progress-elsewhere");
    if let Some(root) = install_root {
        text.push_str(&format!(
            "\n\n{}\n{}",
            locale.text("data-migration-in-progress-elsewhere-action"),
            root.display()
        ));
    }
    text.push_str(&format!(
        "\n\n{}\n{}",
        locale.text("data-migration-in-progress-remove-marker"),
        marker.display()
    ));
    show_error_box(locale, &text);
}

fn show_error_box(locale: AppLocale, text: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};

    let title = locale.text("data-migration-title");
    let text: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let title: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: どちらもNUL終端したUTF-16で、呼び出しの間有効。
    unsafe {
        MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), MB_OK | MB_ICONERROR);
    }
}
