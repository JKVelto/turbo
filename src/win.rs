//! A janela: barra de título própria, mouse, teclado e o laço que dorme quando não há nada a fazer.

use crate::app::App;
use crate::geom::Rect;
use crate::sys::wide;
use crate::ui::{Cursor, Key, LEFT, MIDDLE, Mods, RIGHT, vk};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::Ime::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, DragQueryPoint, HDROP};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, PCWSTR, Result, w};

pub enum Ev {
    Size(i32, i32),
    Dpi(f32),
    Focus(bool),
    Move(i32, i32),
    Leave,
    Down(usize, i32, i32),
    Up(usize, i32, i32),
    Wheel(f32, f32),
    Key(Key),
    Char(char),
    /// Ctrl, Shift ou Alt mudou.
    Mods,
    /// Arquivos soltos na janela, e onde.
    Drop(Vec<PathBuf>, i32, i32),
    Theme,
    Close,
    Open(String),
}

/// Onde ficam os botões e as áreas clicáveis da barra de título, para o Windows saber onde é arrastar.
#[derive(Clone, Copy, Default)]
pub struct Hit {
    pub bar: Rect,
    pub min: Rect,
    pub max: Rect,
    pub close: Rect,
    pub holes: [Rect; 12],
}

thread_local! {
    static QUEUE: RefCell<Vec<Ev>> = const { RefCell::new(Vec::new()) };
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static HIT: Cell<Hit> = Cell::new(Hit::default());
    static CANVAS: Cell<(isize, i32, i32)> = const { Cell::new((0, 0, 0)) };
    static CURSOR: Cell<Cursor> = const { Cell::new(Cursor::Arrow) };
    static CARET: Cell<Option<Rect>> = const { Cell::new(None) };
    static HIGH: Cell<u16> = const { Cell::new(0) };
    static MODAL: Cell<bool> = const { Cell::new(false) };
    static TRACKING: Cell<bool> = const { Cell::new(false) };
}

static WINDOW: AtomicIsize = AtomicIsize::new(0);
static WOKEN: AtomicBool = AtomicBool::new(false);
const WM_WAKE: u32 = WM_APP + 1;
const CLASS: PCWSTR = w!("TurboJanela");
const OPEN_TAG: usize = 0x5442_4f31;

/// Chamado pelas tarefas de fundo quando têm novidade.
pub fn wake() {
    let h = WINDOW.load(Ordering::Acquire);
    if h != 0 && !WOKEN.swap(true, Ordering::AcqRel) {
        unsafe {
            let _ = PostMessageW(Some(HWND(h as *mut _)), WM_WAKE, WPARAM(0), LPARAM(0));
        }
    }
}

pub fn hwnd() -> Option<HWND> {
    let h = WINDOW.load(Ordering::Acquire);
    (h != 0).then_some(HWND(h as *mut _))
}

pub fn set_hit(h: Hit) {
    HIT.set(h);
}
pub fn set_canvas(dc: HDC, w: i32, h: i32) {
    CANVAS.set((dc.0 as isize, w, h));
}
pub fn set_cursor(c: Cursor) {
    if CURSOR.replace(c) != c {
        unsafe { apply_cursor(c) };
    }
}
pub fn set_caret(r: Option<Rect>) {
    let old = CARET.replace(r);
    if old != r
        && let Some(r) = r
    {
        unsafe {
            let _ = SetCaretPos(r.x, r.bottom());
        }
    }
}

unsafe fn apply_cursor(c: Cursor) {
    let id = match c {
        Cursor::Arrow => IDC_ARROW,
        Cursor::Hand => IDC_HAND,
        Cursor::Text => IDC_IBEAM,
        Cursor::SizeH => IDC_SIZEWE,
        Cursor::SizeV => IDC_SIZENS,
    };
    unsafe {
        if let Ok(h) = LoadCursorW(None, id) {
            SetCursor(Some(h));
        }
    }
}

