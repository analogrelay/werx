use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{
    env, fs,
    path::{Path, PathBuf},
};

#[derive(Default, Deserialize)]
struct FileConfig {
    werx_dir: Option<PathBuf>,
    #[serde(default)]
    zellij: ZellijConfig,
}
#[derive(Default, Deserialize)]
struct ZellijConfig {
    command: Option<PathBuf>,
}

pub(crate) struct Config {
    pub(crate) werx_dir: PathBuf,
    pub(crate) zellij_command: PathBuf,
}
impl Config {
    pub(crate) fn load() -> Result<Self> {
        Self::resolve(
            env::var_os("WERX_DIR").map(PathBuf::from),
            env::var_os("HOME").map(PathBuf::from).as_deref(),
        )
    }
    pub(crate) fn load_in(cwd: &Path, root: &Path) -> Result<Self> {
        Self::resolve_in(
            Some(root.to_owned()),
            env::var_os("HOME").map(PathBuf::from).as_deref(),
            cwd,
        )
    }
    fn resolve(override_dir: Option<PathBuf>, home: Option<&Path>) -> Result<Self> {
        Self::resolve_in(override_dir, home, &env::current_dir()?)
    }
    fn resolve_in(override_dir: Option<PathBuf>, home: Option<&Path>, cwd: &Path) -> Result<Self> {
        let layers = Layers::resolve(override_dir, home, cwd, None)?;
        let config: FileConfig = layers.values.try_into()?;
        let werx_dir = layers.root;
        let zellij_command = match config.zellij.command {
            None => PathBuf::from("zellij"),
            Some(path) => {
                let path = expand_home(&path, home)?;
                ensure!(
                    path.is_absolute(),
                    "zellij.command must be an absolute executable path"
                );
                path
            }
        };
        Ok(Self {
            werx_dir,
            zellij_command,
        })
    }
}
fn expand_home(path: &Path, home: Option<&Path>) -> Result<PathBuf> {
    if path == Path::new("~") {
        Ok(home.context("HOME is required to expand ~")?.to_owned())
    } else if let Ok(suffix) = path.strip_prefix("~/") {
        Ok(home.context("HOME is required to expand ~")?.join(suffix))
    } else {
        Ok(path.to_owned())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn configuration_precedence_and_validation() -> Result<()> {
        let home = tempfile::tempdir()?;
        assert_eq!(
            Config::resolve(None, Some(home.path()))?.werx_dir,
            home.path().join("work")
        );
        fs::create_dir_all(home.path().join(".config/werx"))?;
        let path = home.path().join(".config/werx/config.toml");
        fs::write(
            &path,
            "werx_dir = '~/projects'\n[zellij]\ncommand = '~/tools/my zellij'\n",
        )?;
        let config = Config::resolve(Some("override".into()), Some(home.path()))?;
        assert_eq!(config.werx_dir, env::current_dir()?.join("override"));
        assert_eq!(config.zellij_command, home.path().join("tools/my zellij"));
        assert_eq!(
            Config::resolve(None, Some(home.path()))?.werx_dir,
            home.path().join("projects")
        );
        for text in [
            "invalid TOML",
            "[zellij]\ncommand = 7",
            "[zellij]\ncommand = 'relative'",
            "[zellij]\ncommand = ''",
        ] {
            fs::write(&path, text)?;
            assert!(Config::resolve(Some("override".into()), Some(home.path())).is_err());
        }
        assert!(Config::resolve(Some(PathBuf::new()), None).is_err());
        Ok(())
    }
}

#[derive(Debug, clap::Args)]
#[group(multiple = false)]
pub(crate) struct Scope {
    /// Edit the user configuration
    #[arg(long)]
    global: bool,
    /// Edit the Werx directory configuration
    #[arg(long)]
    directory: bool,
    /// Select a project by name (defaults to the current project)
    #[arg(long, num_args = 0..=1)]
    project: Option<Option<String>>,
}

#[derive(Debug, clap::Subcommand)]
pub(crate) enum Command {
    /// Set a setting in the selected scope (project by default)
    Set {
        key: String,
        value: String,
        #[command(flatten)]
        scope: Scope,
    },
    /// Remove a setting from the selected scope (project by default)
    Remove {
        key: String,
        #[command(flatten)]
        scope: Scope,
    },
    /// List effective settings and the source of each value
    List {
        #[arg(long)]
        project: Option<String>,
    },
}

struct Layers {
    root: PathBuf,
    project: Option<PathBuf>,
    values: toml::Table,
    sources: std::collections::BTreeMap<String, String>,
}

fn read_table(path: &Path) -> Result<toml::Table> {
    match fs::read_to_string(path) {
        Ok(text) => toml::from_str(&text)
            .with_context(|| format!("Invalid configuration: {}", path.display())),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(toml::Table::new()),
        Err(err) => Err(err).with_context(|| format!("Could not read {}", path.display())),
    }
}

fn flatten(
    table: &toml::Table,
    prefix: &str,
    output: &mut std::collections::BTreeMap<String, toml::Value>,
) {
    for (key, value) in table {
        let key = if prefix.is_empty() {
            key.clone()
        } else {
            format!("{prefix}.{key}")
        };
        if let toml::Value::Table(table) = value {
            flatten(table, &key, output);
        } else {
            output.insert(key, value.clone());
        }
    }
}

fn put(table: &mut toml::Table, parts: &[&str], value: Option<toml::Value>) -> Result<()> {
    let key = parts[0];
    if parts.len() == 1 {
        if let Some(value) = value {
            table.insert(key.to_owned(), value);
        } else {
            table.remove(key);
        }
    } else {
        if value.is_none() && !table.contains_key(key) {
            return Ok(());
        }
        let child = table
            .entry(key)
            .or_insert_with(|| toml::Value::Table(toml::Table::new()));
        let child = child
            .as_table_mut()
            .context("Setting conflicts with an existing scalar value")?;
        put(child, &parts[1..], value)?;
        if child.is_empty() {
            table.remove(key);
        }
    }
    Ok(())
}

impl Layers {
    fn resolve(
        override_dir: Option<PathBuf>,
        home: Option<&Path>,
        cwd: &Path,
        project_name: Option<&str>,
    ) -> Result<Self> {
        let global_path = home.map(|home| home.join(".config/werx/config.toml"));
        let global = global_path
            .as_deref()
            .map(read_table)
            .transpose()?
            .unwrap_or_default();
        let global_config: FileConfig = global.clone().try_into()?;
        let root = override_dir
            .clone()
            .or(global_config.werx_dir.clone())
            .map(Ok)
            .unwrap_or_else(|| {
                Ok::<_, anyhow::Error>(
                    home.context("HOME is required when werx_dir is unset")?
                        .join("work"),
                )
            })?;
        ensure!(!root.as_os_str().is_empty(), "werx_dir must not be empty");
        let root = expand_home(&root, home)?;
        let root = if root.is_absolute() {
            root
        } else {
            cwd.join(root)
        };
        let canonical_root = root.canonicalize().unwrap_or(root.clone());
        let canonical_cwd = cwd.canonicalize().unwrap_or(cwd.to_owned());
        let project = if let Some(name) = project_name {
            ensure!(
                !name.is_empty()
                    && !name.starts_with('.')
                    && !name.contains(['/', '\\'])
                    && name != "werx.toml",
                "Invalid project name"
            );
            let path = root.join(name);
            ensure!(path.join(".werx.toml").is_file(), "Unknown project: {name}");
            Some(path)
        } else {
            canonical_cwd
                .strip_prefix(&canonical_root)
                .ok()
                .and_then(|relative| relative.components().next())
                .map(|name| root.join(name.as_os_str()))
                .filter(|path| path.join(".werx.toml").is_file())
        };
        let mut result = Self {
            root,
            project,
            values: toml::Table::new(),
            sources: Default::default(),
        };

        if let Some(path) = global_path {
            result.apply(global, &path.display().to_string())?;
        }
        let directory_path = result.root.join("werx.toml");
        result.apply(
            read_table(&directory_path)?,
            &directory_path.display().to_string(),
        )?;
        if let Some(project) = &result.project {
            let path = project.join(".werx.toml");
            result.apply(read_table(&path)?, &path.display().to_string())?;
        }
        let root_source = if override_dir.is_some() {
            "WERX_DIR".to_owned()
        } else if global_config.werx_dir.is_some() {
            home.unwrap()
                .join(".config/werx/config.toml")
                .display()
                .to_string()
        } else {
            "default".to_owned()
        };
        result.values.insert(
            "werx_dir".into(),
            toml::Value::String(result.root.display().to_string()),
        );
        result.sources.insert("werx_dir".into(), root_source);
        Ok(result)
    }
    fn apply(&mut self, table: toml::Table, source: &str) -> Result<()> {
        let mut flat = std::collections::BTreeMap::new();
        flatten(&table, "", &mut flat);
        for (key, value) in flat {
            put(
                &mut self.values,
                &key.split('.').collect::<Vec<_>>(),
                Some(value),
            )?;
            self.sources.insert(key, source.to_owned());
        }
        Ok(())
    }
}

pub(crate) fn run(command: Command) -> Result<()> {
    let home = env::var_os("HOME").map(PathBuf::from);
    let cwd = env::current_dir()?;
    let project = match &command {
        Command::List { project } => project.as_deref(),
        Command::Set { scope, .. } | Command::Remove { scope, .. } => {
            scope.project.as_ref().and_then(|name| name.as_deref())
        }
    };
    let layers = Layers::resolve(
        env::var_os("WERX_DIR").map(PathBuf::from),
        home.as_deref(),
        &cwd,
        project,
    )?;
    let (key, value, scope) = match command {
        Command::List { .. } => {
            let mut flat = std::collections::BTreeMap::new();
            flatten(&layers.values, "", &mut flat);
            if !flat.contains_key("zellij.command") {
                println!("zellij.command = \"zellij\"\tdefault");
            }
            for (key, value) in flat {
                println!("{key} = {value}\t{}", layers.sources[&key]);
            }
            return Ok(());
        }
        Command::Set { key, value, scope } => (key, Some(value), scope),
        Command::Remove { key, scope } => (key, None, scope),
    };
    let parts = key.split('.').collect::<Vec<_>>();
    ensure!(
        parts.iter().all(|part| !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')),
        "Expected a dotted setting name"
    );
    ensure!(
        key != "werx_dir" || scope.global,
        "werx_dir must be configured with --global (or WERX_DIR)"
    );
    let path = if scope.global {
        home.as_deref()
            .context("HOME is required for --global")?
            .join(".config/werx/config.toml")
    } else if scope.directory {
        layers.root.join("werx.toml")
    } else {
        layers
            .project
            .context("No current project; use --project NAME, --directory, or --global")?
            .join(".werx.toml")
    };
    let mut table = read_table(&path)?;
    let value = value.map(|text| {
        toml::from_str::<toml::Table>(&format!("value = {text}"))
            .ok()
            .and_then(|mut table| table.remove("value"))
            .unwrap_or(toml::Value::String(text))
    });
    put(&mut table, &parts, value)?;
    let config: FileConfig = table.clone().try_into().context("Invalid setting value")?;
    if let Some(command) = config.zellij.command {
        ensure!(
            expand_home(&command, home.as_deref())?.is_absolute(),
            "zellij.command must be an absolute executable path"
        );
    }
    if let Some(root) = config.werx_dir {
        ensure!(!root.as_os_str().is_empty(), "werx_dir must not be empty");
    }
    fs::create_dir_all(path.parent().unwrap())?;
    fs::write(&path, toml::to_string_pretty(&table)?)?;
    Ok(())
}
