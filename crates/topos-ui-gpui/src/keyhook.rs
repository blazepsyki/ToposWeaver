// SPDX-License-Identifier: MIT OR Apache-2.0

//! 원격 화면에 포커스가 있을 때 물리 키를 scancode 그대로 가로챕니다.
//!
//! GPUI의 키 이벤트에는 scancode가 없고 한/영, 한자 키는 이름 있는 키로 오지 않습니다. 그래서 화면
//! 스레드의 메시지 큐에만 `WH_GETMESSAGE` 훅을 걸어 GPUI보다 먼저 읽고, 원격으로 보낸 메시지는
//! `WM_NULL`로 바꿔 로컬에서 다시 처리되지 않게 합니다. 다른 프로그램의 입력에는 영향이 없습니다.
//!
//! Windows 키와 Alt+Tab은 메시지 큐에 오기 전에 Windows가 처리합니다. 전체 화면이거나 원격에 보내도록 설정했으면
//! [`Capture`]가 그 키만 먼저 가져옵니다. 이 훅은 모든 키 입력을 거치므로 원격 화면을 쓰는 동안에만 둡니다.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use gpui::{FocusHandle, Window};
use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub enum HookKey {
    Key { code: u8, extended: bool, vk: u16, down: bool },
    /// 포커스를 잃었으니 눌린 키를 모두 뗍니다.
    ReleaseAll,
}

struct Target {
    session: u64,
    focus: FocusHandle,
    keys: UnboundedSender<HookKey>,
    capture: Option<Capture>,
}

thread_local! {
    static TARGETS: RefCell<HashMap<isize, Target>> = RefCell::default();
    static FULL_SCREEN: RefCell<Option<UnboundedSender<isize>>> = RefCell::default();
}

/// 키 훅을 설치합니다. 돌려준 곳으로 전체 화면 단축키(`Ctrl+Alt+Break`)를 누른 창을 알립니다. GPUI는 Break 키를 알리지 않습니다.
pub fn install() -> UnboundedReceiver<isize> {
    let (pressed, full_screen) = unbounded();
    FULL_SCREEN.set(Some(pressed));
    let hook = unsafe { SetWindowsHookExW(WH_GETMESSAGE, Some(hook), std::ptr::null_mut(), GetCurrentThreadId()) };
    if hook.is_null() {
        log::error!("키 훅을 설치하지 못했습니다. 원격 화면에 키를 보낼 수 없습니다.");
    }
    full_screen
}

pub fn set_target(hwnd: isize, session: u64, focus: &FocusHandle, keys: &UnboundedSender<HookKey>) {
    TARGETS.with_borrow_mut(|targets| {
        if targets.get(&hwnd).is_some_and(|t| t.session == session) {
            return;
        }
        if let Some(old) = targets.insert(hwnd, Target { session, focus: focus.clone(), keys: keys.clone(), capture: None }) {
            let _ = old.keys.unbounded_send(HookKey::ReleaseAll);
        }
    });
}

/// 이 세션이 키를 받는 동안 Windows 키와 Alt+Tab도 받을지 정합니다.
pub fn capture_system_keys(hwnd: isize, session: u64, on: bool) {
    TARGETS.with_borrow_mut(|targets| {
        if let Some(target) = targets.get_mut(&hwnd).filter(|t| t.session == session)
            && target.capture.is_some() != on
        {
            target.capture = on.then(|| Capture::new(hwnd, target.keys.clone()));
        }
    });
}

/// 대상이 이 세션일 때만 해제합니다.
pub fn clear_target(hwnd: isize, session: u64) {
    TARGETS.with_borrow_mut(|targets| {
        if targets.get(&hwnd).is_some_and(|t| t.session == session)
            && let Some(old) = targets.remove(&hwnd)
        {
            let _ = old.keys.unbounded_send(HookKey::ReleaseAll);
        }
    });
}

/// 다른 탭으로 옮긴 세션은 더 그려지지 않아 스스로 해제하지 못하므로, 창을 그릴 때 확인합니다.
pub fn drop_unfocused(hwnd: isize, window: &Window) {
    let lost = TARGETS.with_borrow(|t| t.get(&hwnd).filter(|t| !t.focus.is_focused(window)).map(|t| t.session));
    if let Some(session) = lost {
        clear_target(hwnd, session);
    }
}

unsafe extern "system" fn hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && wparam == PM_REMOVE as usize {
        let msg = unsafe { &mut *(lparam as *mut MSG) };
        let down = match msg.message {
            WM_KEYDOWN | WM_SYSKEYDOWN => Some(true),
            WM_KEYUP | WM_SYSKEYUP => Some(false),
            _ => None,
        };
        let held = |vk: u16| unsafe { GetKeyState(vk.into()) } < 0;
        let vk = msg.wParam as u16;
        if let Some(down) = down
            && matches!(vk, VK_CANCEL | VK_PAUSE)
            && held(VK_CONTROL)
            && held(VK_MENU)
        {
            let repeated = msg.lParam >> 30 & 1 == 1;
            if down && !repeated {
                FULL_SCREEN.with_borrow(|pressed| pressed.as_ref().map(|p| p.unbounded_send(msg.hwnd as isize)));
            }
            msg.message = WM_NULL;
            return unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) };
        }
        // Windows 키를 누르면 이 PC의 시작 메뉴가 열리므로 원격에는 보내지 않습니다.
        if let Some(down) = down.filter(|_| !matches!(vk, VK_LWIN | VK_RWIN)) {
            TARGETS.with_borrow(|targets| {
                if let Some(target) = targets.get(&(msg.hwnd as isize)) {
                    let _ = target.keys.unbounded_send(HookKey::Key {
                        code: (msg.lParam >> 16) as u8,
                        extended: msg.lParam >> 24 & 1 == 1,
                        vk,
                        down,
                    });
                    msg.message = WM_NULL;
                }
            });
        }
    }
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) }
}