pub fn is_max() -> bool {
    hwnd().is_some_and(|h| unsafe { IsZoomed(h) }.as_bool())
}
pub fn minimize() {
    if let Some(h) = hwnd() {
        unsafe {
            let _ = PostMessageW(Some(h), WM_SYSCOMMAND, WPARAM(SC_MINIMIZE as usize), LPARAM(0));
        }
    }
}
pub fn toggle_max() {
    if let Some(h) = hwnd() {
        let c = if is_max() { SC_RESTORE } else { SC_MAXIMIZE };
        unsafe {
            let _ = PostMessageW(Some(h), WM_SYSCOMMAND, WPARAM(c as usize), LPARAM(0));
        }
    }
}
/// Fecha de verdade (o programa já perguntou o que tinha de perguntar).
pub fn destroy() {
    if let Some(h) = hwnd() {
        unsafe {
            let _ = PostMessageW(Some(h), WM_APP + 2, WPARAM(0), LPARAM(0));
        }
    }
}

pub fn set_title(t: &str) {
    if let Some(h) = hwnd() {
        let t = wide(t);
        unsafe {
            let _ = SetWindowTextW(h, PCWSTR(t.as_ptr()));
        }
    }
}

/// Borda e sombra do Windows acompanham o tema.
pub fn set_dark(dark: bool, border: u32) {
    if let Some(h) = hwnd() {
        let v = BOOL::from(dark);
        let c = (border & 0xff) << 16 | (border & 0xff00) | (border >> 16 & 0xff);
        unsafe {
            let _ = DwmSetWindowAttribute(h, DWMWA_USE_IMMERSIVE_DARK_MODE, (&raw const v).cast(), 4);
            let _ = DwmSetWindowAttribute(h, DWMWA_BORDER_COLOR, (&raw const c).cast(), 4);
        }
    }
}

/// Lugar da janela, para abrir igual da próxima vez: (x, y, largura, altura, maximizada).
pub fn placement() -> Option<(i32, i32, i32, i32, bool)> {
    let h = hwnd()?;
    let mut p = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
    unsafe { GetWindowPlacement(h, &mut p) }.ok()?;
    let r = p.rcNormalPosition;
    let max = p.showCmd == SW_SHOWMAXIMIZED.0 as u32 || p.flags.contains(WPF_RESTORETOMAXIMIZED);
    Some((r.left, r.top, r.right - r.left, r.bottom - r.top, max))
}

/// Já existe um Turbo aberto? Então ele recebe o caminho e vem para a frente.
pub fn hand_over(path: &str) -> bool {
    unsafe {
        let Ok(h) = FindWindowW(CLASS, None) else { return false };
        let bytes = path.as_bytes();
        let cd = COPYDATASTRUCT { dwData: OPEN_TAG, cbData: bytes.len() as u32, lpData: bytes.as_ptr() as *mut _ };
        let mut pid = 0;
        GetWindowThreadProcessId(h, Some(&mut pid));
        let _ = AllowSetForegroundWindow(pid);
        if IsIconic(h).as_bool() {
            let _ = ShowWindow(h, SW_RESTORE);
        }
        let _ = SetForegroundWindow(h);
        let mut out = 0usize;
        SendMessageTimeoutW(h, WM_COPYDATA, WPARAM(0), LPARAM(&raw const cd as isize), SMTO_ABORTIFHUNG, 3000, Some(&mut out));
        out == 1
    }
}

/// Escala do monitor principal, para o primeiro tamanho.
pub fn system_scale() -> f32 {
    unsafe { GetDpiForSystem() as f32 / 96.0 }
}

