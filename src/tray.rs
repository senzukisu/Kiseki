//! Notification area icon. Lives on the engine thread, which already runs a
//! message loop, so the tray keeps working while the main window is hidden.

use std::sync::Arc;

use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::config::Lang;
use crate::i18n::tr;
use crate::{engine, icon};

const ID_SHOW: &str = "show";
const ID_TOGGLE: &str = "toggle";
const ID_QUIT: &str = "quit";

pub struct Tray {
    icon: TrayIcon,
    show: MenuItem,
    toggle: MenuItem,
    quit: MenuItem,
}

fn make_icon(enabled: bool) -> Icon {
    let color = if enabled { icon::ACCENT } else { icon::IDLE };
    Icon::from_rgba(icon::render(32, color), 32, 32).expect("icon size is valid")
}

fn show_main_window() {
    engine::get().request_show();
}

impl Tray {
    pub fn new(enabled: bool) -> tray_icon::Result<Self> {
        let show = MenuItem::with_id(ID_SHOW, "Show", true, None);
        let toggle = MenuItem::with_id(ID_TOGGLE, "Disable", true, None);
        let quit = MenuItem::with_id(ID_QUIT, "Quit", true, None);
        let menu = Menu::new();
        let _ = menu.append_items(&[&show, &toggle, &PredefinedMenuItem::separator(), &quit]);

        let icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_tooltip("Kiseki")
            .with_icon(make_icon(enabled))
            .build()?;

        MenuEvent::set_event_handler(Some(Arc::new(|e: MenuEvent| match e.id.0.as_str() {
            ID_SHOW => show_main_window(),
            ID_TOGGLE => engine::get().toggle(),
            ID_QUIT => crate::quit(),
            _ => {}
        })));
        TrayIconEvent::set_event_handler(Some(|e: TrayIconEvent| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = e
            {
                show_main_window();
            }
        }));

        Ok(Self {
            icon,
            show,
            toggle,
            quit,
        })
    }

    pub fn set_enabled(&self, enabled: bool, lang: Lang) {
        let t = tr(lang);
        let _ = self.icon.set_icon(Some(make_icon(enabled)));
        let state = if enabled { t.state_on } else { t.state_off };
        let _ = self.icon.set_tooltip(Some(format!("Kiseki — {state}")));
        self.show.set_text(t.tray_show);
        self.toggle.set_text(if enabled {
            t.tray_disable
        } else {
            t.tray_enable
        });
        self.quit.set_text(t.tray_quit);
    }
}
