use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};
use jj_lib::{
    config::StackedConfig,
    default_backend_factories::{
        default_backend_factories, default_working_copy_factories, default_working_copy_factory,
        default_workspace_loader_factory,
    },
    git::{
        self, GitFetch, GitFetchRefExpression, GitImportOptions, GitSidebandLineTerminator,
        GitSubprocessCallback, GitSubprocessOptions,
    },
    ref_name::{RemoteRefSymbol, WorkspaceNameBuf},
    repo::Repo,
    settings::UserSettings,
    str_util::StringExpression,
    workspace::Workspace as JjWorkspace,
};

#[derive(Debug)]
pub(crate) struct WerxDirectory {
    pub(crate) root: PathBuf,
}

#[derive(Debug)]
pub(crate) struct Project {
    pub(crate) root: PathBuf,
}

#[derive(Debug, Clone)]
pub(crate) struct Workspace {
    pub(crate) root: PathBuf,
}

impl Workspace {
    pub(crate) fn name(&self) -> Result<&str> {
        self.root
            .file_name()
            .and_then(|s| s.to_str())
            .context("Workspace name is not valid UTF-8")
    }
    pub(crate) fn project_name(&self) -> Result<&str> {
        self.root
            .parent()
            .and_then(Path::file_name)
            .and_then(|s| s.to_str())
            .context("Project name is not valid UTF-8")
    }
    pub(crate) fn label(&self) -> Result<String> {
        Ok(format!("{}/{}", self.project_name()?, self.name()?))
    }
    pub(crate) fn canonical_root(&self) -> Result<PathBuf> {
        let root = self
            .root
            .canonicalize()
            .with_context(|| format!("Workspace directory is missing: {}", self.root.display()))?;
        ensure!(
            root.is_dir() && root.join(".jj").is_dir(),
            "Invalid Jujutsu workspace: {}",
            root.display()
        );
        let parent = self
            .root
            .parent()
            .context("Workspace has no project")?
            .canonicalize()?;
        ensure!(
            root.parent() == Some(parent.as_path()),
            "Workspace must be directly within its project"
        );
        let settings = UserSettings::from_config_and_home_dir(
            StackedConfig::with_defaults(),
            std::env::var_os("HOME").map(PathBuf::from),
        )?;
        let workspace = default_workspace_loader_factory()
            .create(&root)?
            .load(
                &settings,
                &default_backend_factories(),
                &default_working_copy_factories(),
            )
            .with_context(|| format!("Invalid Jujutsu workspace: {}", root.display()))?;
        ensure!(
            workspace.workspace_name().as_symbol().to_string() == self.name()?,
            "Jujutsu workspace name does not match directory: {}",
            root.display()
        );
        ensure!(
            workspace.repo_path().canonicalize()?
                == parent.join("default/.jj/repo").canonicalize()?,
            "Workspace does not belong to its project's repository: {}",
            root.display()
        );
        Ok(root)
    }
}

impl WerxDirectory {
    pub(crate) fn projects(&self) -> Result<Vec<Project>> {
        let entries = match fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => return Err(err).context("Could not read Werx directory"),
        };
        read_marker(&self.root.join("werx.toml"))?;
        let mut projects = Vec::new();
        for entry in entries {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let marker = entry.path().join(".werx.toml");
            match fs::metadata(&marker) {
                Ok(_) => read_marker(&marker)?,
                Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
                Err(err) => {
                    return Err(err)
                        .with_context(|| format!("Could not inspect {}", marker.display()));
                }
            }
            let project = Project { root: entry.path() };
            project.name()?;
            projects.push(project);
        }
        projects.sort_by(|a, b| a.root.cmp(&b.root));
        Ok(projects)
    }

    pub(crate) async fn workspaces(&self) -> Result<Vec<Workspace>> {
        let mut workspaces = Vec::new();
        for project in self.projects()? {
            for name in project.workspace_names().await? {
                let name = name.as_symbol().to_string();
                validate_name(&name)
                    .context("Registered workspace must have a single directory name")?;
                workspaces.push(Workspace {
                    root: project.root.join(name),
                });
            }
        }
        workspaces.sort_by(|a, b| a.root.cmp(&b.root));
        Ok(workspaces)
    }

    pub(crate) fn project(&self, name: &str) -> Result<Project> {
        validate_name(name)?;
        self.projects()?
            .into_iter()
            .find(|project| project.root.file_name().is_some_and(|part| part == name))
            .with_context(|| format!("Unknown project: {name}"))
    }

    pub(crate) async fn new_project(&self, name: &str) -> Result<Project> {
        self.create_project(name, None).await
    }

    pub(crate) async fn add(&self, url: &str, name: Option<&str>) -> Result<Project> {
        ensure!(!url.trim().is_empty(), "Repository URL must not be empty");
        let name = name
            .map(str::to_owned)
            .map(Ok)
            .unwrap_or_else(|| infer_name(url))?;
        self.create_project(&name, Some(url)).await
    }

    async fn create_project(&self, name: &str, url: Option<&str>) -> Result<Project> {
        validate_name(name)?;
        fs::create_dir_all(&self.root).context("Could not create Werx directory")?;
        create_marker(&self.root.join("werx.toml"))?;
        let root = self.root.join(name);
        fs::create_dir(&root).with_context(|| {
            format!(
                "Could not create project {}; the destination must not exist",
                root.display()
            )
        })?;
        let project = Project { root };
        let result = async {
            let workspace = project.default_workspace();
            match url {
                Some(url) => clone_repository(url, &workspace.root).await?,
                None => {
                    let settings = UserSettings::from_config_and_home_dir(
                        StackedConfig::with_defaults(),
                        std::env::var_os("HOME").map(PathBuf::from),
                    )?;
                    fs::create_dir(&workspace.root)?;
                    JjWorkspace::init_internal_git(
                        &settings,
                        &workspace.root,
                        "default".as_ref(),
                        Default::default(),
                    )
                    .await?;
                }
            }
            fs::create_dir(project.root.join(".werx"))?;
            create_marker(&project.root.join(".werx.toml"))?;
            Ok::<_, anyhow::Error>(())
        }
        .await;
        if let Err(err) = result {
            if let Err(cleanup) = fs::remove_dir_all(&project.root) {
                return Err(err).context(format!(
                    "Also failed to remove incomplete project {}: {cleanup}",
                    project.root.display()
                ));
            }
            return Err(err).context("Could not initialize project");
        }
        Ok(project)
    }
}

