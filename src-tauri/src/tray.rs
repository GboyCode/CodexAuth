use crate::{
    desktop::{quit, Shell},
    engine::Engine,
    error::Result,
    windows,
};
use serde_json::{json, Value as V};
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::{
    image::Image,
    menu::{Menu, MenuItem, Submenu},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Manager,
};
const LOGO: Image<'static> = Image::new(
    include_bytes!(concat!(env!("OUT_DIR"), "/menu-bar-logo.rgba")),
    40,
    40,
);
fn quota_icon(quota: &V) -> Result<Image<'static>> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64();
    let tile = |v: &V| {
        v["usedPercent"]
            .as_f64()
            .filter(|n| {
                (0.0..=100.).contains(n)
                    && v["resetsAt"].as_f64().is_none_or(|r| r <= 0. || r > now)
            })
            .map(|n| (100. - n).round() as usize)
            .unwrap_or(101)
    };
    let (s, w) = (tile(&quota["session"]), tile(&quota["weekly"]));
    if s == 101 && w == 101 {
        return Ok(LOGO);
    }
    let atlas = Image::from_bytes(include_bytes!("../../src/ui/assets/quota-rows@2x.png"))?;
    // The quota atlas has a legacy mark in its first 40 pixels. Read only
    // the text columns and use the same Retina template for every state.
    let logo = LOGO;
    let side = logo.width() as usize;
    let width = atlas.width() as usize;
    if side != 40 || logo.height() != 40 || width < side || atlas.height() < 40 * 102 {
        return Ok(logo);
    }
    let mut rgba = Vec::with_capacity(width * side * 4);
    for (y, mark) in logo.rgba().chunks_exact(side * 4).enumerate() {
        let tile = if y < side / 2 { s } else { w };
        let start = (tile * side + y) * width * 4;
        rgba.extend_from_slice(mark);
        rgba.extend_from_slice(&atlas.rgba()[start + side * 4..start + width * 4]);
    }
    Ok(Image::new_owned(rgba, atlas.width(), logo.height()))
}
pub fn update(app: &AppHandle, a: &V) -> Result<()> {
    let shell = app.state::<Shell>();
    let accounts = a[0].as_array().ok_or("账号列表无效。")?;
    let s = &a[3];
    *shell.settings.lock().unwrap() = s.clone();
    let en = s["language"] == "en";
    let label = |cn: &str, english: &str| {
        if en {
            english.to_owned()
        } else {
            cn.to_owned()
        }
    };
    let tray = if let Some(t) = app.tray_by_id("status") {
        t
    } else {
        let icon = if cfg!(windows) {
            app.default_window_icon().ok_or("缺少应用图标")?.clone()
        } else {
            LOGO
        };
        TrayIconBuilder::with_id("status")
            .icon_templated(icon)
            .show_menu_on_left_click(false)
            .on_tray_icon_event(|tray, event| {
                if let TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } = event
                {
                    let app = tray.app_handle();
                    if let Some(w) = app
                        .get_webview_window("widget")
                        .filter(|w| w.is_visible().unwrap_or(false))
                    {
                        let _ = windows::hide(&w);
                    } else {
                        let _ = windows::show(app, "widget");
                    }
                }
            })
            .on_menu_event(|app, event| {
                let id = event.id().as_ref();
                match id {
                    "main" => {
                        let _ = windows::show(app, id);
                    }
                    "widget" => {
                        if let Some(w) = app
                            .get_webview_window("widget")
                            .filter(|w| w.is_visible().unwrap_or(false))
                        {
                            let _ = windows::hide(&w);
                        } else {
                            let _ = windows::show(app, id);
                        }
                    }
                    "quit" => quit(app),
                    "gravity-restart" => action(app, "gravity:restart", json!([])),
                    "restart" => action(app, "codex:restart", json!([])),
                    "autostart" => {
                        let enabled =
                            app.state::<Shell>().settings.lock().unwrap()["launchAtLogin"] == true;
                        action(app, "settings:update", json!([{"launchAtLogin":!enabled}]))
                    }
                    _ => {
                        if let Some(key) = id.strip_prefix("gravity-switch-") {
                            let restart = app.state::<Shell>().settings.lock().unwrap()
                                ["restartAfterSwitch"]
                                != false;
                            action(app, "gravity:auth-switch", json!([key, restart]));
                            return;
                        }
                        if let Some(key) = id.strip_prefix("gravity-") {
                            action(app, "gravity:open", json!([key]));
                            return;
                        }
                        if let Some(key) = id.strip_prefix("switch-") {
                            let restart = app.state::<Shell>().settings.lock().unwrap()
                                ["restartAfterSwitch"]
                                != false;
                            action(app, "account:switch", json!([key,{"restartCodex":restart}]))
                        }
                    }
                }
            })
            .build(app)?
    };
    if cfg!(target_os = "macos") {
        tray.set_icon_templated(Some(quota_icon(&a[1])?))?;
    }
    let mut tooltip = format!("CapySwitch\n{}", a[2].as_str().unwrap_or(""));
    for (k, name) in [
        ("session", label("会话额度", "Session")),
        ("weekly", label("周额度", "Weekly")),
    ] {
        if let Some(n) = a[1][k]["usedPercent"].as_f64() {
            tooltip.push_str(&format!("\n{name} {:.0}%", 100. - n));
        }
    }
    tray.set_tooltip(Some(tooltip))?;
    let visible = cfg!(windows)
        && app
            .get_webview_window("widget")
            .is_some_and(|w| w.is_visible().unwrap_or(false));
    let restart_after = s["restartAfterSwitch"] != false;
    let key = json!([
        accounts,
        en,
        s["launchAtLogin"],
        restart_after,
        a[2],
        visible,
        a[4]
    ]);
    if *shell.menu.lock().unwrap() == key {
        return Ok(());
    }
    let menu = Menu::new(app)?;
    let item = |id: &str, text: String| MenuItem::with_id(app, id, text, true, None::<&str>);
    menu.append(&MenuItem::with_id(
        app,
        "app-name",
        "CapySwitch",
        false,
        None::<&str>,
    )?)?;
    let current = a[2]
        .as_str()
        .map(str::to_string)
        .unwrap_or_else(|| label("未检测到登录", "Not signed in"));
    menu.append(&MenuItem::with_id(
        app,
        "current",
        format!("{}{}", label("当前：", "Current · "), current),
        false,
        None::<&str>,
    )?)?;
    menu.append(&item("main", label("打开主窗口", "Open main window"))?)?;
    if cfg!(windows) {
        menu.append(&item(
            "widget",
            if visible {
                label("隐藏浮窗", "Hide widget")
            } else {
                label("显示浮窗", "Show widget")
            },
        )?)?;
    }
    let sub = Submenu::new(
        app,
        if restart_after {
            label("切换账号并重启", "Switch account and restart")
        } else {
            label("切换账号", "Switch account")
        },
        !accounts.is_empty(),
    )?;
    for account in accounts {
        let active = account["isActive"] == true;
        let name = account["displayName"]
            .as_str()
            .unwrap_or("")
            .replace('&', "&&");
        sub.append(&MenuItem::with_id(
            app,
            format!("switch-{}", account["id"].as_str().unwrap_or("")),
            format!("{} {}", if active { "●" } else { " " }, name),
            !active,
            None::<&str>,
        )?)?;
    }
    menu.append(&sub)?;
    if let Some(rows) = a[4].as_array().filter(|v| !v.is_empty()) {
        let gravity = Submenu::new(app, "Antigravity", true)?;
        for row in rows {
            let id = row["id"].as_str().unwrap_or_default();
            let name = row["name"].as_str().unwrap_or_default().replace('&', "&&");
            if row["kind"] == "switch" {
                let active = row["isActive"] == true;
                gravity.append(&MenuItem::with_id(
                    app,
                    format!("gravity-switch-{id}"),
                    format!("{} {}", if active { "●" } else { " " }, name),
                    !active,
                    None::<&str>,
                )?)?;
            } else {
                gravity.append(&item(&format!("gravity-{id}"), name)?)?;
            }
        }
        gravity.append(&item(
            "gravity-restart",
            label("重启 Antigravity", "Restart Antigravity"),
        )?)?;
        menu.append(&gravity)?;
    }
    menu.append(&item(
        "restart",
        label("重启 Codex App", "Restart Codex App"),
    )?)?;
    menu.append(&item(
        "autostart",
        format!(
            "{} {}",
            if s["launchAtLogin"] == true {
                "●"
            } else {
                ""
            },
            label("开机自启动", "Launch at login")
        ),
    )?)?;
    menu.append(&item("quit", label("退出", "Quit"))?)?;
    tray.set_menu(Some(menu))?;
    *shell.menu.lock().unwrap() = key;
    Ok(())
}
fn action(app: &AppHandle, op: &'static str, args: V) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(e) = app.state::<Engine>().call(op, args).await {
            crate::desktop::alert(&app, &e);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_bar_keeps_the_capybara_with_full_partial_or_missing_quota() {
        let logo = quota_icon(&V::Null).unwrap();
        assert_eq!((logo.width(), logo.height()), (40, 40));
        // Ignore antialiased fringes when comparing the two visible edges.
        let visible_rows = |pixels: &[u8], stride: usize, start: usize| {
            let mut rows = pixels
                .chunks_exact(stride)
                .enumerate()
                .filter_map(|(y, row)| {
                    row[start..]
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .any(|p| p[3] >= 128)
                        .then_some(y)
                });
            (rows.next().unwrap(), rows.next_back().unwrap())
        };
        // The medium outline spans 32 visible rows and covers about 313
        // opaque pixels including antialiasing. Keep the face hollow.
        assert_eq!(visible_rows(logo.rgba(), 160, 0), (3, 34));
        let coverage: u32 = logo
            .rgba()
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| u32::from(p[3]))
            .sum();
        assert!((300..=325).contains(&(coverage / 255)));
        for y in 16..24 {
            for x in 14..22 {
                assert!(logo.rgba()[(y * 40 + x) * 4 + 3] < 16);
            }
        }
        let atlas =
            Image::from_bytes(include_bytes!("../../src/ui/assets/quota-rows@2x.png")).unwrap();
        for (quota, top, bottom) in [
            (
                json!({"session":{"usedPercent":13},"weekly":{"usedPercent":75}}),
                87,
                25,
            ),
            (json!({"weekly":{"usedPercent":0}}), 101, 100),
            (json!({"session":{"usedPercent":100}}), 0, 101),
        ] {
            let icon = quota_icon(&quota).unwrap();
            assert_eq!((icon.width(), icon.height()), (120, 40));
            assert_eq!(visible_rows(icon.rgba(), 480, 160), (2, 35));
            for (y, row) in icon.rgba().as_chunks::<480>().0.iter().enumerate() {
                assert_eq!(&row[..160], &logo.rgba()[y * 160..(y + 1) * 160]);
                let tile = if y < 20 { top } else { bottom };
                let offset = (tile * 40 + y) * 480;
                assert_eq!(&row[160..], &atlas.rgba()[offset + 160..offset + 480]);
            }
        }
    }
}
