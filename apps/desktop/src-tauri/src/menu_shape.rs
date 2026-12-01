//! Native menu shape decisions, kept apart from the Tauri builders so they can be tested.
//!
//! Tauri's default menu fills Window with predefined Minimize, Maximize and Close Window,
//! and Edit with predefined Undo and Redo. muda 0.19 does not render those on Linux (GTK):
//! it skips them, so the Window menu opened empty. Linux gets plain items Tug handles itself.

/// What a custom Window menu item does to the window it acts on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WindowAction { Minimize, ToggleMaximize, Close }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WindowItem { pub id: &'static str, pub label: &'static str, pub action: WindowAction }

const LINUX_WINDOW_ITEMS: [WindowItem; 3] = [
    WindowItem { id: "window-minimize", label: "Minimize", action: WindowAction::Minimize },
    WindowItem { id: "window-maximize", label: "Maximize or Restore", action: WindowAction::ToggleMaximize },
    WindowItem { id: "window-close", label: "Close Window", action: WindowAction::Close },
];

/// Items that replace the predefined Window items on `os` (`std::env::consts::OS`).
/// `None` keeps Tauri's predefined items, which render on macOS and Windows.
pub(crate) fn custom_window_items(os: &str) -> Option<&'static [WindowItem]> {
    (os == "linux").then_some(&LINUX_WINDOW_ITEMS[..])
}

/// The Window action a menu event id asks for, if it is one of the custom items.
pub(crate) fn window_action(id: &str) -> Option<WindowAction> {
    LINUX_WINDOW_ITEMS.iter().find(|item| item.id == id).map(|item| item.action)
}

/// Predefined Edit items, in the names muda uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EditItem { Undo, Redo, Separator, Cut, Copy, Paste, SelectAll }

/// Whether muda 0.19 draws this predefined item in a GTK menu (`is_item_supported!` in
/// muda's gtk backend). Anything else is silently left out of the menu.
pub(crate) fn renders_on_linux(item: EditItem) -> bool {
    matches!(item, EditItem::Separator | EditItem::Cut | EditItem::Copy | EditItem::Paste | EditItem::SelectAll)
}

/// The Edit menu to build on `os`, or `None` to keep Tauri's default Edit menu.
/// Linux drops Undo and Redo (not drawn there) and the separator that would then lead the menu.
pub(crate) fn edit_items(os: &str) -> Option<&'static [EditItem]> {
    const LINUX: [EditItem; 4] = [EditItem::Cut, EditItem::Copy, EditItem::Paste, EditItem::SelectAll];
    (os == "linux").then_some(&LINUX[..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linux_window_menu_has_working_items() {
        let items = custom_window_items("linux").expect("Linux builds its own Window items");
        assert_eq!(items.iter().map(|i| i.action).collect::<Vec<_>>(),
            vec![WindowAction::Minimize, WindowAction::ToggleMaximize, WindowAction::Close]);
        for item in items {
            assert!(!item.label.is_empty() && !item.label.contains('\u{2014}'));
            assert_eq!(window_action(item.id), Some(item.action));
        }
    }

    #[test]
    fn mac_and_windows_keep_the_predefined_window_menu() {
        assert!(custom_window_items("macos").is_none());
        assert!(custom_window_items("windows").is_none());
        assert_eq!(window_action("settings"), None);
        assert_eq!(window_action("guarded-quit"), None);
    }

    #[test]
    fn linux_edit_menu_has_only_items_gtk_draws_and_no_leading_separator() {
        let items = edit_items("linux").expect("Linux rebuilds Edit");
        assert!(!items.is_empty());
        assert!(items.iter().all(|i| renders_on_linux(*i)), "{items:?}");
        assert!(!items.contains(&EditItem::Undo) && !items.contains(&EditItem::Redo));
        assert_ne!(items.first(), Some(&EditItem::Separator));
        assert!(edit_items("macos").is_none() && edit_items("windows").is_none());
    }
}
