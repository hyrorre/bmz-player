//! Keyboard state for beatoraja's `main_state.key_pressed` and `key_just_pressed`.
//!
//! Physical holds and edges always use libGDX 1.14.2 (beatoraja 0.9.0).
//! The legacy profile option translates queries, never the stored state.

/// Number of `u64` words in [`LuaKeyboardState`]; keycodes are `0..256`.
pub const LUA_KEYBOARD_WORDS: usize = 4;

/// Bit set of pressed libGDX keycodes.
pub type LuaKeyboardState = [u64; LUA_KEYBOARD_WORDS];

/// Display names from libGDX 1.14.2 `Input.Keys.toString`.
const GDX_KEY_NAMES: &[(i32, &str)] = &[
    (0, "Unknown"),
    (1, "Soft Left"),
    (2, "Soft Right"),
    (3, "Home"),
    (4, "Back"),
    (5, "Call"),
    (6, "End Call"),
    (7, "0"),
    (8, "1"),
    (9, "2"),
    (10, "3"),
    (11, "4"),
    (12, "5"),
    (13, "6"),
    (14, "7"),
    (15, "8"),
    (16, "9"),
    (17, "*"),
    (18, "#"),
    (19, "Up"),
    (20, "Down"),
    (21, "Left"),
    (22, "Right"),
    (23, "Center"),
    (24, "Volume Up"),
    (25, "Volume Down"),
    (26, "Power"),
    (27, "Camera"),
    (28, "Clear"),
    (29, "A"),
    (30, "B"),
    (31, "C"),
    (32, "D"),
    (33, "E"),
    (34, "F"),
    (35, "G"),
    (36, "H"),
    (37, "I"),
    (38, "J"),
    (39, "K"),
    (40, "L"),
    (41, "M"),
    (42, "N"),
    (43, "O"),
    (44, "P"),
    (45, "Q"),
    (46, "R"),
    (47, "S"),
    (48, "T"),
    (49, "U"),
    (50, "V"),
    (51, "W"),
    (52, "X"),
    (53, "Y"),
    (54, "Z"),
    (55, ","),
    (56, "."),
    (57, "L-Alt"),
    (58, "R-Alt"),
    (59, "L-Shift"),
    (60, "R-Shift"),
    (61, "Tab"),
    (62, "Space"),
    (63, "SYM"),
    (64, "Explorer"),
    (65, "Envelope"),
    (66, "Enter"),
    (67, "Delete"),
    (68, "`"),
    (69, "-"),
    (70, "="),
    (71, "["),
    (72, "]"),
    (73, "\\"),
    (74, ";"),
    (75, "'"),
    (76, "/"),
    (77, "@"),
    (78, "Num"),
    (79, "Headset Hook"),
    (80, "Focus"),
    (81, "Plus"),
    (82, "Menu"),
    (83, "Notification"),
    (84, "Search"),
    (85, "Play/Pause"),
    (86, "Stop Media"),
    (87, "Next Media"),
    (88, "Prev Media"),
    (89, "Rewind"),
    (90, "Fast Forward"),
    (91, "Mute"),
    (92, "Page Up"),
    (93, "Page Down"),
    (94, "PICTSYMBOLS"),
    (95, "SWITCH_CHARSET"),
    (96, "A Button"),
    (97, "B Button"),
    (98, "C Button"),
    (99, "X Button"),
    (100, "Y Button"),
    (101, "Z Button"),
    (102, "L1 Button"),
    (103, "R1 Button"),
    (104, "L2 Button"),
    (105, "R2 Button"),
    (106, "Left Thumb"),
    (107, "Right Thumb"),
    (108, "Start"),
    (109, "Select"),
    (110, "Button Mode"),
    (111, "Escape"),
    (112, "Forward Delete"),
    (115, "Caps Lock"),
    (116, "Scroll Lock"),
    (120, "Print"),
    (121, "Pause"),
    (123, "End"),
    (124, "Insert"),
    (129, "L-Ctrl"),
    (130, "R-Ctrl"),
    (131, "F1"),
    (132, "F2"),
    (133, "F3"),
    (134, "F4"),
    (135, "F5"),
    (136, "F6"),
    (137, "F7"),
    (138, "F8"),
    (139, "F9"),
    (140, "F10"),
    (141, "F11"),
    (142, "F12"),
    (143, "Num Lock"),
    (144, "Numpad 0"),
    (145, "Numpad 1"),
    (146, "Numpad 2"),
    (147, "Numpad 3"),
    (148, "Numpad 4"),
    (149, "Numpad 5"),
    (150, "Numpad 6"),
    (151, "Numpad 7"),
    (152, "Numpad 8"),
    (153, "Numpad 9"),
    (154, "Num /"),
    (155, "Num *"),
    (156, "Num -"),
    (157, "Num +"),
    (158, "Num ."),
    (159, "Num ,"),
    (160, "Num Enter"),
    (161, "Num ="),
    (162, "Num ("),
    (163, "Num )"),
    (183, "F13"),
    (184, "F14"),
    (185, "F15"),
    (186, "F16"),
    (187, "F17"),
    (188, "F18"),
    (189, "F19"),
    (190, "F20"),
    (191, "F21"),
    (192, "F22"),
    (193, "F23"),
    (194, "F24"),
    (243, ":"),
];

