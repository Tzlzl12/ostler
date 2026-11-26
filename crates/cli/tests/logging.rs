use std::{
    path::Path,
    process::{Command, Output},
};

fn cli(filter: Option<&std::ffi::OsStr>) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_kernel"));
    command.current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).with_file_name("ostler"));
    command.env_remove("RUST_LOG");
    if let Some(filter) = filter {
        command.env("RUST_LOG", filter);
    }
    command
}

fn call(filter: Option<&str>, method: &str) -> Output {
    cli(filter.map(std::ffi::OsStr::new))
        .args([
            "call",
            "--config",
            "examples/runtime.toml",
            "--instance",
            "welcome",
            "--capability",
            "example:greeter",
            "--method",
            method,
            "--data",
            "Ada",
        ])
        .output()
        .unwrap()
}

fn assert_terminal_safe(bytes: &[u8]) {
    assert!(
        String::from_utf8_lossy(bytes)
            .chars()
            .all(|c| !c.is_control() || c == '\n')
    );
}

#[test]
fn logging_preserves_business_stdout_bytes() {
    let quiet = call(None, "greet");
    let logged = call(Some("ostler=debug"), "greet");
    assert!(
        quiet.status.success(),
        "{}",
        String::from_utf8_lossy(&quiet.stderr)
    );
    assert!(
        logged.status.success(),
        "{}",
        String::from_utf8_lossy(&logged.stderr)
    );
    assert_eq!(quiet.stdout, b"Hello, ADA!");
    assert_eq!(logged.stdout, quiet.stdout);
    assert!(String::from_utf8_lossy(&logged.stderr).contains("ostler"));
    assert_terminal_safe(&logged.stderr);
    for filter in ["", "off"] {
        let disabled = call(Some(filter), "greet");
        assert!(disabled.status.success());
        assert_eq!(disabled.stdout, quiet.stdout);
        assert_eq!(disabled.stderr, quiet.stderr);
    }
}

#[test]
fn malicious_call_labels_cannot_inject_terminal_controls() {
    let result = call(Some("ostler=debug"), "bad\u{1b}[31m\r\n\u{7}method");
    assert_eq!(result.status.code(), Some(1));
    assert!(result.stdout.is_empty());
    assert_terminal_safe(&result.stderr);
    assert!(String::from_utf8_lossy(&result.stderr).contains("\\u{1b}"));
}

#[test]
fn invalid_filter_is_a_visible_failure_before_command_execution() {
    for filter in [
        "ostler=not-a-level",
        " é=debug",
        "off, é=debug",
        "\u{3000}é=debug",
        "ostler=debug ",
    ] {
        let result = cli(Some(std::ffi::OsStr::new(filter)))
            .args(["inspect", "examples/packages/greeter", "--json"])
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(1), "{filter:?}: {result:?}");
        assert!(result.stdout.is_empty());
        assert!(String::from_utf8_lossy(&result.stderr).contains("invalid RUST_LOG"));
        assert_terminal_safe(&result.stderr);
    }
}

#[test]
fn help_does_not_initialize_logging_before_argument_parsing() {
    let result = cli(Some(std::ffi::OsStr::new("ostler=not-a-level")))
        .arg("--help")
        .output()
        .unwrap();
    assert!(result.status.success());
    assert!(!result.stdout.is_empty());
    assert!(result.stderr.is_empty());
}

#[cfg(unix)]
#[test]
fn non_utf8_filter_is_a_visible_failure() {
    use std::os::unix::ffi::OsStrExt;
    let result = cli(Some(std::ffi::OsStr::from_bytes(b"\xff")))
        .args(["inspect", "examples/packages/greeter"])
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(1));
    assert!(result.stdout.is_empty());
    assert!(String::from_utf8_lossy(&result.stderr).contains("RUST_LOG must be UTF-8"));
    assert_terminal_safe(&result.stderr);
}
