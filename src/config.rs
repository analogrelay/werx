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
    fn resolve(override_dir: Option<PathBuf>, home: Option<&Path>) -> Result<Self> {
        let config = if let Some(home) = home {
            let path = home.join(".config/werx/config.toml");
            match fs::read_to_string(&path) {
                Ok(text) => toml::from_str::<FileConfig>(&text)
                    .with_context(|| format!("Invalid configuration: {}", path.display()))?,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => FileConfig::default(),
                Err(e) => return Err(e).context("Could not read Werx configuration"),
            }
        } else {
            FileConfig::default()
        };
        let root = match override_dir.or(config.werx_dir) {
            Some(root) => root,
            None => home
                .context("HOME is required when werx_dir is unset")?
                .join("work"),
        };
        ensure!(!root.as_os_str().is_empty(), "werx_dir must not be empty");
        let root = expand_home(&root, home)?;
        let werx_dir = if root.is_absolute() {
            root
        } else {
            env::current_dir()?.join(root)
        };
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
