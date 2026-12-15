use crate::{desktop::Shell, engine::Engine, error::Result};
use serde_json::{json, Value as V};
use std::sync::atomic::{AtomicU64, Ordering};
use tauri::{
    AppHandle, LogicalSize, Manager, PhysicalPosition, PhysicalSize, WebviewUrl,
    WebviewWindow as Window, WebviewWindowBuilder as Builder, WindowEvent,
};
// Fixed menu-bar width on macOS, default and minimum width on Windows.
const WIDGET_WIDTH: f64 = 288.0;

pub fn emit(w: &Window, event: &str, value: &V) -> Result<()> {
    // Data is passed as JSON, never executable input or a template literal.
    w.eval(format!("window.__codexEvent?.({},{})", json!(event), value))?;
    Ok(())
}
pub fn build(app: &AppHandle, label: &str, page: &str) -> Result<Window> {
    let shell = app.state::<Shell>();
    let mut preferences = json!({});
    if matches!(label, "main" | "widget") {
        if let Some(legacy) = shell.preferences.get() {
            preferences = legacy.clone();
        }
        let settings = shell.settings.lock().unwrap();
        if settings["lastProvider"] == "gravity" {
            preferences["__initialProvider"] = json!("gravity");
        }
    }
    if cfg!(windows) {
        let settings = shell.settings.lock().unwrap();
        if let Some(lang @ ("en" | "zh-CN")) = settings["language"].as_str() {
            preferences["codexauth.language"] = json!(lang);
        }
    }
    if label == "main" {
        if shell.pending_settings.swap(false, Ordering::SeqCst) {
            preferences["__openSettings"] = json!(true);
        }
        if let Some(provider) = shell.pending_provider.lock().unwrap().take() {
            preferences["__initialProvider"] = json!(provider);
        }
    }
    let init = include_str!("bridge.js")
        .replace(
            "__PLATFORM__",
            if cfg!(windows) { "win32" } else { "darwin" },
        )
        .replace("__PREFERENCES__", &preferences.to_string())
        .replace("__CHANNELS__", include_str!("channels.json"));
    let expected = format!("/{page}");
    let mut b = Builder::new(app, label, WebviewUrl::App(page.into()))
        .title("CapySwitch")
        .visible(false)
        .initialization_script(init)
        .disable_drag_drop_handler()
        .on_new_window(|_, _| tauri::webview::NewWindowResponse::Deny)
        .on_navigation(move |u| {
            matches!(
                (u.scheme(), u.host_str()),
                ("tauri", Some("localhost")) | ("http" | "https", Some("tauri.localhost"))
            ) && (u.path() == expected || expected == "/index.html" && u.path() == "/")
        });
    if shell.smoke {
        b = b.initialization_script(include_str!("smoke.js"));
    }
    if label == "main" {
        b = b
            .decorations(!cfg!(windows))
            .inner_size(1040., 720.)
            .min_inner_size(860., 620.)
            .center();
        #[cfg(target_os = "macos")]
        {
            // Let the native title bar show the panel's --paper color without
            // extending web content under the traffic lights.
            b = b
                .title_bar_style(tauri::TitleBarStyle::Transparent)
                .background_color(tauri::window::Color(245, 245, 245, 255))
                .theme(Some(tauri::Theme::Light));
        }
    } else {
        b = b
            .decorations(false)
            .maximizable(false)
            .always_on_top(true)
            .transparent(true)
            .skip_taskbar(true)
            .shadow(false)
            .resizable(false);
        b = match label {
            "widget" if cfg!(windows) => b
                .inner_size(WIDGET_WIDTH, 425.)
                .min_inner_size(WIDGET_WIDTH, 425.)
                .max_inner_size(620., 4096.)
                .resizable(true)
                .always_on_top(false),
            "widget" => b
                .inner_size(WIDGET_WIDTH, 480.)
                .visible_on_all_workspaces(true),
            "countdown" => b.inner_size(320., 112.).center(),
            _ => b.inner_size(420., 220.).center(),
        };
    }
    let w = b.build()?;
    let view = w.clone();
    let movement = std::sync::Arc::new(AtomicU64::new(0));
    w.on_window_event(move |event| {
        let app = view.app_handle();
        let shell = app.state::<Shell>();
        match event {
            WindowEvent::CloseRequested { api, .. }
                if matches!(view.label(), "main" | "widget") =>
            {
                api.prevent_close();
                let _ = hide(&view);
            }
            WindowEvent::Focused(false)
                if cfg!(target_os = "macos") && view.label() == "widget" =>
            {
                let _ = hide(&view);
            }
            WindowEvent::Destroyed if view.label() == "countdown" => {
                app.state::<Engine>().send("countdownClosed", json!([]))
            }
            WindowEvent::Destroyed if view.label().starts_with("message-") => {
                shell.finish(view.label(), None)
            }
            WindowEvent::Resized(_)
                if cfg!(windows)
                    && view.label() == "widget"
                    && view.is_maximized().unwrap_or(false) =>
            {
                let _ = view.unmaximize();
            }
            WindowEvent::Moved(_) | WindowEvent::Resized(_)
                if view.label() == "countdown" || view.label() == "widget" && cfg!(windows) =>
            {
                let old = movement.fetch_add(1, Ordering::Relaxed) + 1;
                let token = movement.clone();
                let w = view.clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                    if token.load(Ordering::Relaxed) == old {
                        let _ = remember(&w);
                    }
                });
            }
            _ => {}
        }
    });
    Ok(w)
}
pub fn show(app: &AppHandle, label: &str) -> Result<Window> {
    let w = if let Some(w) = app.get_webview_window(label) {
        w
    } else {
        let page = match label {
            "main" => "index.html",
            "widget" => "widget.html",
            _ => return Err("窗口不存在。".into()),
        };
        let w = build(app, label, page)?;
        if label == "widget" && cfg!(windows) {
            restore(&w, "widgetBounds")?
        }
        w
    };
    if label == "widget" && cfg!(target_os = "macos") {
        anchor(&w)?
    }
    if w.is_minimized()? {
        w.unminimize()?
    }
    w.show()?;
    w.set_focus()?;
    if label == "widget" {
        if cfg!(windows) {
            app.state::<Engine>().send("refreshMenu", json!([]));
        }
        emit(&w, "mac-panel:visibility", &json!({"visible":true}))?
    }
    Ok(w)
}
pub fn hide(w: &Window) -> Result<()> {
    if w.label() == "widget" {
        emit(w, "mac-panel:visibility", &json!({"visible":false}))?
    }
    w.hide()?;
    if cfg!(windows) && w.label() == "widget" {
        w.state::<Engine>().send("refreshMenu", json!([]));
    }
    Ok(())
}
fn work(w: &Window) -> Result<(i32, i32, i32, i32)> {
    let m = w
        .current_monitor()?
        .or(w.primary_monitor()?)
        .ok_or("未检测到显示器。")?;
    let r = m.work_area();
    Ok((
        r.position.x,
        r.position.y,
        r.size.width as i32,
        r.size.height as i32,
    ))
}
pub fn restore(w: &Window, key: &str) -> Result<()> {
    let shell = w.state::<Shell>();
    let b = shell.settings.lock().unwrap()[key].clone();
    let s = w.scale_factor()?;
    let (x, y, width, height) = work(w)?;
    let (mut wide, mut high) = (w.outer_size()?.width as i32, w.outer_size()?.height as i32);
    if key == "widgetBounds" {
        wide = ((b["width"].as_f64().unwrap_or(WIDGET_WIDTH) * s) as i32)
            .clamp((WIDGET_WIDTH * s) as i32, (620. * s) as i32)
            .min(width);
        high = ((b["height"].as_f64().unwrap_or(425.) * s) as i32)
            .max((425. * s) as i32)
            .min(height);
        w.set_size(PhysicalSize::new(wide as u32, high as u32))?;
    }
    let left = b["x"]
        .as_f64()
        .map(|n| (n * s) as i32)
        .unwrap_or(x + width - wide - 24);
    let top = b["y"]
        .as_f64()
        .map(|n| (n * s) as i32)
        .unwrap_or(y + height - high - 24);
    w.set_position(PhysicalPosition::new(
        left.clamp(x, x + (width - wide).max(0)),
        top.clamp(y, y + (height - high).max(0)),
    ))?;
    Ok(())
}
fn anchor(w: &Window) -> Result<()> {
    let Some(tray) = w.app_handle().tray_by_id("status") else {
        return Ok(());
    };
    let Some(rect) = tray.rect()? else {
        return Ok(());
    };
    let s = w.scale_factor()?;
    let pos = rect.position.to_physical::<i32>(s);
    let size = rect.size.to_physical::<i32>(s);
    let monitor = w
        .monitor_from_point(pos.x as f64, pos.y as f64)?
        .or(w.primary_monitor()?)
        .ok_or("未检测到显示器。")?;
    let r = monitor.work_area();
    let wide = w.outer_size()?.width as i32;
    let left = (pos.x + size.width / 2 - wide / 2).clamp(
        r.position.x,
        r.position.x + (r.size.width as i32 - wide).max(0),
    );
    let top = (pos.y + size.height + 4).max(r.position.y);
    w.set_position(PhysicalPosition::new(left, top))?;
    Ok(())
}
fn edge(w: &Window) -> Result<Option<i32>> {
    let (x, _, width, _) = work(w)?;
    let p = w.outer_position()?.x;
    let wide = w.outer_size()?.width as i32;
    let gap = (12. * w.scale_factor()?) as i32;
    Ok(if (p - x).abs() <= gap {
        Some(x - wide + gap)
    } else if (x + width - wide - p).abs() <= gap {
        Some(x + width - gap)
    } else {
        None
    })
}
fn remember(w: &Window) -> Result<()> {
    let shell = w.state::<Shell>();
    if w.label() == "widget"
        && (shell.collapsed.lock().unwrap().is_some() || w.is_maximized().unwrap_or(false))
    {
        return Ok(());
    }
    let s = w.scale_factor()?;
    let pos = w.outer_position()?.to_logical::<i32>(s);
    let size = w.outer_size()?.to_logical::<u32>(s);
    let patch = if w.label() == "widget" {
        emit(
            w,
            "widget:dock-hint",
            &json!({"available":edge(w)?.is_some()&&!shell.pinned.load(Ordering::Relaxed)}),
        )?;
        json!({"widgetBounds":{"x":pos.x,"y":pos.y,"width":size.width,"height":size.height}})
    } else {
        json!({"recoveryCountdownPosition":{"x":pos.x,"y":pos.y}})
    };
    w.state::<Engine>().send("bounds", json!([patch]));
    Ok(())
}
pub fn widget(w: &Window, op: &str, a: &V) -> Result<V> {
    let shell = w.state::<Shell>();
    let pinned = shell.pinned.load(Ordering::Relaxed);
    match op {
        "window:get-widget-topmost" => return Ok(json!({"ok":true,"pinned":pinned})),
        "window:set-widget-topmost" if cfg!(windows) => {
            let pin = a[0] == true;
            w.set_always_on_top(pin)?;
            w.set_resizable(!pin)?;
            if pin {
                shell.resize.lock().unwrap().take();
                shell.redock.store(false, Ordering::Relaxed);
            }
            shell.pinned.store(pin, Ordering::Relaxed);
            return Ok(json!({"ok":true,"pinned":pin}));
        }
        "window:fit-mac-panel" if cfg!(target_os = "macos") => {
            let h = a[0].as_f64().ok_or("尺寸无效")?.clamp(
                180.,
                (work(w)?.3 as f64 / w.scale_factor()? - 16.).max(180.),
            );
            w.set_size(LogicalSize::new(WIDGET_WIDTH, h))?;
            anchor(w)?;
        }
        "window:resize-widget-start" if cfg!(windows) && !pinned => {
            let c = w.cursor_position()?;
            let p = w.outer_position()?;
            let size = w.outer_size()?;
            shell.resize.lock().unwrap().replace((
                a[0].as_str().unwrap_or("").to_owned(),
                c,
                p,
                size,
            ));
        }
        "window:resize-widget-update" if cfg!(windows) && !pinned => {
            let start = shell.resize.lock().unwrap().clone();
            if let Some((dir, c, p, size)) = start {
                let s = w.scale_factor()?;
                let now = w.cursor_position()?;
                let (dx, dy) = ((now.x - c.x) as i32, (now.y - c.y) as i32);
                let (wide, high) = (size.width as i32, size.height as i32);
                let width = (wide
                    + if dir.contains('w') {
                        -dx
                    } else if dir.contains('e') {
                        dx
                    } else {
                        0
                    })
                .clamp((WIDGET_WIDTH * s) as i32, (620. * s) as i32);
                let height = (high
                    + if dir.contains('n') {
                        -dy
                    } else if dir.contains('s') {
                        dy
                    } else {
                        0
                    })
                .max((425. * s) as i32)
                .min(work(w)?.3);
                let x = p.x + if dir.contains('w') { wide - width } else { 0 };
                let y = p.y + if dir.contains('n') { high - height } else { 0 };
                w.set_position(PhysicalPosition::new(x, y))?;
                w.set_size(PhysicalSize::new(width as u32, height as u32))?;
            }
        }
        "window:resize-widget-end" if cfg!(windows) => {
            shell.resize.lock().unwrap().take();
            remember(w)?;
        }
        "window:collapse-widget-dock" if !pinned => {
            let Some(x) = edge(w)? else {
                return Ok(json!({"ok":false}));
            };
            let p = w.outer_position()?;
            shell.collapsed.lock().unwrap().replace(p);
            w.set_position(PhysicalPosition::new(x, p.y))?;
        }
        "window:widget-pointer-enter" => {
            let previous = shell.collapsed.lock().unwrap().take();
            if let Some(p) = previous {
                w.set_position(p)?;
                shell.redock.store(true, Ordering::Relaxed);
            }
        }
        "window:widget-pointer-leave" => {
            if shell.redock.swap(false, Ordering::Relaxed) && !pinned {
                return widget(w, "window:collapse-widget-dock", a);
            }
        }
        _ => return Ok(json!({"ok":false})),
    }
    Ok(json!({"ok":true}))
}