/// BMZ keyboard control names (`input/winit.rs`) and the libGDX keycode the
/// LWJGL desktop backend reports for the same physical key.
const BMZ_KEY_TO_GDX: &[(&str, i32)] = &[
    ("0", 7),
    ("1", 8),
    ("2", 9),
    ("3", 10),
    ("4", 11),
    ("5", 12),
    ("6", 13),
    ("7", 14),
    ("8", 15),
    ("9", 16),
    ("A", 29),
    ("B", 30),
    ("C", 31),
    ("D", 32),
    ("E", 33),
    ("F", 34),
    ("G", 35),
    ("H", 36),
    ("I", 37),
    ("J", 38),
    ("K", 39),
    ("L", 40),
    ("M", 41),
    ("N", 42),
    ("O", 43),
    ("P", 44),
    ("Q", 45),
    ("R", 46),
    ("S", 47),
    ("T", 48),
    ("U", 49),
    ("V", 50),
    ("W", 51),
    ("X", 52),
    ("Y", 53),
    ("Z", 54),
    ("Home", 3),
    ("ArrowUp", 19),
    ("ArrowDown", 20),
    ("ArrowLeft", 21),
    ("ArrowRight", 22),
    ("Comma", 55),
    ("Period", 56),
    ("LAlt", 57),
    ("RAlt", 58),
    ("LShift", 59),
    ("RShift", 60),
    ("Tab", 61),
    ("Space", 62),
    ("SuperLeft", 63),
    ("SuperRight", 63),
    ("Enter", 66),
    ("Backspace", 67),
    ("Backquote", 68),
    ("Minus", 69),
    ("Equal", 70),
    ("BracketLeft", 71),
    ("BracketRight", 72),
    ("Backslash", 73),
    ("Semicolon", 74),
    ("Quote", 75),
    ("Slash", 76),
    ("ContextMenu", 82),
    ("PageUp", 92),
    ("PageDown", 93),
    ("Escape", 111),
    ("Delete", 112),
    ("CapsLock", 115),
    ("ScrollLock", 116),
    ("PrintScreen", 120),
    ("Pause", 121),
    ("End", 123),
    ("Insert", 124),
    ("LControl", 129),
    ("RControl", 130),
    ("F1", 131),
    ("F2", 132),
    ("F3", 133),
    ("F4", 134),
    ("F5", 135),
    ("F6", 136),
    ("F7", 137),
    ("F8", 138),
    ("F9", 139),
    ("F10", 140),
    ("F11", 141),
    ("F12", 142),
    ("NumLock", 143),
    ("Numpad0", 144),
    ("Numpad1", 145),
    ("Numpad2", 146),
    ("Numpad3", 147),
    ("Numpad4", 148),
    ("Numpad5", 149),
    ("Numpad6", 150),
    ("Numpad7", 151),
    ("Numpad8", 152),
    ("Numpad9", 153),
    ("NumpadDivide", 154),
    ("NumpadMultiply", 155),
    ("NumpadSubtract", 156),
    ("NumpadAdd", 157),
    ("NumpadDecimal", 158),
    ("NumpadEnter", 160),
    ("NumpadEqual", 161),
    ("F13", 183),
    ("F14", 184),
    ("F15", 185),
    ("F16", 186),
    ("F17", 187),
    ("F18", 188),
    ("F19", 189),
    ("F20", 190),
    ("F21", 191),
    ("F22", 192),
    ("F23", 193),
    ("F24", 194),
];

