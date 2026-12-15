// Run the actual callback binary, without launching a window, a real CLI,
// or a login. Only the recognized label may leave the child process.
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    process::{Command, Stdio},
};

#[test]
fn callback_requires_a_matching_identity_in_an_isolated_profile() {
    let dir = tempfile::Builder::new()
        .prefix("usage-probe-with spaces-")
        .tempdir()
        .unwrap();
    let result = dir.path().join(".capyswitch-plan");
    for (home, isolated, email, tier, wanted) in [
        (true, false, "demo@example.test", "Pro", None),
        (true, true, "other@example.test", "Pro", None),
        (true, true, "demo@example.test", "", None),
        (true, true, "demo@example.test", "Unknown", None),
        (
            false,
            true,
            "demo@example.test",
            "Google AI Ultra",
            Some("Google AI Ultra"),
        ),
        (
            true,
            true,
            "DEMO@example.test",
            "Enterprise",
            Some("Gemini Enterprise"),
        ),
    ] {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_capyswitch"));
        cmd.current_dir(dir.path())
            .arg("--capyswitch-plan-status")
            .env_remove("HOME")
            .env("USERPROFILE", dir.path())
            .env(
                "AGY_CLI_FORCE_FILE_TOKEN_STORAGE",
                if isolated { "1" } else { "0" },
            )
            .env(
                "CAPYSWITCH_EXPECTED_IDENTITY",
                format!("{:x}", Sha256::digest("demo@example.test")),
            )
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if home {
            cmd.env("HOME", dir.path());
        }
        let mut child = cmd.spawn().unwrap();
        let input = json!({"email":email,"plan_tier":tier,"conversation_title":"private"});
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.to_string().as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success() && output.stdout.is_empty() && output.stderr.is_empty());
        assert_eq!(fs::read_to_string(&result).ok().as_deref(), wanted);
        if wanted.is_some() {
            fs::remove_file(&result).unwrap();
        }
    }
}
