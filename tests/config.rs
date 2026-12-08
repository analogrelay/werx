use std::{fs, process::Command};

#[test]
fn scoped_edits_and_layer_sources() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let root = temp.path().join("work");
    let project = root.join("example");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(project.join("default/src")).unwrap();
    fs::write(project.join(".werx.toml"), "").unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_werx"))
            .env("HOME", &home)
            .env("WERX_DIR", &root)
            .current_dir(project.join("default/src"))
            .args(args)
            .output()
            .unwrap()
    };
    for args in [
        vec!["config", "set", "zellij.command", "/global", "--global"],
        vec![
            "config",
            "set",
            "zellij.command",
            "/directory",
            "--directory",
        ],
        vec!["config", "set", "zellij.command", "/project"],
    ] {
        let output = run(&args);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let output = run(&["config", "list"]);
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("zellij.command = \"/project\""));
    assert!(text.contains(&project.join(".werx.toml").display().to_string()));
    assert!(text.contains("WERX_DIR"));
    assert!(
        run(&["config", "remove", "zellij.command"])
            .status
            .success()
    );
    let output = run(&["config", "list"]);
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("zellij.command = \"/directory\""));
    assert!(text.contains(&root.join("werx.toml").display().to_string()));
    assert!(
        !run(&["config", "set", "zellij.command", "relative"])
            .status
            .success()
    );
    assert!(
        !run(&["config", "set", "x", "1", "--global", "--directory"])
            .status
            .success()
    );
}
