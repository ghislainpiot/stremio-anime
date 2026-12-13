use std::{fs, process::Command};

const KEY: &str = "abcdefghijklmnopqrstuvwxyz_12345";

fn url() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_stremio-anime"));
    command.env_clear().arg("url");
    command
}

fn assert_origin(command: &mut Command, origin: &str) {
    let output = command.output().expect("run stremio-anime url");
    assert!(output.status.success());
    assert_eq!(
        output.stdout,
        format!("{origin}/a/{KEY}/manifest.json\n").as_bytes()
    );
}

#[test]
fn url_needs_no_account_and_never_advertises_the_listener() {
    let mut command = url();
    command.env("STREMIO_ANIME_KEY", KEY);
    assert_origin(&mut command, "http://127.0.0.1:7010");
    command
        .env("STREMIO_ANIME_BIND", "0.0.0.0")
        .env("STREMIO_ANIME_PORT", "17011");
    assert_origin(&mut command, "http://127.0.0.1:17011");
}

#[test]
fn file_key_allows_one_line_ending_and_fails_closed() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("installation");
    let mut command = url();
    command
        .env("STREMIO_ANIME_KEY_FILE", &path)
        .env("STREMIO_ANIME_BASE_URL", "https://Anime.example/");
    let rejected = |command: &mut Command| {
        let output = command.output().expect("run stremio-anime url");
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert!(!String::from_utf8_lossy(&output.stderr).contains(KEY));
    };

    rejected(&mut command);
    fs::write(&path, format!("{KEY}\n\n")).unwrap();
    rejected(&mut command);
    fs::write(&path, format!("{KEY}\r\n")).unwrap();
    assert_origin(&mut command, "https://anime.example");
    rejected(command.env("STREMIO_ANIME_KEY", KEY));
}

#[test]
fn unknown_download_policy_fails_closed() {
    let output = url()
        .env("STREMIO_ANIME_KEY", KEY)
        .env("STREMIO_ANIME_DOWNLOAD_POLICY", "cache-only")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("STREMIO_ANIME_DOWNLOAD_POLICY"));
}
