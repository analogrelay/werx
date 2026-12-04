use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

use jj_lib::{
    config::StackedConfig, default_backend_factories::default_working_copy_factory,
    settings::UserSettings, workspace::Workspace,
};

fn list(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_werx"))
        .env("WERX_DIR", root)
        .args(args)
        .output()
        .unwrap()
}

fn assert_lines(root: &Path, args: &[&str], expected: &str) {
    let output = list(root, args);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8(output.stdout).unwrap(), expected);
}

#[test]
fn lists_marked_projects_and_registered_workspaces_in_order() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::write(root.join("werx.toml"), "").unwrap();
    // This unrelated directory must not be treated as a project.
    fs::create_dir(root.join("unmanaged")).unwrap();
    fs::write(root.join("unrelated-file"), "").unwrap();
    let settings =
        UserSettings::from_config_and_home_dir(StackedConfig::with_defaults(), None).unwrap();
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        for name in ["zebra", "alpha"] {
            let project = root.join(name);
            fs::create_dir(&project).unwrap();
            fs::write(project.join(".werx.toml"), "").unwrap();
            let default = project.join("default");
            fs::create_dir(&default).unwrap();
            let (workspace, repo) = Workspace::init_internal_git(
                &settings,
                &default,
                "default".as_ref(),
                Default::default(),
            )
            .await
            .unwrap();
            if name == "alpha" {
                let named = project.join("feature");
                fs::create_dir(&named).unwrap();
                Workspace::init_workspace_with_existing_repo(
                    &named,
                    workspace.repo_path(),
                    &repo,
                    &*default_working_copy_factory(),
                    "feature".into(),
                    None,
                )
                .await
                .unwrap();
                // An independent repository is not a workspace of this project.
                let unrelated = project.join("unrelated");
                fs::create_dir(&unrelated).unwrap();
                Workspace::init_internal_git(
                    &settings,
                    &unrelated,
                    "unrelated".as_ref(),
                    Default::default(),
                )
                .await
                .unwrap();
            }
        }
    });
    assert_lines(root, &["project", "list"], "alpha\nzebra\n");
    assert_lines(
        root,
        &["workspace", "list"],
        "alpha/default\nalpha/feature\nzebra/default\n",
    );
    assert_lines(
        root,
        &["workspace", "list", "alpha"],
        "alpha/default\nalpha/feature\n",
    );
    assert_lines(root, &["workspace", "list", "zebra"], "zebra/default\n");
}

#[test]
fn empty_missing_and_invalid_directories() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("work");
    assert_lines(&root, &["project", "list"], "");
    assert_lines(&root, &["workspace", "list"], "");
    assert!(!root.exists());
    fs::create_dir(&root).unwrap();
    assert!(!list(&root, &["project", "list"]).status.success());
    fs::write(root.join("werx.toml"), "").unwrap();
    assert_lines(&root, &["project", "list"], "");
    assert_lines(&root, &["workspace", "list"], "");
    for name in ["unknown", "../escape"] {
        let output = list(&root, &["workspace", "list", name]);
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
    }
    fs::create_dir(root.join("broken")).unwrap();
    fs::write(root.join("broken/.werx.toml"), "").unwrap();
    assert_lines(&root, &["project", "list"], "broken\n");
    let output = list(&root, &["workspace", "list"]);
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("Could not load repository for project")
    );
    assert!(output.stdout.is_empty());
    fs::write(root.join("broken/.werx.toml"), "invalid TOML").unwrap();
    assert!(!list(&root, &["project", "list"]).status.success());
}
