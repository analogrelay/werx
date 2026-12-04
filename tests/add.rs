use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

fn git(root: &Path, args: &[&str]) {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn add(home: &Path, directory: &Path, url: &Path, name: Option<&str>) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_werx"));
    cmd.env("HOME", home)
        .env("WERX_DIR", directory)
        .arg("add")
        .arg(url);
    if let Some(name) = name {
        cmd.arg(name);
    }
    cmd.output().unwrap()
}

#[test]
fn clones_default_branch_and_protects_existing_projects() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("source.git");
    fs::create_dir(&source).unwrap();
    git(&source, &["init", "--initial-branch=trunk"]);
    fs::write(source.join("README.md"), "default branch content\n").unwrap();
    git(&source, &["add", "README.md"]);
    git(
        &source,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "-m",
            "Initial",
        ],
    );
    git(&source, &["checkout", "-b", "other"]);
    fs::write(source.join("README.md"), "other branch content\n").unwrap();
    git(
        &source,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "-am",
            "Other",
        ],
    );
    git(&source, &["checkout", "trunk"]);
    let directory = temp.path().join("work");
    let output = add(temp.path(), &directory, &source, None);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let project = directory.join("source");
    assert!(directory.join("werx.toml").is_file());
    assert!(project.join(".werx.toml").is_file());
    assert!(project.join(".werx").is_dir());
    assert!(project.join("default/.jj/repo").is_dir());
    assert_eq!(
        fs::read_to_string(project.join("default/README.md")).unwrap(),
        "default branch content\n"
    );
    // Reopen with jj-lib and verify the workspace commit sits above trunk.
    let settings = jj_lib::settings::UserSettings::from_config_and_home_dir(
        jj_lib::config::StackedConfig::with_defaults(),
        Some(temp.path().to_path_buf()),
    )
    .unwrap();
    let workspace = jj_lib::default_backend_factories::default_workspace_loader_factory()
        .create(&project.join("default"))
        .unwrap()
        .load(
            &settings,
            &jj_lib::default_backend_factories::default_backend_factories(),
            &jj_lib::default_backend_factories::default_working_copy_factories(),
        )
        .unwrap();
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        use jj_lib::repo::Repo;
        let repo = workspace.load_at_head().await.unwrap();
        let wc_id = repo
            .view()
            .get_wc_commit_id(workspace.workspace_name())
            .unwrap();
        let wc = repo.store().get_commit(wc_id).unwrap();
        let trunk = repo
            .view()
            .get_local_bookmark("trunk".as_ref())
            .as_normal()
            .unwrap();
        assert_eq!(wc.parent_ids(), std::slice::from_ref(trunk));
        assert_eq!(workspace.working_copy().operation_id(), repo.op_id());
    });
    let output = add(temp.path(), &directory, &source, None);
    assert!(!output.status.success());
    assert!(project.join("default/README.md").is_file());
    let output = add(temp.path(), &directory, &source, Some("custom"));
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(directory.join("custom/default/.jj").is_dir());
}

#[test]
fn failures_do_not_leave_projects_or_escape_directory() {
    let temp = tempfile::tempdir().unwrap();
    let directory = temp.path().join("work");
    let missing = temp.path().join("missing.git");
    let output = add(temp.path(), &directory, &missing, None);
    assert!(!output.status.success());
    assert!(!directory.join("missing").exists());
    let output = add(temp.path(), &directory, &missing, Some("../escape"));
    assert!(!output.status.success());
    assert!(!temp.path().join("escape").exists());
}

#[test]
fn config_selects_directory_and_empty_remote_is_cleaned_up() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("empty.git");
    fs::create_dir(&source).unwrap();
    git(&source, &["init", "--bare", "--initial-branch=main"]);
    fs::create_dir_all(temp.path().join(".config/werx")).unwrap();
    fs::write(
        temp.path().join(".config/werx/config.toml"),
        "werx_dir = '~/configured'\n",
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_werx"))
        .env("HOME", temp.path())
        .env_remove("WERX_DIR")
        .arg("add")
        .arg(&source)
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("Remote has no default branch"));
    assert!(temp.path().join("configured/werx.toml").is_file());
    assert!(!temp.path().join("configured/empty").exists());
    assert!(!temp.path().join("work").exists());
}
