// SPDX-License-Identifier: MIT OR Apache-2.0

//! 원격 화면에 포커스가 있을 때 물리 키를 scancode 그대로 가로챕니다.
//!
//! GPUI의 키 이벤트에는 scancode가 없고 한/영, 한자 키는 이름 있는 키로 오지 않습니다. 그래서 화면
//! 스레드의 메시지 큐에만 `WH_GETMESSAGE` 훅을 걸어 GPUI보다 먼저 읽고, 원격으로 보낸 메시지는
//! `WM_NULL`로 바꿔 로컬에서 다시 처리되지 않게 합니다. 다른 프로그램의 입력에는 영향이 없습니다.

use std::cell::RefCell;
use std::collections::HashMap;

use futures::channel::mpsc::UnboundedSender;
use gpui::{FocusHandle, Window};
use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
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
}

thread_local! {
    static TARGETS: RefCell<HashMap<isize, Target>> = RefCell::default();
}

pub fn install() {
    let hook = unsafe { SetWindowsHookExW(WH_GETMESSAGE, Some(hook), std::ptr::null_mut(), GetCurrentThreadId()) };
    if hook.is_null() {
        log::error!("키 훅을 설치하지 못했습니다. 원격 화면에 키를 보낼 수 없습니다.");
    }
}

pub fn set_target(hwnd: isize, session: u64, focus: &FocusHandle, keys: &UnboundedSender<HookKey>) {
    TARGETS.with_borrow_mut(|targets| {
        if targets.get(&hwnd).is_some_and(|t| t.session == session) {
            return;
        }
        if let Some(old) = targets.insert(hwnd, Target { session, focus: focus.clone(), keys: keys.clone() }) {
            let _ = old.keys.unbounded_send(HookKey::ReleaseAll);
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
        if let Some(down) = down {
            TARGETS.with_borrow(|targets| {
                if let Some(target) = targets.get(&(msg.hwnd as isize)) {
                    let _ = target.keys.unbounded_send(HookKey::Key {
                        code: (msg.lParam >> 16) as u8,
                        extended: msg.lParam >> 24 & 1 == 1,
                        vk: msg.wParam as u16,
                        down,
                    });
                    msg.message = WM_NULL;
                }
            });
        }
    }
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) }
}
