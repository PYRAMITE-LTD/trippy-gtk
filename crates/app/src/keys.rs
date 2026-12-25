//! Keyboard shortcuts. They follow trippy, including changes in `[bindings]` of `trippy.toml`.

use gtk::gdk::{Key, ModifierType};
use std::collections::BTreeMap;

pub struct Command {
    /// The name used in the config file.
    pub name: &'static str,
    default: &'static str,
    pub description: &'static str,
}

const fn command(name: &'static str, default: &'static str, description: &'static str) -> Command {
    Command {
        name,
        default,
        description,
    }
}

pub const COMMANDS: &[Command] = &[
    command("toggle-help", "h", "Show this help"),
    command("toggle-help-alt", "?", "Show this help"),
    command("toggle-settings", "s", "Preferences"),
    command("next-hop", "down", "Select the next hop"),
    command("previous-hop", "up", "Select the previous hop"),
    command("clear-selection", "esc", "Clear the selection"),
    command("next-trace", "right", "Next trace"),
    command("previous-trace", "left", "Previous trace"),
    command("toggle-map", "m", "Show the map"),
    command("toggle-chart", "c", "Show the chart"),
    command(
        "toggle-flows",
        "f",
        "Show or hide flows (UDP with paris or dublin)",
    ),
    command("toggle-hop-details", "d", "Show or hide the hop details"),
    command("chart-zoom-in", "=", "Zoom in the chart"),
    command("chart-zoom-out", "-", "Zoom out the chart"),
    command("toggle-freeze", "ctrl+f", "Freeze or resume the display"),
    command("clear-trace-data", "ctrl+r", "Clear all trace data"),
    command("clear-dns-cache", "ctrl+k", "Clear the DNS cache"),
    command("address-mode-ip", "i", "Show IP addresses"),
    command("address-mode-host", "n", "Show host names"),
    command(
        "address-mode-both",
        "b",
        "Show both host names and IP addresses",
    ),
    command("toggle-as-info", "z", "Show or hide AS information"),
    command("expand-hosts", "]", "Show more addresses for each hop"),
    command("contract-hosts", "[", "Show fewer addresses for each hop"),
    command(
        "expand-hosts-max",
        "}",
        "Show the most addresses for each hop",
    ),
    command("contract-hosts-min", "{", "Show one address for each hop"),
    command("expand-privacy", "p", "Hide one more hop for privacy"),
    command("contract-privacy", "o", "Hide one hop less"),
    command("quit", "q", "Quit"),
];

/// The key for a command as spelled in the config file.
pub fn binding<'a>(command: &'a Command, custom: &'a BTreeMap<String, String>) -> &'a str {
    custom
        .get(command.name)
        .map_or(command.default, String::as_str)
}

/// Find the command for a pressed key.
pub fn find(
    key: Key,
    modifiers: ModifierType,
    custom: &BTreeMap<String, String>,
) -> Option<&'static str> {
    COMMANDS
        .iter()
        .find(|command| matches(binding(command, custom), key, modifiers))
        .map(|command| command.name)
}

fn matches(binding: &str, key: Key, modifiers: ModifierType) -> bool {
    let mut expected = ModifierType::empty();
    let mut name = binding;
    // The key itself may be a plus sign.
    while let Some((modifier, rest)) = name.split_once('+').filter(|(_, rest)| !rest.is_empty()) {
        expected |= match modifier.to_ascii_lowercase().as_str() {
            "ctrl" => ModifierType::CONTROL_MASK,
            "shift" => ModifierType::SHIFT_MASK,
            "alt" => ModifierType::ALT_MASK,
            "super" => ModifierType::SUPER_MASK,
            "hyper" => ModifierType::HYPER_MASK,
            "meta" => ModifierType::META_MASK,
            _ => return false,
        };
        name = rest;
    }
    let mut relevant = ModifierType::CONTROL_MASK
        | ModifierType::ALT_MASK
        | ModifierType::SUPER_MASK
        | ModifierType::HYPER_MASK
        | ModifierType::META_MASK;
    let mut chars = name.chars();
    let same_key = if let (Some(char), None) = (chars.next(), chars.next()) {
        // Shift matters for letters only, as it is needed to type some of the symbols.
        if char.is_alphabetic() {
            relevant |= ModifierType::SHIFT_MASK;
            key.to_lower().to_unicode() == char.to_lowercase().next()
        } else {
            key.to_unicode() == Some(char)
        }
    } else {
        relevant |= ModifierType::SHIFT_MASK;
        let expected = match name.to_ascii_lowercase().as_str() {
            "esc" => "Escape".to_string(),
            "enter" => "Return".to_string(),
            "pageup" => "Page_Up".to_string(),
            "pagedown" => "Page_Down".to_string(),
            "backspace" => "BackSpace".to_string(),
            // Such as `Down` and `F5`.
            other => other[..1].to_uppercase() + &other[1..],
        };
        key.name().is_some_and(|name| name == expected)
    };
    same_key && modifiers & relevant == expected & relevant
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: ModifierType = ModifierType::empty();
    const CTRL: ModifierType = ModifierType::CONTROL_MASK;
    const SHIFT: ModifierType = ModifierType::SHIFT_MASK;

    #[test]
    fn default_bindings() {
        let find = |key, modifiers| find(key, modifiers, &BTreeMap::new());
        assert_eq!(find(Key::f, NONE), Some("toggle-flows"));
        assert_eq!(find(Key::f, CTRL), Some("toggle-freeze"));
        assert_eq!(find(Key::Down, NONE), Some("next-hop"));
        assert_eq!(find(Key::Escape, NONE), Some("clear-selection"));
        assert_eq!(find(Key::braceright, SHIFT), Some("expand-hosts-max"));
        assert_eq!(find(Key::question, SHIFT), Some("toggle-help-alt"));
        assert_eq!(find(Key::Q, SHIFT), None);
        assert_eq!(find(Key::q, NONE), Some("quit"));
    }

    #[test]
    fn custom_bindings() {
        let custom = BTreeMap::from([("quit".to_string(), "ctrl+shift+x".to_string())]);
        assert_eq!(find(Key::q, NONE, &custom), None);
        assert_eq!(find(Key::X, CTRL | SHIFT, &custom), Some("quit"));
    }
}
