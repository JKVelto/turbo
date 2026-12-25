//! Vigia uma pasta: quando algo muda no disco, o programa fica sabendo na hora, sem ficar perguntando.

use crate::sys::wide;
use std::path::Path;
use windows::Win32::Foundation::{CloseHandle, GENERIC_ACCESS_RIGHTS, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::IO::{CancelIo, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Threading::{CreateEventW, INFINITE, ResetEvent, SetEvent, WaitForMultipleObjects, WaitForSingleObject};
use windows::core::PCWSTR;

pub struct Watch(isize);

impl Drop for Watch {
    fn drop(&mut self) {
        // Só avisa; quem fecha tudo é a própria tarefa do vigia.
        unsafe {
            let _ = SetEvent(HANDLE(self.0 as *mut _));
        }
    }
}

/// Pastas que mudam o tempo todo e não interessam.
pub fn noisy(rel: &str) -> bool {
    let mut git = false;
    for p in rel.split(['\\', '/']) {
        if git {
            return matches!(p, "objects" | "lfs" | "hooks" | "info" | "gc.log" | "fsmonitor--daemon") || p.ends_with(".lock") || rel.ends_with(".lock");
        }
        match p {
            "node_modules" | "target" | "__pycache__" | ".next" | ".nuxt" | ".turbo" | ".venv" | "venv" | ".gradle" | ".svelte-kit" | ".parcel-cache" => {
                return true;
            }
            ".git" => git = true,
            _ => {}
        }
    }
    false
}

/// `on` recebe os caminhos relativos que mudaram; lista vazia quer dizer "mudou muita coisa".
pub fn start(dir: &Path, on: impl Fn(Vec<String>) + Send + 'static) -> Option<Watch> {
    let name = wide(dir);
    unsafe {
        let h = CreateFileW(
            PCWSTR(name.as_ptr()),
            GENERIC_ACCESS_RIGHTS(FILE_LIST_DIRECTORY.0).0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
            None,
        )
        .ok()?;
        let stop = CreateEventW(None, true, false, None).ok()?;
        let (h, s) = (h.0 as isize, stop.0 as isize);
        let run = move || run(HANDLE(h as *mut _), HANDLE(s as *mut _), &on);
        std::thread::Builder::new().name("vigia".into()).stack_size(128 << 10).spawn(run).ok()?;
        Some(Watch(s))
    }
}

unsafe fn run(h: HANDLE, stop: HANDLE, on: &dyn Fn(Vec<String>)) {
    unsafe {
        let Ok(ev) = CreateEventW(None, true, false, None) else { return };
        let mut buf = vec![0u32; 8192];
        let mut found: Vec<String> = Vec::new();
        let mut lost = false;
        'all: loop {
            let _ = ResetEvent(ev);
            let mut ov = OVERLAPPED { hEvent: ev, ..Default::default() };
            let size = (buf.len() * 4) as u32;
            let what = FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME | FILE_NOTIFY_CHANGE_LAST_WRITE | FILE_NOTIFY_CHANGE_SIZE;
            if ReadDirectoryChangesW(h, buf.as_mut_ptr().cast(), size, true, what, None, Some(&mut ov), None).is_err() {
                break;
            }
            loop {
                // Espera a rajada assentar para avisar uma vez só.
                let ms = if found.is_empty() && !lost { INFINITE } else { 70 };
                let w = WaitForMultipleObjects(&[ev, stop], false, ms);
                if w == WAIT_OBJECT_0 {
                    break;
                }
                if w.0 == WAIT_OBJECT_0.0 + 1 {
                    let _ = CancelIo(h);
                    let mut n = 0;
                    let _ = GetOverlappedResult(h, &ov, &mut n, true);
                    break 'all;
                }
                on(if std::mem::take(&mut lost) { Vec::new() } else { std::mem::take(&mut found) });
                found.clear();
            }
            let mut n = 0;
            if GetOverlappedResult(h, &ov, &mut n, false).is_err() {
                break;
            }
            if n == 0 {
                lost = true;
                continue;
            }
            let bytes = std::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), n as usize);
            let mut at = 0usize;
            while at + 12 <= bytes.len() {
                let next = u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap_or_default()) as usize;
                let len = u32::from_le_bytes(bytes[at + 8..at + 12].try_into().unwrap_or_default()) as usize;
                let end = (at + 12 + len).min(bytes.len());
                let u: Vec<u16> = bytes[at + 12..end].as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
                let s = String::from_utf16_lossy(&u);
                if !noisy(&s) && !found.contains(&s) {
                    if found.len() < 500 {
                        found.push(s);
                    } else {
                        lost = true;
                    }
                }
                if next == 0 {
                    break;
                }
                at += next;
            }
            if WaitForSingleObject(stop, 0) == WAIT_OBJECT_0 {
                break;
            }
        }
        let _ = CloseHandle(h);
        let _ = CloseHandle(ev);
        let _ = CloseHandle(stop);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;
    use std::time::Duration;

    #[test]
    fn avisa_quando_um_arquivo_muda() {
        let d = std::env::temp_dir().join(format!("turbo-vigia-{}", std::process::id()));
        std::fs::create_dir_all(d.join("node_modules")).unwrap();
        let (tx, rx) = channel();
        let w = start(&d, move |v| {
            let _ = tx.send(v);
        })
        .expect("vigiando");
        std::thread::sleep(Duration::from_millis(80));
        std::fs::write(d.join("node_modules/x.js"), "1").unwrap();
        std::fs::write(d.join("ação.txt"), "1").unwrap();
        let v = rx.recv_timeout(Duration::from_secs(5)).expect("avisou");
        assert!(v.iter().any(|p| p == "ação.txt"), "{v:?}");
        assert!(!v.iter().any(|p| p.contains("x.js")));
        drop(w);
        std::thread::sleep(Duration::from_millis(80));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn o_que_e_barulho() {
        assert!(noisy(r"a\node_modules\b.js"));
        assert!(noisy(r".git\objects\ab\cd"));
        assert!(noisy(r".git\index.lock"));
        assert!(!noisy(r".git\index"));
        assert!(!noisy(r".git\refs\heads\main"));
        assert!(!noisy(r"src\app.rs"));
    }
}
