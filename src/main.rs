mod config;
mod project;
mod workplace;
mod workspace_query;
mod zellij;

use clap::{Parser, Subcommand};
use tracing_subscriber::{EnvFilter, filter::LevelFilter};

#[derive(Debug, Parser)]
#[command(version, about)]
struct Cli {
    /// Enable debug logging (WERX_LOG overrides the default log level)
    #[arg(long, global = true)]
    verbose: bool,

    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Create a new Werx project
    New { name: String },
    /// Add a repository as a Werx project
    Add {
        git_url: String,
        name: Option<String>,
    },
    /// Manage projects
    Project {
        #[command(subcommand)]
        command: ProjectCommand,
    },
    /// Manage workspaces
    Workspace {
        #[command(subcommand)]
        command: WorkspaceCommand,
    },
    /// Create a workspace and open its Workplace
    Start(CreateWorkspaceArgs),
    /// Open a Workspace in Zellij
    On { query: Option<String> },
    /// Manage layered configuration
    Config {
        #[command(subcommand)]
        command: config::Command,
    },
    /// Print the version
    Version,
}

#[derive(Debug, Subcommand)]
enum ProjectCommand {
    /// List projects in the Werx directory
    List,
}

#[derive(Debug, Subcommand)]
enum WorkspaceCommand {
    /// Create a workspace without opening its Workplace
    Create(CreateWorkspaceArgs),
    /// List workspaces for one project or all projects
    List { project: Option<String> },
}

#[derive(Debug, clap::Args)]
struct CreateWorkspaceArgs {
    /// Workspace name, or project name when followed by a workspace name
    project_or_workspace: String,
    /// Workspace name when a project is supplied explicitly
    workspace: Option<String>,
    /// Existing branch/bookmark to base the workspace on
    #[arg(long, default_value = "main")]
    from: String,
}

fn main() {
    let cli = Cli::parse();
    let filter = logging_filter(cli.verbose, std::env::var("WERX_LOG").ok().as_deref());

    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .init();

    tracing::debug!(command = ?cli.command, "Running command");
    if let Err(err) = run(cli.command) {
        eprintln!("Error: {err:#}");
        std::process::exit(1);
    }
}

fn logging_filter(verbose: bool, directives: Option<&str>) -> EnvFilter {
    let (level, defaults) = if verbose {
        (LevelFilter::DEBUG, "debug")
    } else {
        (LevelFilter::WARN, "warn,werx=info")
    };
    EnvFilter::builder()
        .with_default_directive(level.into())
        .parse_lossy(
            directives
                .filter(|value| !value.trim().is_empty())
                .unwrap_or(defaults),
        )
}

fn run(command: Command) -> anyhow::Result<()> {
    if matches!(command, Command::Version) {
        println!("werx {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if let Command::Config { command } = command {
        return config::run(command);
    }
    let config = config::Config::load()?;
    let directory = project::WerxDirectory {
        root: config.werx_dir,
    };
    match command {
        Command::New { name } => {
            let project = tokio::runtime::Runtime::new()?.block_on(directory.new_project(&name))?;
            println!("Created project {}", project.root.display());
        }
        Command::Add { git_url, name } => {
            let project = tokio::runtime::Runtime::new()?
                .block_on(directory.add(&git_url, name.as_deref()))?;
            println!("Added project {}", project.root.display());
        }
        Command::Project {
            command: ProjectCommand::List,
        } => {
            for project in directory.projects()? {
                println!("{}", project.name()?);
            }
        }
        Command::Workspace {
            command: WorkspaceCommand::List { project },
        } => {
            let projects = match project {
                Some(name) => vec![directory.project(&name)?],
                None => directory.projects()?,
            };
            let lines = tokio::runtime::Runtime::new()?.block_on(async {
                let mut lines = Vec::new();
                for project in projects {
                    for workspace in project.workspace_names().await? {
                        lines.push(format!("{}/{}", project.name()?, workspace.as_symbol()));
                    }
                }
                Ok::<_, anyhow::Error>(lines)
            })?;
            for line in lines {
                println!("{line}");
            }
        }
        Command::Start(args) => {
            let workspace = create_workspace(&directory, args)?;
            let config = config::Config::load_in(&workspace.root, &directory.root)?;
            workplace::open(&workspace, config.zellij_command)?;
        }
        Command::Workspace {
            command: WorkspaceCommand::Create(args),
        } => {
            create_workspace(&directory, args)?;
        }
        Command::On { query } => {
            workplace::on(&directory, query.as_deref(), config.zellij_command)?
        }
        Command::Version | Command::Config { .. } => unreachable!(),
    }
    Ok(())
}

fn create_workspace(
    directory: &project::WerxDirectory,
    args: CreateWorkspaceArgs,
) -> anyhow::Result<project::Workspace> {
    use anyhow::Context;
    let (explicit_project, workspace_name) = match args.workspace {
        Some(workspace) => (Some(args.project_or_workspace), workspace),
        None => (None, args.project_or_workspace),
    };
    let name = match explicit_project {
        Some(name) => name,
        None => workspace_query::QueryContext::discover(directory, &std::env::current_dir()?)?
            .project_name()
            .context("No current project; specify a project name")?
            .to_owned(),
    };
    let project = directory.project(&name)?;
    let workspace = tokio::runtime::Runtime::new()?
        .block_on(project.create_workspace(&workspace_name, &args.from))?;
    println!("Created workspace {}", workspace.root.display());
    Ok(workspace)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tracing_subscriber::prelude::*;

    #[test]
    fn logging_defaults_and_overrides() {
        for (verbose, directives, werx_info, werx_debug, other_info, other_debug, other_warn) in [
            (false, None, true, false, false, false, true),
            (false, Some(""), true, false, false, false, true),
            (false, Some("  "), true, false, false, false, true),
            (true, None, true, true, true, true, true),
            (true, Some(""), true, true, true, true, true),
            (false, Some("debug"), true, true, true, true, true),
            (true, Some("warn"), false, false, false, false, true),
            (
                false,
                Some("error,werx=debug"),
                true,
                true,
                false,
                false,
                false,
            ),
        ] {
            let subscriber =
                tracing_subscriber::registry().with(logging_filter(verbose, directives));
            tracing::subscriber::with_default(subscriber, || {
                assert_eq!(
                    tracing::enabled!(target: "werx", tracing::Level::INFO),
                    werx_info
                );
                assert_eq!(
                    tracing::enabled!(target: "werx::project", tracing::Level::INFO),
                    werx_info
                );
                assert_eq!(
                    tracing::enabled!(target: "werx::project", tracing::Level::DEBUG),
                    werx_debug
                );
                assert_eq!(
                    tracing::enabled!(target: "jj_lib", tracing::Level::INFO),
                    other_info
                );
                assert_eq!(
                    tracing::enabled!(target: "jj_lib", tracing::Level::DEBUG),
                    other_debug
                );
                assert_eq!(
                    tracing::enabled!(target: "jj_lib", tracing::Level::WARN),
                    other_warn
                );
            });
        }
    }
}
