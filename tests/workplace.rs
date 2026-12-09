mod support;
use std::fs;
use support::{Fixture, wait};

#[test]
fn creates_attaches_detaches_and_preserves_running_processes() {
    let f = Fixture::new();
    let root = f.root.join("alpha/default").canonicalize().unwrap();
    let mut first = f.on(Some("alpha/df"), &f.root);
    let name = f.session_for("alpha", "default");
    wait("attached client", || f.attached(&name));
    let panes = f.success(&[
        "--session",
        &name,
        "action",
        "list-panes",
        "--json",
        "--all",
    ]);
    assert!(panes.contains(root.to_str().unwrap()), "{panes}");
    let heartbeat = f.temp.path().join("heartbeat");
    let script = format!(
        "while :; do date +%s > '{}'; sleep 1; done",
        heartbeat.display()
    );
    f.success(&["--session", &name, "run", "--", "/bin/sh", "-c", &script]);
    wait("background command", || heartbeat.exists());
    let before = fs::read_to_string(&heartbeat).unwrap();
    first.detach();
    assert_eq!(first.exit(), 0);
    wait("background process after detach", || {
        fs::read_to_string(&heartbeat).is_ok_and(|s| s != before)
    });
    let mut second = f.on(Some("alpha/df"), &f.root);
    wait("reattached client", || f.attached(&name));
    assert_eq!(f.sessions(), vec![name.clone()]);
    second.detach();
    assert_eq!(second.exit(), 0);
}
#[test]
fn simultaneous_launches_share_one_workplace() {
    let f = Fixture::new();
    let mut one = f.on(Some("alpha/feature"), &f.root);
    let mut two = f.on(Some("alpha/feature"), &f.root);
    let name = f.session_for("alpha", "feature");
    wait("both attached clients", || {
        f.clients(&name).lines().count() >= 3
    });
    assert_eq!(f.sessions(), vec![name.clone()]);
    one.detach();
    two.detach();
    assert_eq!(one.exit(), 0);
    assert_eq!(two.exit(), 0);
}
#[test]
fn picker_edits_search_full_catalog_and_cancellation_restores_terminal() {
    let f = Fixture::new();
    let mut picker = f.on(Some("no-match"), &f.root);
    picker.expect("Workspace>");
    picker.send("\u{15}beta/df");
    picker.expect("beta/default");
    picker.send("\r");
    let name = f.session_for("beta", "default");
    wait("picker-selected client attached", || f.attached(&name));
    picker.detach();
    assert_eq!(picker.exit(), 0);
    let mut shell = f.pty("/bin/sh", &[], &f.root);
    let binary = env!("CARGO_BIN_EXE_werx");
    shell.send(&format!("stty -g > before; '{binary}' on; echo CANCEL:$?; stty -g > after; cmp before after && echo RESTORED\r"));
    shell.expect("Workspace>");
    shell.send("\u{3}");
    shell.expect("CANCEL:130");
    shell.expect("RESTORED");
    shell.send("exit\r");
    assert_eq!(shell.exit(), 0);
    assert_eq!(
        fs::read(f.root.join("before")).unwrap(),
        fs::read(f.root.join("after")).unwrap()
    );
    let mut escape = f.on(None, &f.root);
    escape.expect("alpha/default");
    escape.send("\u{1b}");
    assert_eq!(escape.exit(), 130);
    assert_eq!(f.sessions(), vec![name]);
}
#[test]
fn switching_inside_zellij_changes_client_session_without_nesting() {
    let f = Fixture::new();
    f.success(&["attach", "--create-background", "source"]);
    let mut source = f.pty("zellij", &["attach", "source"], &f.root);
    wait("source attached", || f.attached("source"));
    // Execute Werx in a real source pane so Zellij supplies its actual pane/session environment.
    let script = format!(
        "'{}' on alpha/feature; echo $? > '{}'",
        env!("CARGO_BIN_EXE_werx"),
        f.temp.path().join("switch-status").display()
    );
    source.expect("Zellij");
    source.send(&format!("{script}\r"));
    let target = f.session_for("alpha", "feature");
    wait("client switched", || {
        f.attached(&target) && !f.attached("source")
    });
    wait("werx returned successfully", || {
        fs::read_to_string(f.temp.path().join("switch-status")).is_ok_and(|s| s.trim() == "0")
    });
    assert!(f.sessions().contains(&"source".into()));
    assert_eq!(f.sessions().len(), 2);
    source.detach();
    assert_eq!(source.exit(), 0);
}
#[test]
fn configured_executable_with_spaces_and_workspace_validation() {
    let f = Fixture::new();
    let executable = f.temp.path().join("my zellij");
    let output = std::process::Command::new("which")
        .arg("zellij")
        .output()
        .unwrap();
    let real = String::from_utf8(output.stdout).unwrap();
    std::os::unix::fs::symlink(real.trim(), &executable).unwrap();
    fs::create_dir_all(f.home.join(".config/werx")).unwrap();
    fs::write(
        f.home.join(".config/werx/config.toml"),
        format!("[zellij]\ncommand = '{}'\n", executable.display()),
    )
    .unwrap();
    let mut client = f.on(Some("alpha/feature"), &f.root);
    let name = f.session_for("alpha", "feature");
    wait("configured executable attachment", || f.attached(&name));
    client.detach();
    assert_eq!(client.exit(), 0);
    fs::remove_dir_all(f.root.join("alpha/feature")).unwrap();
    let mut command = f.command(env!("CARGO_BIN_EXE_werx"));
    command.args(["on", "alpha/feat"]);
    let output = f.run(command);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("Workspace directory is missing"));
}
#[test]
fn missing_terminal_empty_catalog_and_invalid_query_are_errors() {
    let f = Fixture::new();
    for args in [vec!["on"], vec!["on", "df"], vec!["on", "a/b/c"]] {
        let mut cmd = f.command(env!("CARGO_BIN_EXE_werx"));
        cmd.args(args);
        assert!(!f.run(cmd).status.success());
    }
    let empty = f.temp.path().join("empty");
    fs::create_dir(&empty).unwrap();
    fs::write(empty.join("werx.toml"), "").unwrap();
    let mut cmd = f.command(env!("CARGO_BIN_EXE_werx"));
    cmd.env("WERX_DIR", empty).arg("on");
    let output = f.run(cmd);
    assert!(String::from_utf8_lossy(&output.stderr).contains("No Werx workspaces available"));
    assert!(f.sessions().is_empty());
}
#[test]
fn context_includes_descendants_and_explicit_project_ignores_context() {
    let f = Fixture::new();
    fs::create_dir_all(f.root.join("alpha/.werx/nested")).unwrap();
    let mut client = f.on(Some("feat"), &f.root.join("alpha/.werx/nested"));
    let name = f.session_for("alpha", "feature");
    wait("context attachment", || f.attached(&name));
    client.detach();
    assert_eq!(client.exit(), 0);
    let mut client = f.on(Some("beta/df"), &f.root.join("alpha/default"));
    let name = f.session_for("beta", "default");
    wait("explicit query attachment", || f.attached(&name));
    client.detach();
    assert_eq!(client.exit(), 0);
}

