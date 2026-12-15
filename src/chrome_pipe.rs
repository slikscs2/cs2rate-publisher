use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    ffi::OsStr,
    fs::File,
    io::{self, Read, Write},
    mem::{size_of, size_of_val},
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::Path,
    ptr::{null, null_mut},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation, WAIT_TIMEOUT},
    Security::SECURITY_ATTRIBUTES,
    System::{
        Pipes::{CreatePipe, PeekNamedPipe},
        Threading::{
            CreateProcessW, DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT,
            InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
            PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROCESS_INFORMATION, STARTUPINFOEXW,
            UpdateProcThreadAttribute, WaitForSingleObject,
        },
    },
};

struct Attributes(Vec<usize>);

impl Attributes {
    fn new(handles: &[HANDLE]) -> Result<Self> {
        let mut bytes = 0;
        // The size query intentionally passes a null list.
        unsafe { InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut bytes) };
        ensure!(bytes != 0, "Не удалось создать канал Chromium.");
        let mut storage = vec![0; bytes.div_ceil(size_of::<usize>())];
        let ptr = storage.as_mut_ptr().cast();
        checked(unsafe { InitializeProcThreadAttributeList(ptr, 1, 0, &mut bytes) })?;
        let mut list = Self(storage);
        checked(unsafe {
            UpdateProcThreadAttribute(
                list.ptr(),
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                handles.as_ptr().cast(),
                size_of_val(handles),
                null_mut(),
                null(),
            )
        })?;
        Ok(list)
    }

    fn ptr(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.0.as_mut_ptr().cast()
    }
}

impl Drop for Attributes {
    fn drop(&mut self) {
        unsafe { DeleteProcThreadAttributeList(self.ptr()) };
    }
}

fn checked(status: i32) -> io::Result<()> {
    if status == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn pipe() -> Result<(OwnedHandle, OwnedHandle)> {
    let mut read = null_mut();
    let mut write = null_mut();
    let attrs = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: null_mut(),
        bInheritHandle: 1,
    };
    checked(unsafe { CreatePipe(&mut read, &mut write, &attrs, 65536) })?;
    // CreatePipe returned two newly owned Windows handles.
    Ok(unsafe {
        (
            OwnedHandle::from_raw_handle(read),
            OwnedHandle::from_raw_handle(write),
        )
    })
}

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain([0]).collect()
}

pub struct Browser {
    process: OwnedHandle,
    incoming: File,
    outgoing: File,
    buffer: Vec<u8>,
    id: u64,
}

impl Browser {
    pub fn spawn(profile: &Path) -> Result<Self> {
        let (binary, _) = crate::chrome::executable()?;
        let (browser_in, publisher_out) = pipe()?;
        let (publisher_in, browser_out) = pipe()?;
        for handle in [&publisher_out, &publisher_in] {
            checked(unsafe {
                SetHandleInformation(handle.as_raw_handle(), HANDLE_FLAG_INHERIT, 0)
            })?;
        }
        let handles = [browser_in.as_raw_handle(), browser_out.as_raw_handle()];
        let mut attrs = Attributes::new(&handles)?;
        let mut startup = STARTUPINFOEXW::default();
        startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        startup.lpAttributeList = attrs.ptr();
        let executable = wide(binary.as_os_str());
        // Windows paths cannot contain quotation marks and both paths end in a file/UUID component.
        let args = format!(
            "\"{}\" \"--user-data-dir={}\" --no-first-run --no-default-browser-check --disable-background-mode \
             --remote-debugging-pipe --remote-debugging-io-pipes={},{} about:blank",
            binary.display(),
            profile.display(),
            handles[0] as usize,
            handles[1] as usize
        );
        let mut command = wide(OsStr::new(&args));
        let mut info = PROCESS_INFORMATION::default();
        // Only the two child pipe ends may be inherited. No TCP debugger port is opened.
        checked(unsafe {
            CreateProcessW(
                executable.as_ptr(),
                command.as_mut_ptr(),
                null(),
                null(),
                1,
                EXTENDED_STARTUPINFO_PRESENT,
                null(),
                null(),
                &startup.StartupInfo,
                &mut info,
            )
        })?;
        let (process, thread) = unsafe {
            (
                OwnedHandle::from_raw_handle(info.hProcess),
                OwnedHandle::from_raw_handle(info.hThread),
            )
        };
        drop(thread);
        drop(browser_in);
        drop(browser_out);
        Ok(Self {
            process,
            incoming: publisher_in.into(),
            outgoing: publisher_out.into(),
            buffer: Vec::new(),
            id: 0,
        })
    }

    pub fn alive(&self) -> bool {
        unsafe { WaitForSingleObject(self.process.as_raw_handle(), 0) == WAIT_TIMEOUT }
    }

