#![cfg(windows)]

// No live accounts or outbound connections. A child process sees a temporary
// HKCU tree with a loopback proxy, never the user's actual Internet Settings.
use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    process::Command,
    time::{Duration, Instant},
};
use windows_sys::Win32::System::Registry::{RegOverridePredefKey, HKEY_CURRENT_USER};
use winreg::RegKey;

#[test]
fn https_uses_manual_windows_proxy_without_environment_variables() {
    const CHILD: &str = "CAPYSWITCH_TEST_PROXY_ROOT";
    let user = RegKey::predef(HKEY_CURRENT_USER);
    if let Ok(path) = std::env::var(CHILD) {
        let root = user.open_subkey(path).unwrap();
        // SAFETY: only this dedicated test process is affected. The key stays
        // open for the entire request and the process exits after this test.
        assert_eq!(
            unsafe { RegOverridePredefKey(HKEY_CURRENT_USER, root.raw_handle()) },
            0
        );
        let client = reqwest::blocking::Client::builder()
            .https_only(true)
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        assert!(client.get("https://quota.invalid/example").send().is_err());
        return;
    }
    let proxy = TcpListener::bind("127.0.0.1:0").unwrap();
    let path = format!(r"Software\CapySwitchProxyTest-{}", uuid::Uuid::new_v4());
    let (root, _) = user.create_subkey(&path).unwrap();
    let (settings, _) = root
        .create_subkey(r"Software\Microsoft\Windows\CurrentVersion\Internet Settings")
        .unwrap();
    settings.set_value("ProxyEnable", &1u32).unwrap();
    settings
        .set_value("ProxyServer", &proxy.local_addr().unwrap().to_string())
        .unwrap();
    drop(settings);
    drop(root);
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    for name in ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "NO_PROXY"] {
        cmd.env_remove(name);
    }
    let mut child = cmd.env(CHILD, &path).spawn().unwrap();
    proxy.set_nonblocking(true).unwrap();
    let end = Instant::now() + Duration::from_secs(10);
    let mut line = String::new();
    while Instant::now() < end && child.try_wait().unwrap().is_none() {
        if let Ok((mut socket, _)) = proxy.accept() {
            socket.set_nonblocking(false).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            BufReader::new(&socket).read_line(&mut line).unwrap();
            let _ = socket.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n");
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let status = child.wait().unwrap();
    user.delete_subkey_all(path).unwrap();
    assert!(status.success());
    assert!(line.starts_with("CONNECT quota.invalid:443 "));
}