/// `Input.Keys.valueOf`: exact, case-sensitive names only.
pub fn gdx_keycode_from_name(name: &str) -> Option<i32> {
    GDX_KEY_NAMES.iter().find(|(_, key)| *key == name).map(|(code, _)| *code)
}

/// Post-0.8.9 Lua skins also accept case-insensitive display names and Input.Keys fields.
pub(crate) fn lua_input_keycode(name: &str) -> Option<i32> {
    const FIELD_ALIASES: &[(&str, i32)] = &[
        ("NUM_0", 7),
        ("NUM_1", 8),
        ("NUM_2", 9),
        ("NUM_3", 10),
        ("NUM_4", 11),
        ("NUM_5", 12),
        ("NUM_6", 13),
        ("NUM_7", 14),
        ("NUM_8", 15),
        ("NUM_9", 16),
        ("ALT_LEFT", 57),
        ("ALT_RIGHT", 58),
        ("APOSTROPHE", 75),
        ("AT", 77),
        ("BACKSLASH", 73),
        ("COMMA", 55),
        ("DEL", 67),
        ("BACKSPACE", 67),
        ("FORWARD_DEL", 112),
        ("DPAD_CENTER", 23),
        ("DPAD_DOWN", 20),
        ("DPAD_LEFT", 21),
        ("DPAD_RIGHT", 22),
        ("DPAD_UP", 19),
        ("ENDCALL", 6),
        ("EQUALS", 70),
        ("GRAVE", 68),
        ("HEADSETHOOK", 79),
        ("LEFT_BRACKET", 71),
        ("MEDIA_FAST_FORWARD", 90),
        ("MEDIA_NEXT", 87),
        ("MEDIA_PLAY_PAUSE", 85),
        ("MEDIA_PREVIOUS", 88),
        ("MEDIA_REWIND", 89),
        ("MEDIA_STOP", 86),
        ("MINUS", 69),
        ("PERIOD", 56),
        ("POUND", 18),
        ("RIGHT_BRACKET", 72),
        ("SEMICOLON", 74),
        ("SHIFT_LEFT", 59),
        ("SHIFT_RIGHT", 60),
        ("SLASH", 76),
        ("SOFT_LEFT", 1),
        ("SOFT_RIGHT", 2),
        ("STAR", 17),
        ("VOLUME_DOWN", 25),
        ("VOLUME_UP", 24),
        ("META_ALT_LEFT_ON", 16),
        ("META_ALT_ON", 2),
        ("META_ALT_RIGHT_ON", 32),
        ("META_SHIFT_LEFT_ON", 64),
        ("META_SHIFT_ON", 1),
        ("META_SHIFT_RIGHT_ON", 128),
        ("META_SYM_ON", 4),
        ("CONTROL_LEFT", 129),
        ("CONTROL_RIGHT", 130),
        ("PAGE_UP", 92),
        ("PAGE_DOWN", 93),
        ("BUTTON_CIRCLE", 255),
        ("BUTTON_A", 96),
        ("BUTTON_B", 97),
        ("BUTTON_C", 98),
        ("BUTTON_X", 99),
        ("BUTTON_Y", 100),
        ("BUTTON_Z", 101),
        ("BUTTON_L1", 102),
        ("BUTTON_R1", 103),
        ("BUTTON_L2", 104),
        ("BUTTON_R2", 105),
        ("BUTTON_THUMBL", 106),
        ("BUTTON_THUMBR", 107),
        ("BUTTON_START", 108),
        ("BUTTON_SELECT", 109),
        ("BUTTON_MODE", 110),
        ("NUMPAD_0", 144),
        ("NUMPAD_1", 145),
        ("NUMPAD_2", 146),
        ("NUMPAD_3", 147),
        ("NUMPAD_4", 148),
        ("NUMPAD_5", 149),
        ("NUMPAD_6", 150),
        ("NUMPAD_7", 151),
        ("NUMPAD_8", 152),
        ("NUMPAD_9", 153),
        ("COLON", 243),
        ("CAPS_LOCK", 115),
        ("PRINT_SCREEN", 120),
        ("SCROLL_LOCK", 116),
        ("NUMPAD_DIVIDE", 154),
        ("NUMPAD_MULTIPLY", 155),
        ("NUMPAD_SUBTRACT", 156),
        ("NUMPAD_ADD", 157),
        ("NUMPAD_DOT", 158),
        ("NUMPAD_COMMA", 159),
        ("NUMPAD_ENTER", 160),
        ("NUMPAD_EQUALS", 161),
        ("NUMPAD_LEFT_PAREN", 162),
        ("NUMPAD_RIGHT_PAREN", 163),
        ("NUM_LOCK", 143),
        ("WORLD_1", 240),
        ("WORLD_2", 241),
        ("MAX_KEYCODE", 255),
    ];
    GDX_KEY_NAMES
        .iter()
        .find(|(_, key)| key.eq_ignore_ascii_case(name))
        .map(|(code, _)| *code)
        .or_else(|| {
            FIELD_ALIASES
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, code)| *code)
        })
}

