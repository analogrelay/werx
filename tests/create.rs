use jj_lib::{
    config::StackedConfig,
    default_backend_factories::{
        default_backend_factories, default_working_copy_factories, default_workspace_loader_factory,
    },
    repo::Repo,
    settings::UserSettings,
};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

fn git(root: &Path, args: &[&str]) {
    let o = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
}
fn werx(home: &Path, root: &Path, cwd: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_werx"))
        .env("HOME", home)
        .env("WERX_DIR", root)
        .current_dir(cwd)
        .args(args)
        .output()
        .unwrap()
}
fn success(o: Output) {
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
}
#[test]
fn creates_shared_workspaces_from_branches_without_moving_bookmarks() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    let root = home.join("work");
    let source = home.join("source");
    fs::create_dir(&source).unwrap();
    git(&source, &["init", "--initial-branch=main"]);
    fs::write(source.join("file"), "main").unwrap();
    git(&source, &["add", "file"]);
    git(
        &source,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "-m",
            "Main",
        ],
    );
    git(&source, &["checkout", "-b", "other"]);
    fs::write(source.join("file"), "other").unwrap();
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
    git(&source, &["checkout", "main"]);
    success(werx(
        home,
        &root,
        home,
        &["add", source.to_str().unwrap(), "example"],
    ));
    let project = root.join("example");
    success(werx(
        home,
        &root,
        home,
        &["workspace", "create", "example", "feature"],
    ));
    assert_eq!(
        fs::read_to_string(project.join("feature/file")).unwrap(),
        "main"
    );
    let settings = UserSettings::from_config_and_home_dir(
        StackedConfig::with_defaults(),
        Some(home.to_owned()),
    )
    .unwrap();
    let loader = |path: &Path| {
        default_workspace_loader_factory()
            .create(path)
            .unwrap()
            .load(
                &settings,
                &default_backend_factories(),
                &default_working_copy_factories(),
            )
            .unwrap()
    };
    let runtime = tokio::runtime::Runtime::new().unwrap();
    fs::create_dir(project.join("feature/subdir")).unwrap();
    success(werx(
        home,
        &root,
        &project.join("feature/subdir"),
        &["workspace", "create", "second", "--from", "other"],
    ));
    assert_eq!(
        fs::read_to_string(project.join("second/file")).unwrap(),
        "other"
    );
    runtime.block_on(async {
        for (name, branch) in [("feature", "main"), ("second", "other")] {
            let workspace = loader(&project.join(name));
            assert_eq!(
                workspace.repo_path().canonicalize().unwrap(),
                project.join("default/.jj/repo").canonicalize().unwrap()
            );
            let repo = workspace.load_at_head().await.unwrap();
            let wc = repo
                .store()
                .get_commit(
                    repo.view()
                        .get_wc_commit_id(workspace.workspace_name())
                        .unwrap(),
                )
                .unwrap();
            let local = repo.view().get_local_bookmark(branch.as_ref());
            let remote = repo
                .view()
                .get_remote_bookmark(jj_lib::ref_name::RemoteRefSymbol {
                    name: branch.as_ref(),
                    remote: "origin".as_ref(),
                });
            let target = if local.is_absent() {
                &remote.target
            } else {
                local
            };
            assert_eq!(wc.parent_ids(), &[target.as_normal().unwrap().clone()]);
            assert!(repo.view().get_local_bookmark(name.as_ref()).is_absent());
        }
    });
    for args in [
        vec!["workspace", "create", "orphan"],
        vec!["workspace", "create", "example", "../escape"],
        vec![
            "workspace",
            "create",
            "example",
            "missing",
            "--from",
            "absent",
        ],
        vec!["workspace", "create", "example", "feature"],
    ] {
        assert!(!werx(home, &root, home, &args).status.success(), "{args:?}");
    }
    assert!(!project.join("missing").exists());
    // Starting a workspace reaches Workplace activation; an invalid executable leaves it created.
    fs::write(
        home.join(".config/werx/config.toml"),
        "[zellij]\ncommand = '/nonexistent-zellij'\n",
    )
    .unwrap_or_else(|_| {
        fs::create_dir_all(home.join(".config/werx")).unwrap();
        fs::write(
            home.join(".config/werx/config.toml"),
            "[zellij]\ncommand = '/nonexistent-zellij'\n",
        )
        .unwrap();
    });
    let output = werx(home, &root, home, &["start", "example", "started"]);
    assert!(!output.status.success());
    assert!(project.join("started/.jj").is_dir());
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .to_lowercase()
            .contains("zellij")
    );
}
