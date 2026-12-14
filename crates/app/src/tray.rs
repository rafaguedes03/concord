//! Ícone na área de notificação com "Abrir" e "Sair".

use tray_icon::{
    Icon, MouseButton, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
};

use crate::app::{AppEvent, Notifier};

const TRAY_PNG: &[u8] = include_bytes!("../assets/tray.png");

pub fn icon_rgba(png: &[u8]) -> Option<(Vec<u8>, u32, u32)> {
    let img = image::load_from_memory(png).ok()?.to_rgba8();
    let (w, h) = img.dimensions();
    Some((img.into_raw(), w, h))
}

/// Cria o ícone. Precisa viver enquanto o app estiver aberto.
pub fn create(notifier: &Notifier) -> Option<TrayIcon> {
    let (rgba, w, h) = icon_rgba(TRAY_PNG)?;
    let icon = Icon::from_rgba(rgba, w, h).ok()?;

    let open = MenuItem::new("Abrir Concord", true, None);
    let quit = MenuItem::new("Sair do Concord", true, None);
    let menu = Menu::new();
    menu.append_items(&[&open, &PredefinedMenuItem::separator(), &quit])
        .ok()?;

    let (open_id, quit_id) = (open.id().clone(), quit.id().clone());
    let n = notifier.clone();
    MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |event: MenuEvent| {
        if event.id == open_id {
            n.send(AppEvent::ShowWindow);
        } else if event.id == quit_id {
            n.send(AppEvent::Quit);
        }
    })));
    let n = notifier.clone();
    TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| match event {
        TrayIconEvent::Click {
            button: MouseButton::Left,
            ..
        }
        | TrayIconEvent::DoubleClick { .. } => n.send(AppEvent::ShowWindow),
        _ => {}
    }));

    match TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip("Concord")
        .with_icon(icon)
        .with_menu_on_left_click(false)
        .build()
    {
        Ok(tray) => Some(tray),
        Err(err) => {
            tracing::warn!("Sem ícone na bandeja: {err}");
            None
        }
    }
}