#[test]
fn exited_workplace_is_resurrected_without_creating_another_session() {
    let f = Fixture::new();
    f.success(&["attach", "--create-background", "w-feature"]);
    let mut first = f.on(Some("alpha/feature"), &f.root);
    let name = String::from("w-feature-1");
    wait("first attachment", || f.attached(&name));
    first.detach();
    assert_eq!(first.exit(), 0);
    // Save the actual layout before explicitly terminating the server.
    f.success(&["--session", &name, "action", "save-session"]);
    f.success(&["kill-session", &name]);
    wait("exited session listing", || {
        f.success(&["list-sessions", "--no-formatting"])
            .lines()
            .any(|l| l.starts_with(&name) && l.contains("EXITED"))
    });
    let mut next = f.on(Some("alpha/feature"), &f.root);
    wait("resurrected client", || f.attached(&name));
    assert_eq!(f.sessions().len(), 2);
    assert!(f.sessions().contains(&name));
    next.detach();
    assert_eq!(next.exit(), 0);
}

#[test]
fn collisions_skip_running_and_exited_sessions_and_keep_the_assigned_name() {
    let f = Fixture::new();
    f.success(&["attach", "--create-background", "w-feature"]);
    f.success(&["attach", "--create-background", "w-feature-1"]);
    f.success(&["--session", "w-feature-1", "action", "save-session"]);
    f.success(&["kill-session", "w-feature-1"]);
    wait("conflicting exited session", || {
        f.success(&["list-sessions", "--no-formatting"])
            .lines()
            .any(|line| line.starts_with("w-feature-1 ") && line.contains("EXITED"))
    });
    let mut first = f.on(Some("alpha/feature"), &f.root);
    let name = "w-feature-2";
    wait("first attachment", || f.attached(name));
    first.detach();
    assert_eq!(first.exit(), 0);
    assert_eq!(f.sessions().len(), 3);
    f.delete_session("w-feature");
    let mut next = f.on(Some("alpha/feature"), &f.root);
    wait("assigned name reused despite free base name", || {
        f.attached(name)
    });
    assert_eq!(f.sessions().len(), 2);
    next.detach();
    assert_eq!(next.exit(), 0);
}

