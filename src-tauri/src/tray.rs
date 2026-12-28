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
    menu::{CheckMenuItem, IconMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Manager,
};
const LOGO: Image<'static> = Image::new(
    include_bytes!(concat!(env!("OUT_DIR"), "/menu-bar-logo.rgba")),
    40,
    40,
);
fn remaining(v: &V, now: f64) -> Option<usize> {
    v["usedPercent"]
        .as_f64()
        .filter(|n| {
            (0.0..=100.).contains(n) && v["resetsAt"].as_f64().is_none_or(|r| r <= 0. || r > now)
        })
        .map(|n| (100. - n).round() as usize)
}

fn quota_values(quota: &V) -> [Option<usize>; 2] {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64();
    ["session", "weekly"].map(|k| remaining(&quota[k], now))
}

fn quota_icon(values: [Option<usize>; 2]) -> Result<Image<'static>> {
    let [s, w] = values.map(|v| v.unwrap_or(101));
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
macro_rules! symbol {
    ($name:literal) => {{
        const SIDE: u32 = if cfg!(target_os = "macos") { 36 } else { 16 };
        Image::new(
            include_bytes!(concat!(env!("OUT_DIR"), "/menu-", $name, ".rgba")),
            SIDE,
            SIDE,
        )
    }};
}

fn show_settings(app: &AppHandle) -> Result<()> {
    let pending = &app.state::<Shell>().pending_settings;
    pending.store(true, std::sync::atomic::Ordering::SeqCst);
    let main = windows::show(app, "main")?;
    // Newly created windows consume the pending flag in their initialization
    // script. Existing ones receive the same request via the event bridge.
    if pending.swap(false, std::sync::atomic::Ordering::SeqCst) {
        windows::emit(&main, "state:changed", &json!({"scope":"open-settings"}))?;
    }
    Ok(())
}

fn quota_summary(values: [Option<usize>; 2], issue: &V, en: bool) -> String {
    let label = |cn, english| if en { english } else { cn };
    let status = match issue.as_str() {
        Some("reauth") => label("需重新登录", "Sign in again"),
        Some("access") => label("请检查授权", "Check access"),
        Some("unsaved") => label("请先保存账号", "Save this account first"),
        Some(_) => label("缓存", "Cached"),
        _ => "",
    };
    if values == [None, None] {
        return if status.is_empty() {
            label("暂无额度数据", "No quota data")
        } else {
            status
        }
        .into();
    }
    let [five, week] = values.map(|v| v.map_or_else(|| "--".into(), |n| format!("{n}%")));
    let suffix = if status.is_empty() {
        String::new()
    } else {
        format!(" · {status}")
    };
    format!(
        "{} 5h {five}  ·  7d {week}{suffix}",
        label("剩余", "Remaining")
    )
}

fn short_name(name: &str) -> String {
    let clean: String = name.chars().filter(|c| !c.is_control()).take(42).collect();
    if name.chars().count() > 42 {
        format!("{clean}…")
    } else {
        clean
    }
}

#[cfg(target_os = "macos")]
fn prefer_menu_images(menu: &impl tauri::menu::ContextMenu) {
    use objc2::{msg_send, runtime::NSObjectProtocol, sel, MainThreadMarker};
    use objc2_app_kit::NSMenu;

    fn visit(menu: &NSMenu) {
        for item in menu.itemArray().iter() {
            if item.image().is_some() && item.respondsToSelector(sel!(setPreferredImageVisibility:))
            {
                // macOS 27 hides menu images by default. objc2-app-kit 0.3
                // predates NSMenuItemImageVisibilityVisible (NSInteger = 1).
                // SAFETY: the selector was checked on this NSMenuItem.
                unsafe {
                    let _: () = msg_send![&*item, setPreferredImageVisibility: 1_isize];
                }
            }
            if let Some(submenu) = item.submenu() {
                visit(&submenu);
            }
        }
    }

    let Some(_main) = MainThreadMarker::new() else {
        return;
    };
    // SAFETY: the macOS context menu owns its NSMenu for this entire
    // main-thread call. No pointers escape or outlive the borrowed menu.
    let ptr = menu.inner_context().ns_menu().cast::<NSMenu>();
    if let Some(native) = unsafe { ptr.as_ref() } {
        visit(native);
    }
}

