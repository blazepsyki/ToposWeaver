// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::connection::{KeyboardIndicators, RemoteInput};

pub fn current_keyboard_indicators() -> KeyboardIndicators {
    #[cfg(windows)]
    {
        unsafe extern "system" {
            fn GetKeyState(nVirtKey: i32) -> i16;
        }

        KeyboardIndicators {
            num_lock: (unsafe { GetKeyState(0x90) } & 1) != 0,
            caps_lock: (unsafe { GetKeyState(0x14) } & 1) != 0,
            scroll_lock: (unsafe { GetKeyState(0x91) } & 1) != 0,
        }
    }

    #[cfg(not(windows))]
    {
        KeyboardIndicators::default()
    }
}

pub fn is_numlock_conflict_scancode(code: u8) -> bool {
    matches!(code, 0x47 | 0x48 | 0x49 | 0x4B | 0x4C | 0x4D | 0x4F | 0x50 | 0x51 | 0x52 | 0x53)
}

pub fn remote_secure_attention_inputs(down: bool) -> Vec<RemoteInput> {
    vec![RemoteInput::KeyboardScancode {
        code: 0x53,
        extended: true,
        down,
    }]
}

pub fn unicode_inputs_for_text(text: &str) -> Vec<RemoteInput> {
    let mut inputs = Vec::new();

    for ch in text.chars() {
        let codepoint = ch as u32;
        if codepoint > 0xFFFF {
            continue;
        }

        let codepoint = codepoint as u16;
        inputs.push(RemoteInput::KeyboardUnicode {
            codepoint,
            down: true,
        });
        inputs.push(RemoteInput::KeyboardUnicode {
            codepoint,
            down: false,
        });
    }

    inputs
}