/// Query a held key or a press edge using the 0.8.9 desktop mapping. Display
/// names have already resolved to their modern codes, unlike numeric arguments.
pub(crate) fn legacy_key_pressed(code: i32, numeric: bool, pressed: impl Fn(i32) -> bool) -> bool {
    match code {
        131 if numeric => pressed(111),         // Escape
        132 if numeric => pressed(123),         // End
        133 if numeric => pressed(124),         // Insert
        244..=255 => pressed(code - 244 + 131), // F1..F12
        111 | 123 | 124 | 134..=142 if numeric => false,
        // LWJGL2 combined the keypad operators and Enter with regular keys.
        17 => pressed(17) || pressed(155),
        56 => pressed(56) || pressed(158),
        66 => pressed(66) || pressed(160),
        69 => pressed(69) || pressed(156),
        76 => pressed(76) || pressed(154),
        81 => pressed(81) || pressed(157),
        // Super, lock keys, Print, Pause, keypad operators and F13..F24.
        63 | 115 | 116 | 120 | 121 | 143 | 154..=163 | 183..=194 | 240 | 241 => false,
        _ => pressed(code),
    }
}

/// The libGDX keycode for a BMZ keyboard control name, if the key exists there.
pub fn gdx_keycode_for_bmz_key(name: &str) -> Option<i32> {
    BMZ_KEY_TO_GDX.iter().find(|(key, _)| *key == name).map(|(_, code)| *code)
}

/// Collects held BMZ keyboard controls. Names without a libGDX key, such as
/// controller buttons, are ignored.
pub fn lua_keyboard_state<'a>(names: impl IntoIterator<Item = &'a str>) -> LuaKeyboardState {
    let mut state = [0; LUA_KEYBOARD_WORDS];
    for code in names.into_iter().filter_map(gdx_keycode_for_bmz_key) {
        let code = code as usize;
        state[code / 64] |= 1 << (code % 64);
    }
    state
}