pub fn update(app: &AppHandle, a: &V) -> Result<()> {
    let shell = app.state::<Shell>();
    let accounts = a["accounts"].as_array().ok_or("账号列表无效。")?;
    let s = &a["settings"];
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
                    "settings" => {
                        if let Err(e) = show_settings(app) {
                            crate::desktop::alert(app, &e.message);
                        }
                    }
                    "updates" => action(app, "updates:check", json!([])),
                    "quota-follow" | "quota-gravity" | "quota-codex" => {
                        let mode = id.trim_start_matches("quota-");
                        action(app, "settings:update", json!([{"trayQuotaMode": mode}]));
                    }
                    "panel-gravity" | "panel-codex" => {
                        let provider = id.trim_start_matches("panel-").to_owned();
                        let app = app.clone();
                        tauri::async_runtime::spawn(async move {
                            match app
                                .state::<Engine>()
                                .call("provider:select", json!([provider]))
                                .await
                            {
                                Ok(_) => {
                                    let _ = windows::show(&app, "main");
                                }
                                Err(e) => crate::desktop::alert(&app, &e),
                            }
                        });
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
    let status = &a["status"];
    let provider = if a["provider"] == "gravity" {
        "Antigravity"
    } else {
        "Codex"
    };
    let current = status["name"]
        .as_str()
        .filter(|v| !v.is_empty())
        .map(short_name)
        .unwrap_or_else(|| label("未检测到登录", "Not signed in"));
    let values = quota_values(&status["quota"]);
    let summary = quota_summary(values, &status["issue"], en);
    if cfg!(target_os = "macos") {
        tray.set_icon_templated(Some(quota_icon(values)?))?;
    }
    tray.set_tooltip(Some(format!(
        "CapySwitch · {provider}\n{current}\n{summary}"
    )))?;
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
        provider,
        current,
        summary,
        visible,
        a["gravity"],
        s["trayQuotaMode"]
    ]);
    if *shell.menu.lock().unwrap() == key {
        return Ok(());
    }

    let menu = Menu::new(app)?;
    let separator = || PredefinedMenuItem::separator(app);
    let item = |id: &str, text: String, icon: Image<'static>| -> Result<_> {
        let it = IconMenuItem::with_id(app, id, text, true, None, None::<&str>)?;
        it.set_icon_templated(Some(icon))?;
        Ok(it)
    };
    menu.append(&item(
        "main",
        label("打开 CapySwitch", "Open CapySwitch"),
        symbol!("window"),
    )?)?;
    if cfg!(windows) {
        menu.append(&item(
            "widget",
            if visible {
                label("隐藏浮窗", "Hide widget")
            } else {
                label("显示浮窗", "Show widget")
            },
            symbol!("widget"),
        )?)?;
    }
    menu.append(&item(
        "settings",
        label("设置…", "Settings…"),
        symbol!("settings"),
    )?)?;
    menu.append(&separator()?)?;

    // Use the same hierarchy for both providers. Restart and switch actions
    // always belong to the named submenu, regardless of the displayed quota.
    for gravity in [false, true] {
        let (name, icon, rows, prefix, open, restart) = if gravity {
            (
                "Antigravity",
                symbol!("gravity"),
                a["gravity"].as_array().map_or(&[][..], Vec::as_slice),
                "gravity-switch-",
                "panel-gravity",
                "gravity-restart",
            )
        } else {
            (
                "Codex",
                symbol!("codex"),
                accounts.as_slice(),
                "switch-",
                "panel-codex",
                "restart",
            )
        };
        let sub = Submenu::new(app, name, true)?;
        sub.set_icon_templated(Some(icon))?;
        sub.append(&item(
            open,
            label("管理账号…", "Manage accounts…"),
            symbol!("window"),
        )?)?;
        if !rows.is_empty() {
            sub.append(&separator()?)?;
            if rows.iter().any(|row| row["kind"] != "open") {
                let hint = if restart_after {
                    label("切换账号并重启", "Switch and restart")
                } else {
                    label("切换账号", "Switch account")
                };
                sub.append(&MenuItem::with_id(
                    app,
                    format!("hint-{name}"),
                    hint,
                    false,
                    None::<&str>,
                )?)?;
            }
            for row in rows {
                let id = row["id"].as_str().unwrap_or_default();
                if row["kind"] == "open" {
                    sub.append(&item(
                        "gravity-primary",
                        label("打开 Antigravity", "Open Antigravity"),
                        symbol!("window"),
                    )?)?;
                    continue;
                }
                let active = row["isActive"] == true;
                let title = row[if gravity { "name" } else { "displayName" }]
                    .as_str()
                    .unwrap_or(name);
                sub.append(&CheckMenuItem::with_id(
                    app,
                    format!("{prefix}{id}"),
                    short_name(title).replace('&', "&&"),
                    !active,
                    active,
                    None::<&str>,
                )?)?;
            }
        }
        sub.append(&separator()?)?;
        sub.append(&item(
            restart,
            format!("{} {name}", label("重启", "Restart")),
            symbol!("restart"),
        )?)?;
        menu.append(&sub)?;
    }

    let quota = Submenu::new(
        app,
        format!("{} · {provider}", label("额度显示", "Quota")),
        true,
    )?;
    quota.set_icon_templated(Some(symbol!("quota")))?;
    quota.append(&MenuItem::with_id(
        app,
        "current",
        current.replace('&', "&&"),
        false,
        None::<&str>,
    )?)?;
    quota.append(&MenuItem::with_id(
        app,
        "remaining",
        summary,
        false,
        None::<&str>,
    )?)?;
    quota.append(&separator()?)?;
    for (mode, title) in [
        ("follow", label("跟随面板", "Follow panel")),
        ("codex", label("固定 Codex", "Always Codex")),
        ("gravity", label("固定 Antigravity", "Always Antigravity")),
    ] {
        let selected = s["trayQuotaMode"] == mode;
        quota.append(&CheckMenuItem::with_id(
            app,
            format!("quota-{mode}"),
            title,
            !selected,
            selected,
            None::<&str>,
        )?)?;
    }
    menu.append(&quota)?;
    menu.append(&separator()?)?;
    let startup = if s["launchAtLogin"] == true {
        label("关闭登录时启动", "Disable launch at login")
    } else {
        label("开启登录时启动", "Enable launch at login")
    };
    menu.append(&item("autostart", startup, symbol!("startup"))?)?;
    menu.append(&item(
        "updates",
        label("检查更新…", "Check for updates…"),
        symbol!("update"),
    )?)?;
    menu.append(&separator()?)?;
    menu.append(&item(
        "quit",
        label("退出 CapySwitch", "Quit CapySwitch"),
        symbol!("exit"),
    )?)?;
    #[cfg(target_os = "macos")]
    {
        // Apply after all submenus have been attached, on AppKit’s main thread.
        let menu = menu.clone();
        tray.with_inner_tray_icon(move |_| prefer_menu_images(&menu))?;
    }
    tray.set_menu(Some(menu))?;
    *shell.menu.lock().unwrap() = key;
    Ok(())
}
fn action(app: &AppHandle, op: &'static str, args: V) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(e) = app.state::<Engine>().call(op, args).await {
            // Native check items toggle before the action completes. Restore
            // the persisted state if switching or saving failed.
            *app.state::<Shell>().menu.lock().unwrap() = V::Null;
            app.state::<Engine>().send("refreshMenu", json!([]));
            crate::desktop::alert(&app, &e);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_symbols_have_visible_distinct_unclipped_shapes() {
        let mut shapes = std::collections::HashSet::new();
        for icon in [
            symbol!("window"),
            symbol!("settings"),
            symbol!("widget"),
            symbol!("codex"),
            symbol!("gravity"),
            symbol!("quota"),
            symbol!("restart"),
            symbol!("startup"),
            symbol!("update"),
            symbol!("exit"),
        ] {
            let side = icon.width() as usize;
            let alpha: Vec<_> = icon
                .rgba()
                .as_chunks::<4>()
                .0
                .iter()
                .map(|p| p[3])
                .collect();
            assert_eq!(alpha.len(), side * side);
            assert!(alpha.iter().filter(|&&a| a >= 128).count() > side * side / 10);
            for (i, &a) in alpha.iter().enumerate() {
                if i < side || i >= side * (side - 1) || i % side == 0 || i % side == side - 1 {
                    assert!(a < 128, "clipped menu symbol");
                }
            }
            assert!(shapes.insert(alpha), "duplicate menu symbol");
        }
    }

    #[test]
    fn both_quota_rows_have_distinct_visible_values_and_a_placeholder() {
        let atlas =
            Image::from_bytes(include_bytes!("../../src/ui/assets/quota-rows@2x.png")).unwrap();
        assert_eq!((atlas.width(), atlas.height()), (120, 40 * 102));
        let rows = atlas.rgba().as_chunks::<480>().0;
        for half in [0, 1] {
            let mut values = std::collections::HashSet::new();
            for (tile, frame) in rows.as_chunks::<40>().0.iter().enumerate() {
                // Only compare the percentage field. Template images use alpha alone.
                let mask: Vec<_> = frame
                    .iter()
                    .skip(half * 20)
                    .take(20)
                    .flat_map(|row| row.as_chunks::<4>().0[68..].iter().map(|p| p[3] >= 128))
                    .collect();
                assert!(mask.contains(&true), "empty quota field {half}/{tile}");
                assert!(values.insert(mask), "duplicate quota field {half}/{tile}");
            }
        }
    }

    #[test]
    fn tooltip_and_icon_use_only_unexpired_quota_windows() {
        let quota = json!({"session":{"usedPercent":0,"resetsAt":4102444800_i64},"weekly":{"usedPercent":16.2}});
        let values = quota_values(&quota);
        assert_eq!(values, [Some(100), Some(84)]);
        assert_eq!(
            quota_summary(values, &V::Null, false),
            "剩余 5h 100%  ·  7d 84%"
        );
        assert_eq!(remaining(&quota["session"], 4102444800.), None);
        let expired =
            json!({"session":{"usedPercent":1,"resetsAt":1},"weekly":{"usedPercent":100}});
        assert_eq!(quota_values(&expired), [None, Some(0)]);
        assert_eq!(
            quota_summary(quota_values(&expired), &json!("stale"), true),
            "Remaining 5h --  ·  7d 0% · Cached"
        );
        assert_eq!(
            quota_values(&json!({"session":{"usedPercent":-1},"weekly":{"usedPercent":102}})),
            [None, None]
        );
        assert_eq!(
            quota_summary([None, None], &json!("reauth"), false),
            "需重新登录"
        );
    }

    #[test]
    fn menu_bar_keeps_the_capybara_with_full_partial_or_missing_quota() {
        let logo = quota_icon([None, None]).unwrap();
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
            let icon = quota_icon(quota_values(&quota)).unwrap();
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
