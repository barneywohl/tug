use super::{invalid_snapshot, BrowserProcess};
use std::{
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    sync::mpsc,
};
use tauri::WebviewWindow;
use windows_sys::Win32::{
    Foundation::{ERROR_INVALID_PARAMETER, FILETIME, WAIT_OBJECT_0},
    System::Threading::{
        GetProcessTimes, OpenProcess, WaitForSingleObject, PROCESS_QUERY_LIMITED_INFORMATION,
    },
};

const SYNCHRONIZE: u32 = 0x0010_0000;

fn open_process(pid: u32) -> io::Result<OwnedHandle> {
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | SYNCHRONIZE, 0, pid) };
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

fn created(handle: &OwnedHandle) -> io::Result<u64> {
    let blank = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut created, mut exited, mut kernel, mut user) = (blank, blank, blank, blank);
    if unsafe {
        GetProcessTimes(
            handle.as_raw_handle(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(u64::from(created.dwHighDateTime) << 32 | u64::from(created.dwLowDateTime))
}

pub(super) fn browser_process(window: &WebviewWindow) -> io::Result<Option<BrowserProcess>> {
    let (send, receive) = mpsc::channel();
    // Capture runs on the WebView event thread, where with_webview dispatches
    // immediately. Never block that thread waiting for a callback.
    window
        .with_webview(move |platform| {
            let mut pid = 0;
            let result = unsafe {
                platform
                    .controller()
                    .CoreWebView2()
                    .and_then(|view| view.BrowserProcessId(&mut pid))
            };
            let process = result.map_err(|_| invalid_snapshot()).and_then(|()| {
                let handle = open_process(pid)?;
                Ok(BrowserProcess {
                    pid,
                    created: created(&handle)?,
                })
            });
            let _ = send.send(process);
        })
        .map_err(|_| invalid_snapshot())?;
    receive
        .try_recv()
        .map_err(|_| invalid_snapshot())?
        .map(Some)
}

pub(super) fn wait_for_browser(browser: Option<BrowserProcess>) -> io::Result<()> {
    let browser = browser.ok_or_else(invalid_snapshot)?;
    let handle = match open_process(browser.pid) {
        Ok(handle) => handle,
        Err(error) if error.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) => return Ok(()),
        Err(error) => return Err(error),
    };
    // WebView2 can keep its user data folder open past host shutdown. Wait
    // for the captured process, even if Windows has already reused its PID.
    if created(&handle)? != browser.created
        || unsafe { WaitForSingleObject(handle.as_raw_handle(), 15_000) } == WAIT_OBJECT_0
    {
        return Ok(());
    }
    Err(io::Error::other(
        "Tug's old WebView2 session is still closing. Close Tug and reopen it to retry.",
    ))
}
