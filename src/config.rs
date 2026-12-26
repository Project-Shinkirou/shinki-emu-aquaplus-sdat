use crate::graphics::FontSet;
use abi::{Bytes, ConfigField, SessionMenuItem};
use shinki_emu_abi as abi;
use std::{path::Path, ptr};

// All nested spans point to immutable, library-lifetime storage.
pub(crate) struct Static<T>(pub T);
unsafe impl<const N: usize> Sync for Static<[ConfigField; N]> {}
unsafe impl<const N: usize> Sync for Static<[Bytes; N]> {}
const fn b(s: &'static str) -> Bytes {
    Bytes::from_static(s.as_bytes())
}
const fn field(
    id: &'static str,
    label: &'static str,
    group: &'static str,
    max: i64,
) -> ConfigField {
    let path = max == 0;
    ConfigField {
        id: b(id),
        label: b(label),
        group: b(group),
        default_value: abi::ConfigValue {
            kind: if path {
                abi::VALUE_STRING
            } else {
                abi::VALUE_INTEGER
            },
            reserved: 0,
            integer: if path { 0 } else { -1 },
            number: 0.,
            text: Bytes::EMPTY,
        },
        integer_min: -1,
        integer_max: max,
        number_min: 0.,
        number_max: 0.,
        max_bytes: if path { abi::MAX_CONFIG_TEXT as u32 } else { 0 },
        flags: if path { abi::CONFIG_FLAG_FILE_PATH } else { 0 },
        choices: ptr::null(),
        choice_count: 0,
        description: if path {
            b("Leave empty to use the original game font.")
        } else {
            b("Initial value at launch. -1 keeps the in-game setting.")
        },
        choice_labels: ptr::null(),
        step: if path { 0. } else { 1. },
        unit: Bytes::EMPTY,
    }
}
pub(crate) static FIELDS: Static<[ConfigField; 7]> = Static([
    field("font", "Preferred font", "Text", 0),
    field("fallback_font", "Missing glyph font", "Text", 0),
    field("text_speed", "Text speed", "Text", 9),
    field("auto_speed", "Auto advance speed", "Text", 9),
    field("music_volume", "Music volume", "Audio", 16),
    field("effects_volume", "Sound effects volume", "Audio", 16),
    field("voice_volume", "Voice volume", "Audio", 16),
]);
static EXT: Static<[Bytes; 3]> = Static([b("ttf"), b("otf"), b("ttc")]);
const fn picker(id: &'static str) -> abi::ConfigPathFieldV1 {
    abi::ConfigPathFieldV1 {
        field_id: b(id),
        filter_label: b("OpenType / TrueType"),
        extensions: EXT.0.as_ptr(),
        extension_count: EXT.0.len(),
        validate: Some(validate_font),
    }
}
unsafe extern "C" fn validate_font(path: Bytes, _error: *mut abi::Error) -> abi::Status {
    std::panic::catch_unwind(|| {
        if let Ok(s) = unsafe { path.text(abi::MAX_CONFIG_TEXT) } {
            let p = Path::new(s);
            if p.is_absolute() && FontSet::load(Some(p), None).is_ok() {
                return abi::OK;
            }
        }
        abi::INVALID_ARGUMENT
    })
    .unwrap_or(abi::PANICKED)
}
static PATHS: [abi::ConfigPathFieldV1; 2] = [picker("font"), picker("fallback_font")];
pub(crate) static PICKERS: abi::ConfigPathsV1 = abi::ConfigPathsV1 {
    header: abi::ConfigPathsV1::HEADER,
    fields: PATHS.as_ptr(),
    count: PATHS.len(),
};

pub(crate) struct Settings {
    pub fonts: FontSet,
    pub speeds: [Option<i32>; 2],
    pub volumes: [Option<i32>; 3],
}
impl Settings {
    pub(crate) unsafe fn read(req: &abi::OpenRequest) -> Result<Self, abi::Status> {
        let entries = unsafe {
            abi::borrowed_array(
                req.configuration,
                req.configuration_count,
                abi::MAX_CONFIG_FIELDS,
            )?
        };
        unsafe { abi::validate_config(&FIELDS.0, entries) }.map_err(|_| abi::INVALID_ARGUMENT)?;
        let mut fonts = [None; 2];
        let mut values = [None; 5];
        for entry in entries {
            let id = unsafe { entry.id.text(128)? };
            match id {
                "font" | "fallback_font" => {
                    let raw = unsafe { entry.value.text.text(abi::MAX_CONFIG_TEXT)? };
                    if !raw.is_empty() {
                        let path = Path::new(raw);
                        if !path.is_absolute() {
                            return Err(abi::INVALID_ARGUMENT);
                        }
                        fonts[usize::from(id == "fallback_font")] = Some(path);
                    }
                }
                _ => {
                    let i = match id {
                        "text_speed" => 0,
                        "auto_speed" => 1,
                        "music_volume" => 2,
                        "effects_volume" => 3,
                        "voice_volume" => 4,
                        _ => return Err(abi::INVALID_ARGUMENT),
                    };
                    if entry.value.integer >= 0 {
                        values[i] = Some(entry.value.integer as i32);
                    }
                }
            }
        }
        Ok(Self {
            fonts: FontSet::load(fonts[0], fonts[1]).map_err(|_| abi::INVALID_ARGUMENT)?,
            speeds: [values[0], values[1]],
            volumes: [values[2], values[3], values[4]],
        })
    }
}

const fn item(icon: u32, name: &'static str) -> SessionMenuItem {
    SessionMenuItem {
        control: abi::CONTROL_CORE_BASE + icon,
        icon,
        label: b(name),
    }
}
static ITEMS: [SessionMenuItem; 8] = [
    item(abi::MENU_ICON_QUICK_SAVE, "Quick save"),
    item(abi::MENU_ICON_QUICK_LOAD, "Quick load"),
    item(abi::MENU_ICON_SAVE, "Save"),
    item(abi::MENU_ICON_LOAD, "Load"),
    item(abi::MENU_ICON_AUTO, "Auto advance"),
    item(abi::MENU_ICON_SKIP, "Skip"),
    item(abi::MENU_ICON_BACKLOG, "Backlog"),
    item(abi::MENU_ICON_SETTINGS, "Settings"),
];
pub(crate) static MENU: abi::SessionMenuApi = abi::SessionMenuApi {
    header: abi::SessionMenuApi::HEADER,
    items: ITEMS.as_ptr(),
    count: ITEMS.len(),
};
pub(crate) fn shortcut(control: u32) -> Option<&'static str> {
    Some(match control.checked_sub(abi::CONTROL_CORE_BASE)? {
        abi::MENU_ICON_QUICK_SAVE => "F5",
        abi::MENU_ICON_QUICK_LOAD => "F9",
        abi::MENU_ICON_SAVE => "KeyS",
        abi::MENU_ICON_LOAD => "KeyL",
        abi::MENU_ICON_AUTO => "KeyA",
        abi::MENU_ICON_SKIP => "ControlLeft",
        abi::MENU_ICON_BACKLOG => "PageUp",
        abi::MENU_ICON_SETTINGS => "KeyO",
        _ => return None,
    })
}