pub fn create(place: Option<(i32, i32, i32, i32, bool)>) -> Result<(HWND, i32, i32, f32)> {
    unsafe {
        let inst: HINSTANCE = GetModuleHandleW(None)?.into();
        let icon = LoadIconW(Some(inst), PCWSTR(std::ptr::without_provenance(1))).unwrap_or_default();
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wndproc),
            hInstance: inst,
            hIcon: icon,
            hIconSm: icon,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let k = system_scale();
        let (x, y, w, h, max) = match place {
            Some(p) if on_screen(p) => p,
            _ => {
                let mut wa = RECT::default();
                let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, Some((&raw mut wa).cast()), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
                let (aw, ah) = (wa.right - wa.left, wa.bottom - wa.top);
                let w = ((1280.0 * k) as i32).min(aw * 9 / 10);
                let h = ((820.0 * k) as i32).min(ah * 9 / 10);
                (wa.left + (aw - w) / 2, wa.top + (ah - h) / 2, w, h, false)
            }
        };
        let hwnd = CreateWindowExW(WINDOW_EX_STYLE(0), CLASS, w!("Turbo"), WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN, x, y, w, h, None, None, Some(inst), None)?;
        WINDOW.store(hwnd.0 as isize, Ordering::Release);
        DragAcceptFiles(hwnd, true);
        // Refaz a moldura já sem a barra de título do Windows.
        let _ = SetWindowPos(hwnd, None, 0, 0, 0, 0, SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        if max {
            let mut p = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
            let _ = GetWindowPlacement(hwnd, &mut p);
            p.showCmd = SW_HIDE.0 as u32;
            p.flags = WPF_RESTORETOMAXIMIZED;
            let _ = SetWindowPlacement(hwnd, &p);
        }
        let mut rc = RECT::default();
        let _ = GetClientRect(hwnd, &mut rc);
        Ok((hwnd, rc.right, rc.bottom, GetDpiForWindow(hwnd) as f32 / 96.0))
    }
}

/// O lugar guardado ainda existe? (O segundo monitor pode ter sido desligado.)
unsafe fn on_screen((x, y, w, h, _): (i32, i32, i32, i32, bool)) -> bool {
    let r = RECT { left: x + 40, top: y + 10, right: x + w - 40, bottom: y + 50 };
    w > 300 && h > 200 && unsafe { !MonitorFromRect(&r, MONITOR_DEFAULTTONULL).is_invalid() }
}