impl Project {
    pub(crate) async fn create_workspace(&self, name: &str, from: &str) -> Result<Workspace> {
        validate_name(name).context("Invalid workspace name")?;
        ensure!(!from.is_empty(), "Branch name must not be empty");
        fs::create_dir_all(self.root.join(".werx"))?;
        let lock = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.root.join(".werx/workspaces.lock"))?;
        lock.lock().context("Could not lock workspace creation")?;
        let root = self.root.join(name);
        ensure!(
            !root.try_exists()?,
            "Workspace destination already exists: {}",
            root.display()
        );
        let settings = UserSettings::from_config_and_home_dir(
            StackedConfig::with_defaults(),
            std::env::var_os("HOME").map(PathBuf::from),
        )?;
        let default = default_workspace_loader_factory()
            .create(&self.default_workspace().root)?
            .load(
                &settings,
                &default_backend_factories(),
                &default_working_copy_factories(),
            )?;
        let repo = default.load_at_head().await?;
        ensure!(
            !repo
                .view()
                .wc_commit_ids()
                .contains_key(&WorkspaceNameBuf::from(name)),
            "Workspace already registered: {name}"
        );
        let local = repo.view().get_local_bookmark(from.as_ref());
        let source = if local.is_absent() {
            &repo
                .view()
                .get_remote_bookmark(RemoteRefSymbol {
                    name: from.as_ref(),
                    remote: "origin".as_ref(),
                })
                .target
        } else {
            local
        };
        let target = source
            .as_normal()
            .cloned()
            .with_context(|| format!("Branch/bookmark {from:?} is missing or conflicted"))?;
        let parent = repo.store().get_commit(&target)?;
        fs::create_dir(&root)
            .with_context(|| format!("Could not create workspace {}", root.display()))?;
        let (mut workspace, repo) = JjWorkspace::init_workspace_with_existing_repo(
            &root,
            default.repo_path(),
            &repo,
            &*default_working_copy_factory(),
            name.into(),
            None,
        )
        .await?;
        let mut tx = repo.start_transaction();
        let commit = tx
            .repo_mut()
            .check_out(workspace.workspace_name().to_owned(), &parent)
            .await?;
        tx.repo_mut().rebase_descendants().await?;
        let repo = tx.commit("create Werx workspace").await?;
        workspace
            .check_out(repo.op_id().clone(), None, &commit)
            .await?;
        Ok(Workspace { root })
    }

    pub(crate) fn name(&self) -> Result<&str> {
        self.root
            .file_name()
            .and_then(|name| name.to_str())
            .context("Project name is not valid UTF-8")
    }

    pub(crate) async fn workspace_names(&self) -> Result<Vec<WorkspaceNameBuf>> {
        let settings = UserSettings::from_config_and_home_dir(
            StackedConfig::with_defaults(),
            std::env::var_os("HOME").map(PathBuf::from),
        )?;
        let repo_path = self.default_workspace().root.join(".jj/repo");
        let loader = default_backend_factories()
            .load_repo(&settings, &repo_path)
            .with_context(|| {
                format!(
                    "Could not load repository for project {}",
                    self.root.display()
                )
            })?;
        let repo = loader.load_at_head(None).await.with_context(|| {
            format!(
                "Could not list workspaces for project {}",
                self.root.display()
            )
        })?;
        Ok(repo.view().wc_commit_ids().keys().cloned().collect())
    }

    pub(crate) fn default_workspace(&self) -> Workspace {
        Workspace {
            root: self.root.join("default"),
        }
    }
}

