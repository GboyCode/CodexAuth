use serde::Serialize;
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Fail {
    pub message: String,
    pub code: &'static str,
    pub exit_code: Option<i32>,
}
impl Fail {
    pub fn new(code: &'static str, msg: &str) -> Self {
        Self {
            message: msg.to_owned(),
            code,
            exit_code: None,
        }
    }
}
impl From<&str> for Fail {
    fn from(s: &str) -> Self {
        Self::new("NATIVE", s)
    }
}
impl From<std::io::Error> for Fail {
    fn from(e: std::io::Error) -> Self {
        let code = match e.kind() {
            std::io::ErrorKind::NotFound => "ENOENT",
            std::io::ErrorKind::PermissionDenied => "EACCES",
            _ => "IO",
        };
        Self::new(code, "本地文件或系统服务不可用。")
    }
}
impl From<serde_json::Error> for Fail {
    fn from(_: serde_json::Error) -> Self {
        "本地数据格式无效。".into()
    }
}
impl From<rusqlite::Error> for Fail {
    fn from(_: rusqlite::Error) -> Self {
        "本地数据库不可用。".into()
    }
}
impl From<tauri::Error> for Fail {
    fn from(_: tauri::Error) -> Self {
        "窗口操作失败。".into()
    }
}
pub type Result<T> = std::result::Result<T, Fail>;