/// Mostra a janela e roda até fechar.
pub fn run(app: App, hwnd: HWND, max: bool) {
    APP.set(Some(app));
    QUEUE.with_borrow_mut(Vec::clear);
    // O primeiro quadro fica pronto antes de a janela aparecer: nada de piscar em branco.
    pump();
    unsafe {
        let show = if max { SW_SHOWMAXIMIZED } else { SW_SHOW };
        let _ = ShowWindow(hwnd, show);
        if !IsWindowVisible(hwnd).as_bool() {
            // Quem abriu pediu janela escondida, e o Windows obedece na primeira vez.
            let _ = ShowWindow(hwnd, show);
        }
        if !SetForegroundWindow(hwnd).as_bool() {
            // Aberto por um programa que não está na frente: o teclado fica com quem estava, mas a janela aparece por cima.
            for z in [HWND_TOPMOST, HWND_NOTOPMOST] {
                let _ = SetWindowPos(hwnd, Some(z), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
        }
        if GetForegroundWindow() == hwnd {
            let _ = SetFocus(Some(hwnd));
        } else {
            push(Ev::Focus(false));
        }
        let mut msg = MSG::default();
        loop {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    APP.set(None);
                    return;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            match pump() {
                Wait::Frame => {
                    let _ = DwmFlush();
                }
                Wait::Until(t) => {
                    let ms = t.saturating_duration_since(Instant::now()).as_millis() as u32 + 1;
                    MsgWaitForMultipleObjectsEx(None, ms, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
                }
                Wait::Forever => {
                    MsgWaitForMultipleObjectsEx(None, u32::MAX, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
                }
            }
        }
    }
}

pub enum Wait {
    /// Tem animação: volta no próximo quadro do monitor.
    Frame,
    Until(Instant),
    Forever,
}

/// Entrega os eventos ao programa e manda para a tela o que mudou.
fn pump() -> Wait {
    // Terminal despejando texto: em vez de um quadro por pedaço, um a cada 7 ms já parece contínuo.
    // Depois de uma tecla ou clique a resposta sai na hora, sem esperar.
    thread_local!(static PACE: Cell<(Option<Instant>, u32)> = const { Cell::new((None, 0)) });
    let (last, burst) = PACE.get();
    let gap = last.map_or(Duration::MAX, |l| l.elapsed());
    if QUEUE.with_borrow(Vec::is_empty) {
        if burst >= 2 && gap < Duration::from_millis(7) {
            return Wait::Until(Instant::now() + Duration::from_millis(7) - gap);
        }
        PACE.set((Some(Instant::now()), if gap < Duration::from_millis(50) { burst + 1 } else { 0 }));
    } else {
        PACE.set((Some(Instant::now()), 0));
    }
    WOKEN.store(false, Ordering::Release);
    APP.with(|a| {
        let Ok(mut a) = a.try_borrow_mut() else { return Wait::Forever };
        let Some(app) = a.as_mut() else { return Wait::Forever };
        let evs = QUEUE.take();
        // Um defeito num quadro não pode derrubar os terminais: anota, fecha o que estava por cima e segue.
        let (dirty, wait) = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| app.run(evs))) {
            Ok(v) => v,
            Err(_) => (Vec::new(), app.recover()),
        };
        if !dirty.is_empty()
            && let Some(h) = hwnd()
        {
            unsafe {
                let dc = GetDC(Some(h));
                for r in dirty {
                    app.ui.g.blit(dc, r);
                }
                ReleaseDC(Some(h), dc);
            }
        }
        wait
    })
}

fn push(e: Ev) {
    QUEUE.with_borrow_mut(|q| {
        // Movimento do mouse em rajada: só o último interessa.
        if let (Ev::Move(..), Some(Ev::Move(..))) = (&e, q.last()) {
            q.pop();
        }
        q.push(e);
    });
}

fn xy(l: LPARAM) -> (i32, i32) {
    (i32::from(l.0 as i16), i32::from((l.0 >> 16) as i16))
}

fn client(h: HWND, l: LPARAM) -> (i32, i32) {
    let (x, y) = xy(l);
    let mut p = POINT { x, y };
    unsafe {
        let _ = ScreenToClient(h, &mut p);
    }
    (p.x, p.y)
}

unsafe fn frame_y(h: HWND) -> i32 {
    unsafe {
        let d = GetDpiForWindow(h);
        GetSystemMetricsForDpi(SM_CYSIZEFRAME, d) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, d)
    }
}

unsafe fn track(h: HWND, nc: bool) {
    let flags = if nc { TME_LEAVE | TME_NONCLIENT } else { TME_LEAVE };
    let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: flags, hwndTrack: h, dwHoverTime: 0 };
    unsafe {
        let _ = TrackMouseEvent(&mut t);
    }
}

/// Ctrl, Shift e Alt neste instante.
pub fn mods() -> Mods {
    Mods { ctrl: key_down(VK_CONTROL.0.into()), shift: key_down(VK_SHIFT.0.into()), alt: key_down(VK_MENU.0.into()) }
}

/// Pisca o botão na barra de tarefas até a pessoa voltar para a janela.
pub fn flash() {
    if let Some(h) = hwnd() {
        let f = FLASHWINFO { cbSize: size_of::<FLASHWINFO>() as u32, hwnd: h, dwFlags: FLASHW_TRAY | FLASHW_TIMERNOFG, uCount: 3, dwTimeout: 0 };
        unsafe {
            let _ = FlashWindowEx(&f);
        }
    }
}

/// Tela cheia: sem barra de tarefas, ocupando o monitor inteiro. Chamar de novo volta ao que era.
pub fn toggle_full() {
    thread_local!(static BEFORE: Cell<Option<(isize, WINDOWPLACEMENT)>> = const { Cell::new(None) });
    let Some(h) = hwnd() else { return };
    unsafe {
        if let Some((style, p)) = BEFORE.take() {
            SetWindowLongPtrW(h, GWL_STYLE, style);
            let _ = SetWindowPlacement(h, &p);
            let _ = SetWindowPos(h, None, 0, 0, 0, 0, SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER);
            return;
        }
        let mut p = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
        let mut m = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetWindowPlacement(h, &mut p).is_err() || !GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut m).as_bool() {
            return;
        }
        let style = GetWindowLongPtrW(h, GWL_STYLE);
        BEFORE.set(Some((style, p)));
        SetWindowLongPtrW(h, GWL_STYLE, style & !(WS_OVERLAPPEDWINDOW.0 as isize));
        let r = m.rcMonitor;
        let _ = SetWindowPos(h, Some(HWND_TOP), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_FRAMECHANGED);
    }
}

