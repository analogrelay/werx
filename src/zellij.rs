use anyhow::{Context, Result, bail, ensure};
use std::{
    path::{Path, PathBuf},
    process::{Command, Output},
    thread,
    time::{Duration, Instant},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SessionState {
    Running,
    Exited,
}
#[derive(Debug)]
pub(crate) struct Session {
    pub(crate) name: String,
    pub(crate) state: SessionState,
}

pub(crate) struct ZellijClient {
    executable: PathBuf,
}
impl ZellijClient {
    pub(crate) fn new(executable: PathBuf) -> Result<Self> {
        let client = Self { executable };
        let output = client.output(&["--version"])?;
        let text = String::from_utf8(output.stdout)?;
        let version = text
            .split_whitespace()
            .nth(1)
            .context("Invalid Zellij version output")?;
        let version = version.split('-').next().unwrap();
        let parts = version
            .split('.')
            .map(str::parse::<u32>)
            .collect::<std::result::Result<Vec<_>, _>>()?;
        ensure!(
            parts.len() == 3 && (parts[0], parts[1], parts[2]) >= (0, 45, 1),
            "Zellij 0.45.1 or newer is required (found {version})"
        );
        for (args, required) in [
            (&["attach", "--help"][..], "--create-background"),
            (&["list-sessions", "--help"][..], "--no-formatting"),
            (
                &["action", "switch-session", "--help"][..],
                "switch-session",
            ),
        ] {
            let output = client.output(args)?;
            ensure!(
                String::from_utf8_lossy(&output.stdout).contains(required),
                "Zellij is missing required capability: {required}"
            );
        }
        Ok(client)
    }
    fn command(&self) -> Command {
        Command::new(&self.executable)
    }
    fn output(&self, args: &[&str]) -> Result<Output> {
        let output = self.command().args(args).output().with_context(|| {
            format!(
                "Could not execute {} (Zellij must be installed and available)",
                self.executable.display()
            )
        })?;
        ensure!(
            output.status.success(),
            "Zellij {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(output)
    }
    pub(crate) fn sessions(&self) -> Result<Vec<Session>> {
        let output = self
            .command()
            .args(["list-sessions", "--no-formatting"])
            .output()
            .context("Could not list Zellij sessions")?;
        let stdout = String::from_utf8(output.stdout)?;
        let stderr = String::from_utf8_lossy(&output.stderr);
        if !output.status.success() {
            if stdout.trim().is_empty() && stderr.trim() == "No active zellij sessions found." {
                return Ok(vec![]);
            }
            bail!("Could not list Zellij sessions: {stderr}{stdout}");
        }
        parse_sessions(&stdout)
    }
    pub(crate) fn create_background(&self, name: &str, root: &Path) -> Result<()> {
        let output = self
            .command()
            .current_dir(root)
            .args(["attach", "--create-background", name])
            .output()
            .context("Could not create Workplace")?;
        ensure!(
            output.status.success(),
            "Could not create Workplace: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if self
                .sessions()?
                .iter()
                .any(|s| s.name == name && s.state == SessionState::Running)
            {
                return Ok(());
            }
            ensure!(
                Instant::now() < deadline,
                "Zellij did not start Workplace {name}"
            );
            thread::sleep(Duration::from_millis(50));
        }
    }
    pub(crate) fn attach(&self, name: &str) -> Result<()> {
        ensure!(
            self.command().args(["attach", name]).status()?.success(),
            "Zellij attachment failed; Workplace remains running"
        );
        Ok(())
    }
    pub(crate) fn switch(&self, name: &str) -> Result<()> {
        let output = self.output(&["action", "switch-session", name])?;
        ensure!(
            output.stderr.is_empty(),
            "Zellij switch failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(())
    }
}
fn parse_sessions(text: &str) -> Result<Vec<Session>> {
    text.lines()
        .filter(|line| !line.is_empty())
        .map(|line| {
            let (name, rest) = line
                .rsplit_once(" [Created ")
                .with_context(|| format!("Unrecognized Zellij session listing: {line}"))?;
            ensure!(
                !name.is_empty() && rest.contains(']'),
                "Invalid Zellij session listing: {line}"
            );
            let state = if rest.ends_with("(EXITED - attach to resurrect)") {
                SessionState::Exited
            } else {
                SessionState::Running
            };
            Ok(Session {
                name: name.into(),
                state,
            })
        })
        .collect()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn session_listing() {
        let sessions=parse_sessions("a session [Created 2s ago] (current)\nother [Created 3s ago] (EXITED - attach to resurrect)\n").unwrap();
        assert_eq!(sessions[0].name, "a session");
        assert_eq!(sessions[0].state, SessionState::Running);
        assert_eq!(sessions[1].state, SessionState::Exited);
        assert!(parse_sessions("unexpected output").is_err());
    }
}
