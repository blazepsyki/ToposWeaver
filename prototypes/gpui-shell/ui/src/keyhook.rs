//! 원격 화면에 포커스가 있을 때 물리 키를 scancode 그대로 가로챕니다.
//!
//! GPUI의 KeyDownEvent에는 scancode가 없고 한/영, 한자 키는 이름 있는 키로 오지 않습니다.
//! 그래서 이 스레드의 메시지 큐에만 WH_GETMESSAGE 훅을 걸어 GPUI보다 먼저 읽고,
//! 원격으로 보낸 메시지는 WM_NULL로 바꿔 로컬에서 다시 처리되지 않게 합니다.
//! 다른 프로그램의 입력에는 영향이 없습니다.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;
use topos_proto_core::{Input, Session};
use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

thread_local! {
    static TARGETS: RefCell<HashMap<isize, Arc<Session>>> = RefCell::default();
}

pub fn install() {
    let h = unsafe { SetWindowsHookExW(WH_GETMESSAGE, Some(hook), std::ptr::null_mut(), GetCurrentThreadId()) };
    assert!(!h.is_null(), "키 훅 설치 실패");
}

pub fn set_target(hwnd: isize, session: &Arc<Session>) {
    TARGETS.with_borrow_mut(|t| {
        if t.get(&hwnd).is_some_and(|s| Arc::ptr_eq(s, session)) {
            return;
        }
        if let Some(old) = t.insert(hwnd, session.clone()) {
            old.send(Input::ReleaseAll);
        }
    });
}

/// 대상이 이 세션일 때만 해제하고, 눌린 채 남은 키를 원격에서 뗍니다.
pub fn clear_target(hwnd: isize, id: &str) {
    if TARGETS.with_borrow(|t| t.get(&hwnd).is_some_and(|s| s.id == id)) {
        clear_window(hwnd);
    }
}

pub fn clear_window(hwnd: isize) {
    if let Some(s) = TARGETS.with_borrow_mut(|t| t.remove(&hwnd)) {
        s.send(Input::ReleaseAll);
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
            TARGETS.with_borrow(|t| {
                if let Some(s) = t.get(&(msg.hwnd as isize)) {
                    let key = Input::Key {
                        scancode: (msg.lParam >> 16) as u8,
                        extended: msg.lParam >> 24 & 1 == 1,
                        vk: msg.wParam as u16,
                        down,
                    };
                    s.send(key);
                    msg.message = WM_NULL;
                }
            });
        }
    }
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) }
}