    pub fn call(&mut self, method: &str, params: Value, session: Option<&str>) -> Result<Value> {
        ensure!(
            self.alive(),
            "Окно Steam уже открыто в другом сеансе браузера."
        );
        self.id += 1;
        let mut request = json!({"id":self.id,"method":method,"params":params});
        if let Some(session) = session {
            request["sessionId"] = json!(session);
        }
        let mut bytes = serde_json::to_vec(&request)?;
        bytes.push(0);
        self.outgoing.write_all(&bytes)?;
        let limit = Instant::now() + Duration::from_secs(8);
        let mut chunk = [0; 8192];
        while Instant::now() < limit {
            while let Some(end) = self.buffer.iter().position(|byte| *byte == 0) {
                let response: Value = serde_json::from_slice(&self.buffer[..end])
                    .context("Некорректный ответ браузера")?;
                self.buffer.drain(..=end);
                if response["id"].as_u64() == Some(self.id) {
                    ensure!(
                        response["error"].is_null(),
                        "Chromium: {method}: {}",
                        response["error"]
                    );
                    return Ok(response["result"].clone());
                }
            }
            let mut available = 0;
            checked(unsafe {
                PeekNamedPipe(
                    self.incoming.as_raw_handle(),
                    null_mut(),
                    0,
                    null_mut(),
                    &mut available,
                    null_mut(),
                )
            })?;
            if available == 0 {
                thread::sleep(Duration::from_millis(25));
                continue;
            }
            let count = self
                .incoming
                .read(&mut chunk[..(available as usize).min(8192)])?;
            ensure!(count > 0, "Окно Steam закрыто.");
            self.buffer.extend_from_slice(&chunk[..count]);
            ensure!(
                self.buffer.len() < 4 * 1024 * 1024,
                "Ответ Chromium слишком большой."
            );
        }
        bail!("Chromium не ответил на команду {method}.");
    }

    pub fn tab(&mut self, url: &str) -> Result<String> {
        let tab = self.call("Target.createTarget", json!({"url":url}), None)?;
        let attached = self.call(
            "Target.attachToTarget",
            json!({"targetId":tab["targetId"],"flatten":true}),
            None,
        )?;
        attached["sessionId"]
            .as_str()
            .map(str::to_owned)
            .context("Не удалось открыть вкладку Steam.")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires installed Chrome or Edge"]
    fn sends_private_commands_to_chromium_tabs() {
        let profile = tempfile::tempdir().unwrap();
        let mut browser = Browser::spawn(profile.path()).unwrap();
        let session = browser.tab("about:blank").unwrap();
        let response = browser
            .call(
                "Runtime.evaluate",
                json!({"expression":"location.href","returnByValue":true}),
                Some(&session),
            )
            .unwrap();
        assert_eq!(response["result"]["value"], "about:blank");
        assert!(!profile.path().join("DevToolsActivePort").exists());
        let _ = browser.call("Browser.close", json!({}), None);
    }

    #[test]
    #[ignore = "requires installed Chrome or Edge"]
    fn steam_prefill_keeps_the_submit_button_and_existing_text() {
        let profile = tempfile::tempdir().unwrap();
        let mut browser = Browser::spawn(profile.path()).unwrap();
        let session = browser.tab("about:blank").unwrap();
        let page = "https://steamcommunity.com/groups/demo/discussions/";
        let source = include_str!("steam_editor.js").trim();
        let markup = concat!(
            "<div class='forum_area'><div id='forum_example_newtopic_area'>",
            "<form onsubmit='window.sent=true; return false'>",
            "<input type='text'><textarea></textarea><button>Post</button></form></div></div>"
        );
        let mut run = |expression| {
            let reply = browser
                .call(
                    "Runtime.evaluate",
                    json!({"expression":expression, "returnByValue":true}),
                    Some(&session),
                )
                .unwrap();
            assert!(reply["exceptionDetails"].is_null(), "{reply}");
            reply["result"]["value"].clone()
        };
        run(format!(
            "document.body.innerHTML={}; window.sent = false",
            json!(markup)
        ));
        let body = "Обмен ножа\nГотов обсудить";
        assert_eq!(
            run(format!(
                "((location) => {source}({}, {}))(new URL({}))",
                json!(page),
                json!(body),
                json!(page)
            )),
            "filled"
        );
        assert_eq!(
            run("document.querySelector('input').value".into()),
            "Обмен ножа"
        );
        assert_eq!(run("document.querySelector('textarea').value".into()), body);
        assert_eq!(
            run(format!(
                "((location) => {source}({}, 'другой текст'))(new URL({}))",
                json!(page),
                json!(page)
            )),
            "existing"
        );
        assert_eq!(run("window.sent".into()), false);
        let _ = browser.call("Browser.close", json!({}), None);
    }
}