/// Windows가 먼저 처리하는 키를 가져오는 스레드입니다. 화면 스레드가 바빠도 다른 프로그램의 입력이 늦어지지 않게
/// 따로 두며, 버리면 훅도 없어집니다.
struct Capture {
    thread: u32,
}

impl Capture {
    fn new(hwnd: isize, keys: UnboundedSender<HookKey>) -> Self {
        let (started, thread) = std::sync::mpsc::channel();
        std::thread::spawn(move || unsafe {
            let mut msg = std::mem::zeroed();
            // 종료 메시지를 받을 큐를 먼저 만듭니다.
            PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_NOREMOVE);
            let _ = started.send(GetCurrentThreadId());
            GRAB.set(Some(Grab { hwnd, keys, held: HashSet::new() }));
            let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(grab), GetModuleHandleW(std::ptr::null()), 0);
            if hook.is_null() {
                log::error!("Windows 키와 Alt+Tab을 원격에 보낼 수 없습니다.");
                return;
            }
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {}
            UnhookWindowsHookEx(hook);
        });
        Self { thread: thread.recv().unwrap_or(0) }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        unsafe { PostThreadMessageW(self.thread, WM_QUIT, 0, 0) };
    }
}

struct Grab {
    hwnd: isize,
    keys: UnboundedSender<HookKey>,
    /// 가져온 뒤 아직 떼지 않은 키입니다. 뗄 때도 가져와야 이 PC에 눌린 채로 남지 않습니다.
    held: HashSet<u16>,
}

thread_local! {
    static GRAB: RefCell<Option<Grab>> = RefCell::default();
}

impl Grab {
    /// 이 키를 가져올지 정합니다. `active`는 원격 화면의 창이 맨 앞에 있는지입니다.
    fn takes(&mut self, vk: u16, down: bool, alt: bool, ctrl: bool, active: bool) -> bool {
        if !down {
            return self.held.remove(&vk);
        }
        let system = match vk {
            VK_LWIN | VK_RWIN => true,
            VK_TAB => alt,
            VK_ESCAPE => alt || ctrl,
            _ => false,
        };
        // 다른 창에서 누른 키를 뗄 때 가져오지 않도록 앞의 기록도 지웁니다.
        if active && system { self.held.insert(vk) } else { self.held.remove(&vk) };
        active && system
    }
}

unsafe extern "system" fn grab(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let key = unsafe { &*(lparam as *const KBDLLHOOKSTRUCT) };
        let (vk, down) = (key.vkCode as u16, key.flags & LLKHF_UP == 0);
        let taken = GRAB.with_borrow_mut(|grab| {
            let grab = grab.as_mut()?;
            let ctrl = unsafe { GetAsyncKeyState(VK_CONTROL.into()) } < 0;
            let active = unsafe { GetForegroundWindow() } as isize == grab.hwnd;
            grab.takes(vk, down, key.flags & LLKHF_ALTDOWN != 0, ctrl, active).then(|| {
                let extended = key.flags & LLKHF_EXTENDED != 0;
                let _ = grab.keys.unbounded_send(HookKey::Key { code: key.scanCode as u8, extended, vk, down });
            })
        });
        if taken.is_some() {
            return 1;
        }
    }
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_system_combinations_are_taken() {
        let mut grab = Grab { hwnd: 1, keys: futures::channel::mpsc::unbounded().0, held: HashSet::new() };
        let mut key = |vk, down, alt, ctrl, active| grab.takes(vk, down, alt, ctrl, active);
        assert!(!key(VK_TAB, true, false, false, true));
        assert!(!key(VK_TAB, false, false, false, true));
        assert!(!key(VK_ESCAPE, true, false, false, true));
        assert!(!key(VK_F4, true, true, true, true));
        assert!(key(VK_TAB, true, true, false, true));
        assert!(key(VK_ESCAPE, true, false, true, true));
        // Alt를 먼저 떼거나 다른 창으로 옮긴 뒤에 떼도 짝이 맞아야 합니다.
        assert!(key(VK_TAB, false, false, false, false));
        assert!(!key(VK_TAB, false, false, false, true));
        // 다른 창에서는 이 PC에 그대로 둡니다.
        assert!(key(VK_LWIN, true, false, false, true));
        assert!(!key(VK_LWIN, true, false, false, false));
        assert!(!key(VK_LWIN, false, false, false, true));
    }
}
