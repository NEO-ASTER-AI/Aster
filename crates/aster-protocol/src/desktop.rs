//! The opt-in screen channel never writes pixels or input into the event log.
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum ScreenRequest {
    Status,
    Frame {
        max_width: u16,
        quality: u8,
    },
    Click {
        x: u16,
        y: u16,
        button: u8,
        width: u16,
        height: u16,
    },
    Wheel {
        x: u16,
        y: u16,
        delta: i16,
        width: u16,
        height: u16,
    },
    Drag {
        x: u16,
        y: u16,
        to_x: u16,
        to_y: u16,
        button: u8,
        width: u16,
        height: u16,
    },
    Shortcut {
        modifiers: Vec<ScreenModifier>,
        key: ScreenKey,
    },
    Key {
        key: ScreenKey,
    },
    Text {
        text: String,
    },
}

#[derive(Clone, Copy, Serialize, Deserialize, Debug)]
#[serde(rename_all = "snake_case")]
pub enum ScreenKey {
    Enter,
    Escape,
    Tab,
    Backspace,
    Delete,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    Space,
    Character(char),
}

#[derive(Clone, Copy, Serialize, Deserialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ScreenModifier {
    Control,
    Shift,
    Alt,
    Super,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ScreenReply {
    Status {
        enabled: bool,
        control: bool,
        platform: String,
    },
    Frame {
        width: u16,
        height: u16,
        jpeg: String,
    },
    Ok,
}