fn key_down(v: i32) -> bool {
    unsafe { GetKeyState(v) < 0 }
}

/// Traduz a tecla para um código que não depende do desenho do teclado (ABNT2, americano...).
fn neutral(code: u16, l: LPARAM) -> u16 {
    if (l.0 >> 16) & 0xff == 0x29 {
        return vk::GRAVE;
    }
    if code == 0x6b {
        return vk::PLUS;
    }
    if code == 0x6d {
        return vk::MINUS;
    }
    if (0xba..=0xc2).contains(&code) || (0xdb..=0xe2).contains(&code) {
        let c = unsafe { MapVirtualKeyW(u32::from(code), MAPVK_VK_TO_CHAR) } & 0xffff;
        return match char::from_u32(c) {
            Some('/') => vk::SLASH,
            Some('-') => vk::MINUS,
            Some('=' | '+') => vk::PLUS,
            Some(',') => vk::COMMA,
            // Não pode colidir com as de cima.
            _ if matches!(code, vk::SLASH | vk::MINUS | vk::PLUS | vk::COMMA | vk::GRAVE) => 0x100 | code,
            _ => code,
        };
    }
    code
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let def = || DefWindowProcW(h, msg, wp, lp);
        match msg {
            WM_NCCALCSIZE if wp.0 != 0 => {
                let p = &mut *(lp.0 as *mut NCCALCSIZE_PARAMS);
                let top = p.rgrc[0].top;
                let r = def();
                if r.0 != 0 {
                    return r;
                }
                // Tira só a barra de título; as bordas de redimensionar continuam do Windows.
                p.rgrc[0].top = top + if IsZoomed(h).as_bool() { frame_y(h) } else { 0 };
                LRESULT(0)
            }
            WM_NCHITTEST => {
                let r = def();
                if r.0 != HTCLIENT as isize {
                    return r;
                }
                let (x, y) = client(h, lp);
                let hit = HIT.get();
                for (rc, code) in [(hit.min, HTMINBUTTON), (hit.max, HTMAXBUTTON), (hit.close, HTCLOSE)] {
                    if rc.contains(x, y) {
                        return LRESULT(code as isize);
                    }
                }
                if !IsZoomed(h).as_bool() && y < frame_y(h) / 2 + 2 {
                    return LRESULT(HTTOP as isize);
                }
                if hit.bar.contains(x, y) && !hit.holes.iter().any(|r| r.contains(x, y)) {
                    return LRESULT(HTCAPTION as isize);
                }
                LRESULT(HTCLIENT as isize)
            }
            WM_NCMOUSEMOVE => {
                if matches!(wp.0 as u32, HTMINBUTTON | HTMAXBUTTON | HTCLOSE | HTCAPTION) {
                    let (x, y) = client(h, lp);
                    push(Ev::Move(x, y));
                    track(h, true);
                }
                def()
            }
            WM_NCMOUSELEAVE => {
                push(Ev::Leave);
                def()
            }
            WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK if matches!(wp.0 as u32, HTMINBUTTON | HTMAXBUTTON | HTCLOSE) => {
                let (x, y) = client(h, lp);
                push(Ev::Down(LEFT, x, y));
                LRESULT(0)
            }
            WM_NCLBUTTONUP if matches!(wp.0 as u32, HTMINBUTTON | HTMAXBUTTON | HTCLOSE) => {
                let (x, y) = client(h, lp);
                push(Ev::Up(LEFT, x, y));
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let (x, y) = xy(lp);
                push(Ev::Move(x, y));
                if !TRACKING.replace(true) {
                    track(h, false);
                }
                LRESULT(0)
            }
            WM_MOUSELEAVE => {
                TRACKING.set(false);
                push(Ev::Leave);
                LRESULT(0)
            }
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN => {
                let (x, y) = xy(lp);
                SetCapture(h);
                let b = if msg == WM_LBUTTONDOWN {
                    LEFT
                } else if msg == WM_RBUTTONDOWN {
                    RIGHT
                } else {
                    MIDDLE
                };
                push(Ev::Down(b, x, y));
                LRESULT(0)
            }
            WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP => {
                let (x, y) = xy(lp);
                let b = if msg == WM_LBUTTONUP {
                    LEFT
                } else if msg == WM_RBUTTONUP {
                    RIGHT
                } else {
                    MIDDLE
                };
                push(Ev::Up(b, x, y));
                if wp.0 & 0x13 == 0 {
                    let _ = ReleaseCapture();
                }
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                push(Ev::Wheel(f32::from((wp.0 >> 16) as i16) / 120.0, 0.0));
                LRESULT(0)
            }
            WM_MOUSEHWHEEL => {
                push(Ev::Wheel(0.0, f32::from((wp.0 >> 16) as i16) / 120.0));
                LRESULT(0)
            }
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                let code = wp.0 as u16;
                let (ctrl, shift, alt) = (key_down(VK_CONTROL.0.into()), key_down(VK_SHIFT.0.into()), key_down(VK_MENU.0.into()));
                // Alt+F4 e Alt+Espaço são do Windows.
                if msg == WM_SYSKEYDOWN && (code == VK_F4.0 || code == VK_SPACE.0) {
                    return def();
                }
                if matches!(code, 0x10..=0x12) && (lp.0 >> 30) & 1 == 0 {
                    push(Ev::Mods);
                }
                if matches!(code, 0x10..=0x12 | 0x5b | 0x5c | 0xe5 | 0xe7) {
                    return if msg == WM_SYSKEYDOWN { LRESULT(0) } else { def() };
                }
                // AltGr chega como Ctrl+Alt: é letra (como "/" no teclado brasileiro), não atalho.
                let altgr = ctrl && alt && key_down(VK_RMENU.0.into());
                let printable = code >= 0x30 && !(0x60..=0x87).contains(&code);
                if !(altgr && printable) {
                    let m = Mods { ctrl: ctrl && !altgr, shift, alt: alt && !altgr };
                    push(Ev::Key(Key { vk: neutral(code, lp), m }));
                }
                LRESULT(0)
            }
            WM_KEYUP | WM_SYSKEYUP => {
                if matches!(wp.0, 0x10..=0x12) {
                    push(Ev::Mods);
                }
                def()
            }
            WM_SYSCHAR => {
                if wp.0 == 0x20 {
                    def()
                } else {
                    LRESULT(0)
                }
            }
            WM_CHAR => {
                let u = wp.0 as u16;
                if (0xd800..0xdc00).contains(&u) {
                    HIGH.set(u);
                } else {
                    let c = if (0xdc00..0xe000).contains(&u) {
                        char::decode_utf16([HIGH.take(), u]).next().and_then(std::result::Result::ok)
                    } else {
                        char::from_u32(u32::from(u))
                    };
                    if let Some(c) = c.filter(|c| !c.is_control()) {
                        push(Ev::Char(c));
                    }
                }
                LRESULT(0)
            }
            WM_IME_STARTCOMPOSITION => {
                if let Some(r) = CARET.get() {
                    let himc = ImmGetContext(h);
                    if !himc.is_invalid() {
                        let p = POINT { x: r.x, y: r.y };
                        let cf = COMPOSITIONFORM { dwStyle: CFS_POINT, ptCurrentPos: p, rcArea: RECT::default() };
                        let _ = ImmSetCompositionWindow(himc, &cf);
                        let _ = ImmReleaseContext(h, himc);
                    }
                }
                def()
            }
            WM_SETFOCUS => {
                let _ = CreateCaret(h, None, 1, 18);
                push(Ev::Focus(true));
                LRESULT(0)
            }
            WM_KILLFOCUS => {
                let _ = DestroyCaret();
                push(Ev::Focus(false));
                LRESULT(0)
            }
            WM_SETCURSOR if (lp.0 & 0xffff) as u32 == HTCLIENT => {
                apply_cursor(CURSOR.get());
                LRESULT(1)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(h, &mut ps);
                let (src, w, ht) = CANVAS.get();
                if src != 0 {
                    let r = ps.rcPaint;
                    let r = Rect::new(r.left, r.top, r.right - r.left, r.bottom - r.top).intersect(Rect::new(0, 0, w, ht));
                    let _ = BitBlt(dc, r.x, r.y, r.w, r.h, Some(HDC(src as *mut _)), r.x, r.y, SRCCOPY);
                }
                let _ = EndPaint(h, &ps);
                LRESULT(0)
            }
            WM_SIZE => {
                if wp.0 as u32 != SIZE_MINIMIZED {
                    push(Ev::Size((lp.0 & 0xffff) as i32, (lp.0 >> 16 & 0xffff) as i32));
                    pump();
                }
                LRESULT(0)
            }
            WM_ENTERSIZEMOVE => {
                MODAL.set(true);
                SetTimer(Some(h), 1, 30, None);
                LRESULT(0)
            }
            WM_EXITSIZEMOVE => {
                MODAL.set(false);
                let _ = KillTimer(Some(h), 1);
                LRESULT(0)
            }
            // Enquanto a janela é arrastada o laço principal fica parado; este relógio mantém o terminal vivo.
            WM_TIMER if MODAL.get() => {
                pump();
                LRESULT(0)
            }
            WM_GETMINMAXINFO => {
                let k = GetDpiForWindow(h).max(96) as i32;
                let mm = &mut *(lp.0 as *mut MINMAXINFO);
                mm.ptMinTrackSize = POINT { x: 620 * k / 96, y: 380 * k / 96 };
                LRESULT(0)
            }
            WM_DPICHANGED => {
                push(Ev::Dpi((wp.0 & 0xffff) as f32 / 96.0));
                let r = &*(lp.0 as *const RECT);
                let _ = SetWindowPos(h, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                LRESULT(0)
            }
            WM_SETTINGCHANGE | WM_THEMECHANGED => {
                push(Ev::Theme);
                def()
            }
            WM_COPYDATA => {
                let cd = &*(lp.0 as *const COPYDATASTRUCT);
                if cd.dwData == OPEN_TAG && cd.cbData < 65536 {
                    let b = if cd.cbData == 0 { &[][..] } else { std::slice::from_raw_parts(cd.lpData.cast::<u8>(), cd.cbData as usize) };
                    push(Ev::Open(String::from_utf8_lossy(b).into_owned()));
                    return LRESULT(1);
                }
                LRESULT(0)
            }
            WM_DROPFILES => {
                let d = HDROP(wp.0 as *mut _);
                let n = DragQueryFileW(d, u32::MAX, None);
                let mut v = Vec::new();
                for i in 0..n {
                    let len = DragQueryFileW(d, i, None) as usize;
                    let mut b = vec![0u16; len + 1];
                    DragQueryFileW(d, i, Some(&mut b));
                    v.push(PathBuf::from(String::from_utf16_lossy(&b[..len])));
                }
                let mut p = POINT::default();
                let _ = DragQueryPoint(d, &mut p);
                DragFinish(d);
                push(Ev::Drop(v, p.x, p.y));
                LRESULT(0)
            }
            WM_WAKE => LRESULT(0),
            WM_CLOSE => {
                push(Ev::Close);
                LRESULT(0)
            }
            // Desligando o computador: guarda tudo antes.
            WM_ENDSESSION if wp.0 != 0 => {
                APP.with(|a| {
                    if let Ok(mut a) = a.try_borrow_mut()
                        && let Some(a) = a.as_mut()
                    {
                        a.save_state();
                        a.keep_drafts();
                        a.wind_down();
                    }
                });
                LRESULT(0)
            }
            m if m == WM_APP + 2 => {
                let _ = DestroyWindow(h);
                LRESULT(0)
            }
            WM_DESTROY => {
                WINDOW.store(0, Ordering::Release);
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => def(),
        }
    }
}
