use std::{
    io::{BufRead, BufReader},
    process::{Child, Command, Output, Stdio},
};

use serde_json::{Value, json};

const BIN: &str = env!("CARGO_BIN_EXE_stremio-inspect");

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn run(args: &[&str]) -> Output {
    Command::new(BIN)
        .args(args)
        .output()
        .expect("run stremio-inspect")
}

fn success(output: &Output) -> Value {
    assert!(output.status.success(), "{output:?}");
    serde_json::from_slice(&output.stdout).expect("expected JSON on stdout")
}

#[test]
fn served_fixture_matches_direct_queries() {
    let mut server = Server(
        Command::new(BIN)
            .args(["serve", "--bind", "127.0.0.1:0"])
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut url = String::new();
    BufReader::new(server.0.stderr.take().unwrap())
        .read_line(&mut url)
        .unwrap();
    assert!(url.trim().ends_with("/manifest.json"), "{url}");
    let remote = |args: &[&str]| run(&[&["--url", url.trim(), "-v"][..], args].concat());

    for (args, field) in [
        (&["manifest"][..], "catalogs"),
        (
            &["catalog", "series", "demo", "--extra", "search=Cloud Post"],
            "metas",
        ),
        (&["meta", "series", "demo:1"], "meta"),
        (&["stream", "series", "demo:1:1:1"], "streams"),
        (&["subtitles", "series", "demo:1:1:1"], "subtitles"),
    ] {
        let local = success(&run(args));
        assert!(local[field].as_array().is_some_and(|a| !a.is_empty()) || local[field].is_object());
        let output = remote(args);
        let log = String::from_utf8_lossy(&output.stderr);
        assert!(log.contains(&format!("http {} ", args[0])), "{log}");
        assert!(!log.contains("127.0.0.1") && !log.contains("Cloud Post"));
        assert_eq!(success(&output), local);
    }

    let empty = remote(&["catalog", "series", "demo", "--extra", "skip=1"]);
    assert_eq!(success(&empty), json!({"metas": [], "cacheMaxAge": 0}));
    let missing = remote(&["meta", "series", "demo:private"]);
    assert_eq!(missing.status.code(), Some(1));
    assert!(missing.stdout.is_empty());
    let log = String::from_utf8_lossy(&missing.stderr);
    assert!(log.contains("404") && !log.contains("private"), "{log}");
    assert!(log.contains("http meta failed in"), "{log}");
}

#[test]
fn invalid_input_keeps_stdout_clean() {
    for (args, code) in [
        (&["catalog", "series", "demo", "--extra", "secret"][..], 2),
        (&["catalog", "series", "demo", "--extra", "=secret"], 2),
        (
            &["manifest", "https://example.invalid/secret/manifest.json"],
            2,
        ),
        (&["--url", "https://example.invalid/secret", "manifest"], 2),
        (&["meta", "series", "demo:secret"], 1),
    ] {
        let output = run(args);
        assert_eq!(output.status.code(), Some(code), "{output:?}");
        assert!(output.stdout.is_empty());
        assert!(!String::from_utf8_lossy(&output.stderr).contains("secret"));
    }
}