/// `Gdx.input.isKeyPressed(keycode)` for codes `>= 0`; anything else is false.
pub fn lua_keyboard_pressed(state: &LuaKeyboardState, keycode: i32) -> bool {
    usize::try_from(keycode)
        .ok()
        .filter(|code| *code < LUA_KEYBOARD_WORDS * 64)
        .is_some_and(|code| state[code / 64] & (1 << (code % 64)) != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gdx_names_match_libgdx_1_14_2() {
        assert_eq!(GDX_KEY_NAMES.len(), 167);
        for (code, name) in GDX_KEY_NAMES {
            assert_eq!(gdx_keycode_from_name(name), Some(*code), "{name}");
        }
        assert_eq!(gdx_keycode_from_name("Escape"), Some(111));
        assert_eq!(gdx_keycode_from_name("F1"), Some(131));
        assert_eq!(gdx_keycode_from_name("F24"), Some(194));
        assert_eq!(gdx_keycode_from_name("Num Enter"), Some(160));
        assert_eq!(gdx_keycode_from_name("L-Shift"), Some(59));
        assert_eq!(gdx_keycode_from_name("Numpad 0"), Some(144));
        // valueOf is case-sensitive and does not know BMZ names.
        assert_eq!(gdx_keycode_from_name("escape"), None);
        assert_eq!(gdx_keycode_from_name("LShift"), None);
    }

    #[test]
    fn every_bmz_key_maps_to_a_defined_gdx_keycode() {
        for (name, code) in BMZ_KEY_TO_GDX {
            assert!(GDX_KEY_NAMES.iter().any(|(defined, _)| defined == code), "{name} -> {code}");
        }
    }

    #[test]
    fn legacy_queries_match_only_the_intended_physical_keys() {
        for (key, modern, legacy) in [
            ("Escape", 111, 131),
            ("End", 123, 132),
            ("Insert", 124, 133),
            ("F1", 131, 244),
            ("F2", 132, 245),
            ("F3", 133, 246),
            ("F12", 142, 255),
            ("NumpadEnter", 160, 66),
            ("NumpadDivide", 154, 76),
            ("NumpadMultiply", 155, 17),
            ("NumpadSubtract", 156, 69),
            ("NumpadAdd", 157, 81),
            ("NumpadDecimal", 158, 56),
        ] {
            assert_eq!(gdx_keycode_for_bmz_key(key), Some(modern));
            let state = lua_keyboard_state([key]);
            for code in 0..=255 {
                let held = |id| lua_keyboard_pressed(&state, id);
                assert_eq!(held(code), code == modern, "{key}: modern {code}");
                assert_eq!(
                    legacy_key_pressed(code, true, held),
                    code == legacy,
                    "{key}: old {code}"
                );
            }
        }
        for (key, field, code) in [
            ("NumLock", "NUM_LOCK", 143),
            ("CapsLock", "CAPS_LOCK", 115),
            ("PrintScreen", "PRINT_SCREEN", 120),
            ("ScrollLock", "SCROLL_LOCK", 116),
            ("Pause", "PAUSE", 121),
            ("NumpadEqual", "NUMPAD_EQUALS", 161),
            ("F13", "F13", 183),
            ("F24", "F24", 194),
            ("SuperLeft", "SYM", 63),
        ] {
            assert_eq!(gdx_keycode_for_bmz_key(key), Some(code));
            assert_eq!(lua_input_keycode(field), Some(code));
            assert!(!legacy_key_pressed(code, false, |id| id == code));
        }
    }

    #[test]
    fn keyboard_state_holds_mapped_keys_only() {
        let state = lua_keyboard_state(["A", "LShift", "NumpadEnter", "F12", "Button1", "AxisX"]);
        for code in [29, 59, 160, 142] {
            assert!(lua_keyboard_pressed(&state, code), "{code}");
        }
        for code in [-1, 0, 30, 60, 66, 255, 256, i32::MAX, i32::MIN] {
            assert!(!lua_keyboard_pressed(&state, code), "{code}");
        }
        assert_ne!(lua_keyboard_state(["Enter", "NumpadEnter"]), lua_keyboard_state(["Enter"]));
    }
}
