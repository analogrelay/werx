use crate::{
    project::{WerxDirectory, Workspace},
    workspace_query::{QueryContext, WorkspaceQuery},
    zellij::{Session, SessionState, ZellijClient},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use skim::prelude::*;
use std::{
    borrow::Cow,
    fmt, fs,
    io::{self, IsTerminal},
    path::PathBuf,
    rc::Rc,
    sync::Arc,
};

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

#[derive(Default, Serialize, Deserialize)]
struct OwnershipRecords {
    workplaces: Vec<Ownership>,
}
impl OwnershipRecords {
    fn directory() -> Result<PathBuf> {
        let root =
            match std::env::var_os("XDG_STATE_HOME") {
                Some(root) => PathBuf::from(root),
                None => PathBuf::from(std::env::var_os("HOME").context(
                    "HOME or XDG_STATE_HOME is required to store Workplace associations",
                )?)
                .join(".local/state"),
            };
        ensure!(
            root.is_absolute(),
            "Workplace state directory must be absolute"
        );
        Ok(root.join("werx"))
    }

    fn load() -> Result<Self> {
        let path = Self::directory()?.join("workplaces.toml");
        match fs::read_to_string(&path) {
            Ok(text) => toml::from_str(&text).context("Invalid Workplace ownership records"),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error).context("Could not read Workplace ownership records"),
        }
    }

    fn record(&mut self, workplace: &Workplace) -> Result<()> {
        self.workplaces.retain(|record| {
            record.workspace_root != workplace.workspace_root
                && record.session_name != workplace.session_name
        });
        self.workplaces.push(Ownership {
            workspace_root: workplace.workspace_root.clone(),
            session_name: workplace.session_name.clone(),
        });
        let path = Self::directory()?.join("workplaces.toml");
        let temporary = path.with_extension("tmp");
        fs::write(&temporary, toml::to_string(self)?)?;
        fs::rename(temporary, path).context("Could not save Workplace ownership records")
    }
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
        Workplace::resolve(
            workspace,
            &OwnershipRecords::load()?,
            &self.client.sessions()?,
        )
    }
    pub(crate) fn ensure_running(&self, workspace: &Workspace) -> Result<Workplace> {
        workspace.canonical_root()?;
        let directory = OwnershipRecords::directory()?;
        fs::create_dir_all(&directory)?;
        let lock = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(directory.join("workplaces.lock"))?;
        lock.lock().context("Could not lock Workplace")?;
        let status = self.lookup(workspace)?;
        if status.state != WorkplaceState::Running {
            OwnershipRecords::load()?.record(&status.workplace)?;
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
    fn resolve(
        workspace: &Workspace,
        records: &OwnershipRecords,
        sessions: &[Session],
    ) -> Result<WorkplaceStatus> {
        let workspace_root = workspace.canonical_root()?;
        if let Some(session) = records.workplaces.iter().find_map(|record| {
            (record.workspace_root == workspace_root)
                .then(|| {
                    sessions
                        .iter()
                        .find(|session| session.name == record.session_name)
                })
                .flatten()
        }) {
            return Ok(WorkplaceStatus {
                workplace: Self {
                    session_name: session.name.clone(),
                    workspace_root,
                },
                state: match session.state {
                    SessionState::Running => WorkplaceState::Running,
                    SessionState::Exited => WorkplaceState::Exited,
                },
            });
        }
        let name = if workspace.name()? == "default" {
            workspace.project_name()?
        } else {
            workspace.name()?
        };
        Ok(WorkplaceStatus {
            workplace: Self {
                session_name: available_name(&format!("w-{name}"), sessions),
                workspace_root,
            },
            state: WorkplaceState::Absent,
        })
    }
}

fn available_name(base: &str, sessions: &[Session]) -> String {
    let mut name = base.to_owned();
    let mut counter = 0u64;
    while sessions.iter().any(|session| session.name == name) {
        counter += 1;
        name = format!("{base}-{counter}");
    }
    name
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
    open(&workspace, executable)
}

pub(crate) fn open(workspace: &Workspace, executable: PathBuf) -> Result<()> {
    let manager = WorkplaceManager::new(executable)?;
    let workplace = manager.ensure_running(workspace)?;
    manager.activate(&workplace, InvocationContext::detect())
}
