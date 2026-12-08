use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

fn werx(home: &Path, directory: Option<&Path>, args: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_werx"));
    command.env("HOME", home).env_remove("WERX_DIR");
    if let Some(directory) = directory {
        command.env("WERX_DIR", directory);
    }
    command.args(args).output().unwrap()
}

fn success(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn creates_empty_git_backed_project_in_default_directory() {
    let home = tempfile::tempdir().unwrap();
    let output = success(werx(home.path(), None, &["new", "example"]));
    let directory = home.path().join("work");
    let project = directory.join("example");
    assert_eq!(output, format!("Created project {}\n", project.display()));
    assert!(directory.join("werx.toml").is_file());
    assert!(project.join(".werx.toml").is_file());
    assert!(project.join(".werx").is_dir());
    assert_eq!(fs::read_dir(project.join("default")).unwrap().count(), 1);

    let settings = jj_lib::settings::UserSettings::from_config_and_home_dir(
        jj_lib::config::StackedConfig::with_defaults(),
        Some(home.path().to_path_buf()),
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
    assert_eq!(
        workspace.workspace_name().as_symbol().to_string(),
        "default"
    );
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        use jj_lib::repo::Repo;
        let repo = workspace.load_at_head().await.unwrap();
        jj_lib::git::get_git_backend(repo.store()).unwrap();
        assert_eq!(repo.view().wc_commit_ids().len(), 1);
        assert!(repo.view().local_bookmarks().next().is_none());
        assert!(repo.view().remote_views().next().is_none());
        let wc = repo
            .store()
            .get_commit(
                repo.view()
                    .get_wc_commit_id(workspace.workspace_name())
                    .unwrap(),
            )
            .unwrap();
        assert_eq!(
            wc.parent_ids(),
            std::slice::from_ref(repo.store().root_commit_id())
        );
        assert_eq!(workspace.working_copy().operation_id(), repo.op_id());
    });
    assert_eq!(
        success(werx(home.path(), None, &["project", "list"])),
        "example\n"
    );
    assert_eq!(
        success(werx(home.path(), None, &["workspace", "list", "example"])),
        "example/default\n"
    );
}

#[test]
fn requires_a_valid_project_name_without_creating_directories() {
    let home = tempfile::tempdir().unwrap();
    let output = werx(home.path(), None, &["new"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("<NAME>"));
    for name in [
        "",
        "../escape",
        "/absolute",
        ".hidden",
        "werx.toml",
        " trailing ",
    ] {
        let output = werx(home.path(), None, &["new", name]);
        assert!(!output.status.success(), "{name}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("Project name"),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    assert_eq!(fs::read_dir(home.path()).unwrap().count(), 0);
}

#[test]
fn rejects_existing_destinations_without_modifying_them() {
    let home = tempfile::tempdir().unwrap();
    success(werx(home.path(), None, &["new", "example"]));
    let project = home.path().join("work/example");
    fs::write(project.join("default/keep.txt"), "keep me").unwrap();
    let output = werx(home.path(), None, &["new", "example"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("destination must not exist"));
    assert_eq!(
        fs::read_to_string(project.join("default/keep.txt")).unwrap(),
        "keep me"
    );
    assert!(project.join("default/.jj/repo").is_dir());
    let existing = home.path().join("work/existing");
    fs::create_dir(&existing).unwrap();
    assert!(
        !werx(home.path(), None, &["new", "existing"])
            .status
            .success()
    );
    assert_eq!(fs::read_dir(existing).unwrap().count(), 0);
}

#[test]
fn respects_configured_directory_and_environment_override() {
    let home = tempfile::tempdir().unwrap();
    fs::create_dir_all(home.path().join(".config/werx")).unwrap();
    fs::write(
        home.path().join(".config/werx/config.toml"),
        "werx_dir = '~/configured'\n",
    )
    .unwrap();
    success(werx(home.path(), None, &["new", "configured"]));
    assert!(
        home.path()
            .join("configured/configured/default/.jj/repo")
            .is_dir()
    );
    let override_dir = home.path().join("override");
    success(werx(
        home.path(),
        Some(&override_dir),
        &["new", "overridden"],
    ));
    assert!(override_dir.join("overridden/default/.jj/repo").is_dir());
    assert!(!home.path().join("configured/overridden").exists());
    assert!(!home.path().join("work").exists());
}