#[test]
fn simultaneous_projects_get_distinct_sessions_and_deleted_names_can_be_reassigned() {
    let f = Fixture::with_feature_projects(&["alpha", "beta"]);
    let mut alpha = f.on(Some("alpha/feature"), &f.root);
    let mut beta = f.on(Some("beta/feature"), &f.root);
    wait("both projects attached", || {
        f.attached("w-feature") && f.attached("w-feature-1")
    });
    let panes = ["w-feature", "w-feature-1"]
        .map(|name| f.success(&["--session", name, "action", "list-panes", "--json", "--all"]));
    for project in ["alpha", "beta"] {
        let root = f.root.join(project).join("feature").canonicalize().unwrap();
        assert_eq!(
            panes
                .iter()
                .filter(|panes| panes.contains(root.to_str().unwrap()))
                .count(),
            1
        );
    }
    alpha.detach();
    beta.detach();
    assert_eq!(alpha.exit(), 0);
    assert_eq!(beta.exit(), 0);
    f.delete_session("w-feature");
    f.delete_session("w-feature-1");

    let mut beta = f.on(Some("beta/feature"), &f.root);
    wait("deleted name reassigned to beta", || {
        f.attached("w-feature")
    });
    let mut alpha = f.on(Some("alpha/feature"), &f.root);
    wait("alpha does not adopt beta's session", || {
        f.attached("w-feature-1")
    });
    for (name, project) in [("w-feature", "beta"), ("w-feature-1", "alpha")] {
        let panes = f.success(&["--session", name, "action", "list-panes", "--json", "--all"]);
        assert!(
            panes.contains(
                f.root
                    .join(project)
                    .join("feature")
                    .canonicalize()
                    .unwrap()
                    .to_str()
                    .unwrap()
            ),
            "{panes}"
        );
    }
    alpha.detach();
    beta.detach();
    assert_eq!(alpha.exit(), 0);
    assert_eq!(beta.exit(), 0);
}

#[test]
fn default_workspace_collisions_use_counters_and_old_names_are_ignored() {
    let f = Fixture::new();
    let legacy = "werx-alpha-default-old-path-hash";
    f.success(&["attach", "--create-background", legacy]);
    let records = f.root.join("alpha/.werx/workplaces");
    fs::create_dir_all(&records).unwrap();
    fs::write(
        records.join(format!("{legacy}.toml")),
        format!(
            "workspace_root = '{}'\nsession_name = '{legacy}'\n",
            f.root
                .join("alpha/default")
                .canonicalize()
                .unwrap()
                .display(),
        ),
    )
    .unwrap();
    f.success(&["attach", "--create-background", "w-alpha"]);
    let mut client = f.on(Some("alpha/df"), &f.root);
    wait("default collision attachment", || f.attached("w-alpha-1"));
    assert_eq!(f.sessions().len(), 3);
    assert!(f.sessions().contains(&legacy.to_owned()));
    client.detach();
    assert_eq!(client.exit(), 0);
}

#[test]
fn invalid_ownership_records_are_reported_without_adopting_sessions() {
    let f = Fixture::new();
    let records = f.home.join(".local/state/werx");
    fs::create_dir_all(&records).unwrap();
    fs::write(records.join("workplaces.toml"), "invalid").unwrap();
    let mut command = f.command(env!("CARGO_BIN_EXE_werx"));
    command.args(["on", "alpha/feature"]);
    let output = f.run(command);
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("Invalid Workplace ownership records")
    );
    assert!(f.sessions().is_empty());
}

