use jj_lib::{
    config::StackedConfig, default_backend_factories::default_working_copy_factory,
    settings::UserSettings, workspace::Workspace,
};
use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::{Arc, Mutex, MutexGuard},
    thread,
    time::{Duration, Instant},
};

pub fn wait(description: &str, mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if condition() {
            return;
        }
        assert!(Instant::now() < deadline, "Timed out: {description}");
        thread::sleep(Duration::from_millis(50));
    }
}
static TERMINAL_TEST: Mutex<()> = Mutex::new(());

pub struct Fixture {
    _serial: MutexGuard<'static, ()>,
    pub temp: tempfile::TempDir,
    pub root: PathBuf,
    pub home: PathBuf,
}
impl Fixture {
    pub fn new() -> Self {
        Self::with_feature_projects(&["alpha"])
    }
    pub fn with_feature_projects(projects: &[&str]) -> Self {
        let serial = TERMINAL_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let version = Command::new("zellij")
            .arg("--version")
            .output()
            .expect("zellij must already be on PATH; run mise install and mise exec -- cargo test");
        assert!(version.status.success(), "zellij --version failed");
        let temp = tempfile::Builder::new()
            .prefix("wx-")
            .tempdir_in("/tmp")
            .unwrap();
        let root = temp.path().join("work");
        let home = temp.path().join("home");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&home).unwrap();
        fs::write(root.join("werx.toml"), "").unwrap();
        fs::create_dir_all(home.join(".config/zellij")).unwrap();
        fs::write(home.join(".config/zellij/config.kdl"),"default_shell \"/bin/sh\"\ndefault_layout \"compact\"\nweb_server false\nsession_serialization true\nserialization_interval 1\nshow_startup_tips false\nshow_release_notes false\n").unwrap();
        // Recent Zellij versions offer desktop setup on a fresh HOME. Keep this
        // test-only configuration focused on the session flows under test.
        let version_text = String::from_utf8_lossy(&version.stdout);
        let mut parts = version_text.split_whitespace().nth(1).unwrap().split('.');
        let major: u32 = parts.next().unwrap().parse().unwrap();
        let minor: u32 = parts.next().unwrap().parse().unwrap();
        if (major, minor) >= (0, 46) {
            use std::io::Write;
            fs::OpenOptions::new()
                .append(true)
                .open(home.join(".config/zellij/config.kdl"))
                .unwrap()
                .write_all(b"show_setup_screen false\n")
                .unwrap();
        }
        let fixture = Self {
            temp,
            root,
            home,
            _serial: serial,
        };
        let settings =
            UserSettings::from_config_and_home_dir(StackedConfig::with_defaults(), None).unwrap();
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            for project in ["alpha", "beta"] {
                let path = fixture.root.join(project);
                fs::create_dir_all(path.join("default")).unwrap();
                fs::write(path.join(".werx.toml"), "").unwrap();
                let (workspace, repo) = Workspace::init_internal_git(
                    &settings,
                    &path.join("default"),
                    "default".as_ref(),
                    Default::default(),
                )
                .await
                .unwrap();
                if projects.contains(&project) {
                    fs::create_dir(path.join("feature")).unwrap();
                    Workspace::init_workspace_with_existing_repo(
                        &path.join("feature"),
                        workspace.repo_path(),
                        &repo,
                        &*default_working_copy_factory(),
                        "feature".into(),
                        None,
                    )
                    .await
                    .unwrap();
                }
            }
        });
        fixture
    }
    fn environment(&self) -> Vec<(&str, PathBuf)> {
        vec![
            ("HOME", self.home.clone()),
            ("WERX_DIR", self.root.clone()),
            ("XDG_CONFIG_HOME", self.home.join(".config")),
            ("XDG_CACHE_HOME", self.home.join(".cache")),
            ("XDG_DATA_HOME", self.home.join(".local/share")),
            ("XDG_STATE_HOME", self.home.join(".local/state")),
            ("XDG_RUNTIME_DIR", self.temp.path().join("runtime")),
            ("ZELLIJ_SOCKET_DIR", self.temp.path().join("sockets")),
        ]
    }
    pub fn command(&self, program: impl AsRef<std::ffi::OsStr>) -> Command {
        let mut cmd = Command::new(program);
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("ZELLIJ") {
                cmd.env_remove(key);
            }
        }
        for (key, value) in self.environment() {
            fs::create_dir_all(&value).ok();
            cmd.env(key, value);
        }
        cmd.env("TERM", "xterm-256color").current_dir(&self.root);
        cmd
    }
    pub fn run(&self, mut command: Command) -> Output {
        let mut child = command
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdout = child.stdout.take().unwrap();
        let mut stderr = child.stderr.take().unwrap();
        let out = thread::spawn(move || {
            let mut bytes = vec![];
            stdout.read_to_end(&mut bytes).unwrap();
            bytes
        });
        let err = thread::spawn(move || {
            let mut bytes = vec![];
            stderr.read_to_end(&mut bytes).unwrap();
            bytes
        });
        let deadline = Instant::now() + Duration::from_secs(20);
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if Instant::now() >= deadline {
                child.kill().ok();
                panic!("Command timed out: {command:?}")
            }
            thread::sleep(Duration::from_millis(20));
        };
        Output {
            status,
            stdout: out.join().unwrap(),
            stderr: err.join().unwrap(),
        }
    }
    pub fn zellij(&self, args: &[&str]) -> Output {
        let mut c = self.command("zellij");
        c.args(args);
        self.run(c)
    }
    pub fn success(&self, args: &[&str]) -> String {
        let o = self.zellij(args);
        assert!(
            o.status.success(),
            "{args:?}: {} {}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8_lossy(&o.stdout).into_owned()
    }
    pub fn sessions(&self) -> Vec<String> {
        let o = self.zellij(&["list-sessions", "--short", "--no-formatting"]);
        String::from_utf8_lossy(&o.stdout)
            .lines()
            .map(str::to_owned)
            .collect()
    }
    pub fn delete_session(&self, name: &str) {
        self.success(&["--session", name, "action", "save-session"]);
        self.success(&["kill-session", name]);
        wait("session exited before deletion", || {
            self.success(&["list-sessions", "--no-formatting"])
                .lines()
                .any(|line| line.starts_with(&format!("{name} ")) && line.contains("EXITED"))
        });
        self.success(&["delete-session", name]);
    }
    pub fn session_for(&self, project: &str, workspace: &str) -> String {
        let name = format!(
            "w-{}",
            if workspace == "default" {
                project
            } else {
                workspace
            }
        );
        let mut found = None;
        wait("Workplace session", || {
            found = self.sessions().into_iter().find(|n| n == &name);
            found.is_some()
        });
        found.unwrap()
    }
    pub fn pty(&self, program: impl AsRef<std::ffi::OsStr>, args: &[&str], cwd: &Path) -> Pty {
        let pair = native_pty_system()
            .openpty(PtySize {
                rows: 32,
                cols: 120,
                pixel_width: 0,
                pixel_height: 0,
            })
            .unwrap();
        let mut cmd = CommandBuilder::new(program);
        cmd.args(args);
        cmd.cwd(cwd);
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("ZELLIJ") {
                cmd.env_remove(key);
            }
        }
        for (key, value) in self.environment() {
            cmd.env(key, value);
        }
        cmd.env("TERM", "xterm-256color");
        let child = pair.slave.spawn_command(cmd).unwrap();
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader().unwrap();
        let writer = Arc::new(Mutex::new(pair.master.take_writer().unwrap()));
        let response_writer = writer.clone();
        let output = Arc::new(Mutex::new(Vec::new()));
        let copy = output.clone();
        thread::spawn(move || {
            let mut buf = [0; 8192];
            let mut pending = String::new();
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 {
                    break;
                }
                copy.lock().unwrap().extend_from_slice(&buf[..n]);
                pending.push_str(&String::from_utf8_lossy(&buf[..n]));
                while let Some(position) = pending.find("\x1b[6n") {
                    pending.drain(..position + 4);
                    let mut writer = response_writer.lock().unwrap();
                    let _ = writer.write_all(b"\x1b[1;1R");
                    let _ = writer.flush();
                }
                if pending.len() > 128 {
                    pending = pending
                        .chars()
                        .rev()
                        .take(64)
                        .collect::<String>()
                        .chars()
                        .rev()
                        .collect();
                }
            }
        });
        Pty {
            child,
            writer,
            output,
            _master: pair.master,
        }
    }
    pub fn on(&self, query: Option<&str>, cwd: &Path) -> Pty {
        let args = match query {
            Some(q) => vec!["on", q],
            None => vec!["on"],
        };
        self.pty(env!("CARGO_BIN_EXE_werx"), &args, cwd)
    }
    pub fn clients(&self, name: &str) -> String {
        let output = self.zellij(&["--session", name, "action", "list-clients"]);
        let text = String::from_utf8_lossy(&output.stdout);
        if output.status.success() && text.starts_with("CLIENT_ID") {
            text.into_owned()
        } else {
            String::new()
        }
    }
    pub fn attached(&self, name: &str) -> bool {
        self.clients(name).lines().count() > 1
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        // This socket/config namespace belongs exclusively to this fixture.
        for name in self.sessions() {
            let _ = self.zellij(&["delete-session", "--force", &name]);
        }
    }
}
pub struct Pty {
    child: Box<dyn portable_pty::Child + Send + Sync>,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    output: Arc<Mutex<Vec<u8>>>,
    _master: Box<dyn portable_pty::MasterPty + Send>,
}
impl Pty {
    pub fn detach(&mut self) {
        self.send("\u{f}d");
    }
    pub fn send(&mut self, text: &str) {
        let mut writer = self.writer.lock().unwrap();
        writer.write_all(text.as_bytes()).unwrap();
        writer.flush().unwrap();
    }
    pub fn output(&self) -> String {
        String::from_utf8_lossy(&self.output.lock().unwrap()).into_owned()
    }
    pub fn expect(&self, text: &str) {
        wait(
            &format!("PTY output containing {text:?}: {}", self.output()),
            || self.output().contains(text),
        );
    }
    pub fn exit(&mut self) -> u32 {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status.exit_code();
            }
            assert!(
                Instant::now() < deadline,
                "PTY did not exit: {}",
                self.output()
            );
            thread::sleep(Duration::from_millis(50));
        }
    }
}
impl Drop for Pty {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!(
                "PTY failure output: {}",
                self.output()
                    .chars()
                    .rev()
                    .take(6000)
                    .collect::<String>()
                    .chars()
                    .rev()
                    .collect::<String>()
            );
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