fn read_marker(path: &Path) -> Result<()> {
    let text = fs::read_to_string(path)
        .with_context(|| format!("Could not read Werx marker {}", path.display()))?;
    toml::from_str::<toml::Table>(&text)
        .with_context(|| format!("Invalid Werx marker configuration: {}", path.display()))?;
    Ok(())
}

fn create_marker(path: &Path) -> Result<()> {
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
    {
        Ok(_) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => read_marker(path),
        Err(err) => Err(err.into()),
    }
}

fn infer_name(url: &str) -> Result<String> {
    let path = url
        .split(['?', '#'])
        .next()
        .unwrap_or(url)
        .trim_end_matches('/');
    let segment = path.rsplit(['/', ':']).next().unwrap_or("");
    let name = segment.strip_suffix(".git").unwrap_or(segment);
    validate_name(name)?;
    Ok(name.to_owned())
}

fn validate_name(name: &str) -> Result<()> {
    ensure!(
        !name.is_empty()
            && !name.starts_with('.')
            && !name.contains(['/', '\\', ':'])
            && !name.chars().any(char::is_control)
            && name.trim() == name,
        "Project name must be a single non-hidden directory name"
    );
    ensure!(name != "werx.toml", "Project name is reserved: werx.toml");
    Ok(())
}

async fn clone_repository(url: &str, destination: &Path) -> Result<()> {
    let settings = UserSettings::from_config_and_home_dir(
        StackedConfig::with_defaults(),
        std::env::var_os("HOME").map(PathBuf::from),
    )?;
    fs::create_dir(destination)?;
    let (workspace, repo) = JjWorkspace::init_internal_git(
        &settings,
        destination,
        "default".as_ref(),
        Default::default(),
    )
    .await?;
    let mut tx = repo.start_transaction();
    git::add_remote(tx.repo_mut(), "origin".as_ref(), url, None)?;
    tx.commit("configure origin remote").await?;
    // The backend caches Git configuration; reopen it after adding origin.
    drop(workspace);
    let mut workspace = default_workspace_loader_factory()
        .create(destination)?
        .load(
            &settings,
            &default_backend_factories(),
            &default_working_copy_factories(),
        )?;
    let repo = workspace.load_at_head().await?;
    let mut tx = repo.start_transaction();
    let options = GitImportOptions {
        abandon_unreachable_commits: false,
        record_synthetic_predecessors: false,
        remote_auto_track_bookmarks: Default::default(),
    };
    let mut fetch = GitFetch::new(
        tx.repo_mut(),
        GitSubprocessOptions::from_settings(&settings)?,
        &options,
    )?;
    fetch.fetch(
        "origin".as_ref(),
        &GitFetchRefExpression {
            bookmark: StringExpression::all(),
            tag: StringExpression::all(),
        },
        &mut FetchOutput,
        None,
    )?;
    let branch = fetch.get_default_branch("origin".as_ref())?;
    fetch.import_refs().await?;
    drop(fetch);
    let Some(branch) = branch else {
        bail!("Remote has no default branch; cannot initialize the default workspace")
    };
    tx.repo_mut()
        .track_remote_bookmark(RemoteRefSymbol {
            name: &branch,
            remote: "origin".as_ref(),
        })
        .await?;
    let target = tx
        .repo()
        .get_remote_bookmark(RemoteRefSymbol {
            name: &branch,
            remote: "origin".as_ref(),
        })
        .target
        .as_normal()
        .cloned()
        .context("Remote default branch has no commit")?;
    let commit = repo.store().get_commit(&target)?;
    let wc_commit = tx
        .repo_mut()
        .check_out(workspace.workspace_name().to_owned(), &commit)
        .await?;
    tx.repo_mut().rebase_descendants().await?;
    let repo = tx.commit("add Werx project").await?;
    workspace
        .check_out(repo.op_id().clone(), None, &wc_commit)
        .await?;
    Ok(())
}

struct FetchOutput;

impl GitSubprocessCallback for FetchOutput {
    fn needs_progress(&self) -> bool {
        false
    }
    fn progress(&mut self, _: &git::GitProgress) -> io::Result<()> {
        Ok(())
    }
    fn local_sideband(
        &mut self,
        message: &[u8],
        _: Option<GitSidebandLineTerminator>,
    ) -> io::Result<()> {
        io::stderr().write_all(message)
    }
    fn remote_sideband(
        &mut self,
        message: &[u8],
        _: Option<GitSidebandLineTerminator>,
    ) -> io::Result<()> {
        io::stderr().write_all(message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repository_names() {
        for (url, expected) in [
            ("git@github.com:torvalds/linux", "linux"),
            ("https://github.com/org/repo.git/", "repo"),
            ("ssh://git@example.com/org/repo.git", "repo"),
            ("/tmp/repo.git", "repo"),
        ] {
            assert_eq!(infer_name(url).unwrap(), expected);
        }
        for name in [
            "",
            ".",
            "..",
            "../escape",
            "/absolute",
            ".werx",
            "a\\b",
            "werx.toml",
            " trailing ",
        ] {
            assert!(validate_name(name).is_err(), "{name}");
        }
    }
}