#[test]
fn context_picker_prioritizes_local_matches_and_deduplicates() {
    let f = Fixture::new();
    let mut picker = f.on(Some("df"), &f.root.join("beta/default"));
    picker.expect("Workspace>");
    picker.expect("beta/default");
    // Two unique results, with the local workspace selected first.
    picker.send("\r");
    let name = f.session_for("beta", "default");
    wait("local selection attached", || f.attached(&name));
    assert_eq!(f.sessions(), vec![name]);
    picker.detach();
    assert_eq!(picker.exit(), 0);
}

#[test]
fn activation_failure_keeps_workplace_alive_and_bad_executable_is_an_error() {
    let f = Fixture::new();
    let mut command = f.command(env!("CARGO_BIN_EXE_werx"));
    command.args(["on", "alpha/feature"]);
    // No controlling terminal: session creation succeeds, attachment fails.
    let output = f.run(command);
    assert!(
        !output.status.success(),
        "attachment unexpectedly worked without a terminal"
    );
    let name = f.session_for("alpha", "feature");
    assert!(f.sessions().contains(&name));
    fs::create_dir_all(f.home.join(".config/werx")).unwrap();
    fs::write(
        f.home.join(".config/werx/config.toml"),
        "[zellij]\ncommand = '/no/such/zellij'\n",
    )
    .unwrap();
    let mut command = f.command(env!("CARGO_BIN_EXE_werx"));
    command.args(["on", "beta/df"]);
    let output = f.run(command);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("Could not execute"));
    assert_eq!(f.sessions(), vec![name]);
}

#[test]
fn ordinary_zellij_session_manager_lists_workplaces() {
    let f = Fixture::new();
    let mut client = f.on(Some("alpha/feature"), &f.root);
    let name = f.session_for("alpha", "feature");
    wait("attached client", || f.attached(&name));
    client.expect("Zellij");
    client.send("\u{f}w");
    wait("native session-manager plugin", || {
        f.success(&[
            "--session",
            &name,
            "action",
            "list-panes",
            "--json",
            "--all",
        ])
        .contains("Session Manager")
    });
    // Closing the native session manager returns to the shell without killing the session.
    f.success(&["--session", &name, "action", "close-pane"]);
    wait("session manager closed", || {
        !f.success(&[
            "--session",
            &name,
            "action",
            "list-panes",
            "--json",
            "--all",
        ])
        .contains("Session Manager")
    });
    client.detach();
    assert_eq!(client.exit(), 0);
}

#[test]
fn start_creates_and_opens_the_exact_workspace() {
    use jj_lib::{
        config::StackedConfig,
        default_backend_factories::{
            default_backend_factories, default_working_copy_factories,
            default_workspace_loader_factory,
        },
        settings::UserSettings,
    };
    let f = Fixture::new();
    let path = f.root.join("alpha/default");
    let settings = UserSettings::from_config_and_home_dir(
        StackedConfig::with_defaults(),
        Some(f.home.clone()),
    )
    .unwrap();
    let workspace = default_workspace_loader_factory()
        .create(&path)
        .unwrap()
        .load(
            &settings,
            &default_backend_factories(),
            &default_working_copy_factories(),
        )
        .unwrap();
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let repo = workspace.load_at_head().await.unwrap();
        let target = repo
            .view()
            .get_wc_commit_id(workspace.workspace_name())
            .unwrap()
            .clone();
        let mut tx = repo.start_transaction();
        tx.repo_mut().set_local_bookmark_target(
            "main".as_ref(),
            jj_lib::op_store::RefTarget::normal(target),
        );
        tx.commit("set main for start test").await.unwrap();
    });
    let mut terminal = f.pty(env!("CARGO_BIN_EXE_werx"), &["start", "launched"], &path);
    let name = f.session_for("alpha", "launched");
    wait("started workspace attached", || f.attached(&name));
    let panes = f.success(&[
        "--session",
        &name,
        "action",
        "list-panes",
        "--json",
        "--all",
    ]);
    assert!(
        panes.contains(f.root.join("alpha/launched").to_str().unwrap()),
        "{panes}"
    );
    terminal.detach();
    assert_eq!(terminal.exit(), 0);
}
