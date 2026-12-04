use crate::{
    project::{WerxDirectory, Workspace},
    workspace_query::{QueryContext, WorkspaceQuery},
    zellij::{SessionState, ZellijClient},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use skim::prelude::*;
use std::{borrow::Cow, fmt, fs, io::IsTerminal, path::PathBuf, rc::Rc, sync::Arc};

#[derive(Debug, Clone)]
pub(crate) struct Workplace {
    pub(crate) session_name: String,
    pub(crate) workspace_root: PathBuf,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WorkplaceState {
    Absent,
    Running,
    Exited,
}
#[derive(Debug)]
pub(crate) struct WorkplaceStatus {
    pub(crate) workplace: Workplace,
    pub(crate) state: WorkplaceState,
}
#[derive(Clone, Copy)]
pub(crate) enum InvocationContext {
    Terminal,
    Zellij,
}
impl InvocationContext {
    fn detect() -> Self {
        if std::env::var_os("ZELLIJ").is_some() {
            Self::Zellij
        } else {
            Self::Terminal
        }
    }
}
#[derive(Serialize, Deserialize)]
struct Ownership {
    workspace_root: PathBuf,
    session_name: String,
}

pub(crate) struct WorkplaceManager {
    client: ZellijClient,
}
impl WorkplaceManager {
    pub(crate) fn new(executable: PathBuf) -> Result<Self> {
        Ok(Self {
            client: ZellijClient::new(executable)?,
        })
    }
    pub(crate) fn lookup(&self, workspace: &Workspace) -> Result<WorkplaceStatus> {
        let workplace = Workplace::for_workspace(workspace)?;
        let state = self
            .client
            .sessions()?
            .into_iter()
            .find(|s| s.name == workplace.session_name)
            .map(|s| match s.state {
                SessionState::Running => WorkplaceState::Running,
                SessionState::Exited => WorkplaceState::Exited,
            })
            .unwrap_or(WorkplaceState::Absent);
        if state != WorkplaceState::Absent {
            workplace.verify_ownership()?;
        }
        Ok(WorkplaceStatus { workplace, state })
    }
    pub(crate) fn ensure_running(&self, workspace: &Workspace) -> Result<Workplace> {
        let identity = Workplace::for_workspace(workspace)?;
        fs::create_dir_all(identity.metadata_dir())?;
        let lock = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(
                identity
                    .metadata_dir()
                    .join(format!("{}.lock", identity.session_name)),
            )?;
        lock.lock().context("Could not lock Workplace")?;
        let status = self.lookup(workspace)?;
        if status.state != WorkplaceState::Running {
            status.workplace.record_ownership()?;
            self.client.create_background(
                &status.workplace.session_name,
                &status.workplace.workspace_root,
            )?;
        }
        lock.unlock()?;
        Ok(status.workplace)
    }
    pub(crate) fn activate(&self, workplace: &Workplace, context: InvocationContext) -> Result<()> {
        match context {
            InvocationContext::Terminal => self.client.attach(&workplace.session_name),
            InvocationContext::Zellij => self.client.switch(&workplace.session_name),
        }
    }
}
impl Workplace {
    fn for_workspace(workspace: &Workspace) -> Result<Self> {
        let workspace_root = workspace.canonical_root()?;
        let digest = Sha256::digest(workspace_root.as_os_str().as_encoded_bytes());
        let hash = format!("{digest:x}");
        let slug = |s: &str| {
            s.chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
                .take(16)
                .collect::<String>()
        };
        let session_name = format!(
            "werx-{}-{}-{}",
            slug(workspace.project_name()?),
            slug(workspace.name()?),
            &hash[..24]
        );
        Ok(Self {
            session_name,
            workspace_root,
        })
    }
    fn metadata_dir(&self) -> PathBuf {
        self.workspace_root
            .parent()
            .expect("validated workspace")
            .join(".werx/workplaces")
    }
    fn record_path(&self) -> PathBuf {
        self.metadata_dir()
            .join(format!("{}.toml", self.session_name))
    }
    fn verify_ownership(&self) -> Result<()> {
        let path = self.record_path();
        let text = fs::read_to_string(&path).with_context(|| {
            format!(
                "Session name conflict: {} exists without a Werx ownership record",
                self.session_name
            )
        })?;
        let record: Ownership =
            toml::from_str(&text).context("Invalid Workplace ownership record")?;
        ensure!(
            record.workspace_root == self.workspace_root
                && record.session_name == self.session_name,
            "Workplace session name conflict: {}",
            self.session_name
        );
        Ok(())
    }
    fn record_ownership(&self) -> Result<()> {
        if self.record_path().exists() {
            return self.verify_ownership();
        }
        let text = toml::to_string(&Ownership {
            workspace_root: self.workspace_root.clone(),
            session_name: self.session_name.clone(),
        })?;
        let temporary = self.record_path().with_extension("tmp");
        fs::write(&temporary, text)?;
        fs::rename(temporary, self.record_path()).context("Could not save Workplace ownership")
    }
}

#[derive(Clone)]
struct PickerItem {
    workspace: Workspace,
    label: String,
    index: i32,
}
impl SkimItem for PickerItem {
    fn text(&self) -> Cow<'_, str> {
        Cow::Borrowed(&self.label)
    }
}
struct QueryEngine(Option<WorkspaceQuery>);
impl fmt::Display for QueryEngine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "workspace query")
    }
}
impl MatchEngine for QueryEngine {
    fn match_item(&self, item: Arc<dyn SkimItem>) -> Option<MatchResult> {
        let item = item.as_ref().as_any().downcast_ref::<PickerItem>()?;
        let rank = self.0.as_ref()?.rank(
            item.workspace.project_name().ok()?,
            item.workspace.name().ok()?,
        )?;
        Some(MatchResult {
            rank: [rank[0], rank[1], item.index, 0],
            matched_range: MatchRange::Chars(vec![]),
        })
    }
}
struct QueryFactory(QueryContext);
impl MatchEngineFactory for QueryFactory {
    fn create_engine_with_case(&self, query: &str, _: CaseMatching) -> Box<dyn MatchEngine> {
        Box::new(QueryEngine(WorkspaceQuery::new(query, self.0.clone()).ok()))
    }
}
fn select(
    workspaces: Vec<Workspace>,
    query: Option<&str>,
    context: QueryContext,
) -> Result<Option<Workspace>> {
    let parsed = WorkspaceQuery::new(query.unwrap_or(""), context.clone())?;
    let matches = parsed.matches(&workspaces)?;
    if query.is_some() && matches.len() == 1 {
        return Ok(Some(matches[0].clone()));
    }
    ensure!(
        std::io::stdin().is_terminal() && std::io::stderr().is_terminal(),
        "Workspace selection requires an interactive terminal; supply a query matching one workspace"
    );
    let options = SkimOptionsBuilder::default()
        .query(query)
        .prompt(Some("Workspace> "))
        .engine_factory(Some(Rc::new(QueryFactory(context))))
        .multi(false)
        .build()?;
    let (tx, rx) = unbounded();
    let mut items = workspaces
        .into_iter()
        .map(|workspace| {
            Ok(PickerItem {
                label: workspace.label()?,
                workspace,
                index: 0,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    items.sort_by(|a, b| a.label.cmp(&b.label));
    for (index, mut item) in items.into_iter().enumerate() {
        item.index = index as i32;
        tx.send(Arc::new(item) as Arc<dyn SkimItem>)?;
    }
    drop(tx);
    let output = Skim::run_with(&options, Some(rx)).context("Could not open Workspace picker")?;
    if output.is_abort {
        return Ok(None);
    }
    let workspace = output
        .selected_items
        .first()
        .and_then(|item| item.as_ref().as_any().downcast_ref::<PickerItem>())
        .context("No workspace selected")?
        .workspace
        .clone();
    Ok(Some(workspace))
}
pub(crate) fn on(
    directory: &WerxDirectory,
    query: Option<&str>,
    executable: PathBuf,
) -> Result<()> {
    let context = QueryContext::discover(directory, &std::env::current_dir()?)?;
    WorkspaceQuery::new(query.unwrap_or(""), context.clone())?;
    let workspaces = tokio::runtime::Runtime::new()?.block_on(directory.workspaces())?;
    ensure!(!workspaces.is_empty(), "No Werx workspaces available");
    let Some(workspace) = select(workspaces, query, context)? else {
        std::process::exit(130)
    };
    let manager = WorkplaceManager::new(executable)?;
    let workplace = manager.ensure_running(&workspace)?;
    manager.activate(&workplace, InvocationContext::detect())
}
