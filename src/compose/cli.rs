use std::collections::HashMap;
use std::path::Path;
use std::path::PathBuf;
use std::process::Stdio;

use anyhow::Context;
use anyhow::Result;
use tokio::process::Command;

use super::discovery;
use super::models::StackLayout;

/// Result of running a compose command.
#[derive(Debug, Clone)]
pub struct ComposeResult {
    pub success: bool,
    #[allow(dead_code)]
    pub stdout: String,
    pub stderr: String,
    pub exit_code: i32,
}

impl ComposeResult {
    /// The line that says what went wrong. Docker Compose prints it last, after the progress.
    fn error_summary(&self) -> String {
        self.stderr
            .lines()
            .map(str::trim)
            .rfind(|line| !line.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("docker compose exited with code {}", self.exit_code))
    }
}

/// Which compose subcommand to run.
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub enum ComposeAction {
    Up { detach: bool, build: bool },
    Down { remove_volumes: bool },
    Pull,
    Restart,
    Stop,
    Start,
    Logs { follow: bool, tail: Option<u32> },
    Ps,
    Config,
}

impl ComposeAction {
    fn to_args(&self) -> Vec<String> {
        match self {
            ComposeAction::Up { detach, build } => {
                let mut args = vec!["up".to_string()];
                if *detach {
                    args.push("-d".to_string());
                }
                if *build {
                    args.push("--build".to_string());
                }
                args
            }
            ComposeAction::Down { remove_volumes } => {
                let mut args = vec!["down".to_string()];
                if *remove_volumes {
                    args.push("-v".to_string());
                }
                args
            }
            ComposeAction::Pull => vec!["pull".to_string()],
            ComposeAction::Restart => vec!["restart".to_string()],
            ComposeAction::Stop => vec!["stop".to_string()],
            ComposeAction::Start => vec!["start".to_string()],
            ComposeAction::Logs { follow, tail } => {
                let mut args = vec!["logs".to_string()];
                if *follow {
                    args.push("-f".to_string());
                }
                if let Some(n) = tail {
                    args.push("--tail".to_string());
                    args.push(n.to_string());
                }
                args
            }
            ComposeAction::Ps => vec!["ps".to_string()],
            ComposeAction::Config => vec!["config".to_string()],
        }
    }
}

/// Find the `docker` binary.
fn find_docker_binary() -> String {
    // Prefer DOCKER_HOST env var's associated binary
    std::env::var("DOCKER_COMPOSE_BIN").unwrap_or_else(|_| "docker".to_string())
}

/// Let a `docker` command use the engine at the URL of a connection.
///
/// `DOCKER_HOST` takes precedence over the Docker context, which would be used otherwise. The URL
/// is adapted so that the command ends up at the same engine as the app, whose Docker client also
/// accepts `http` and `https`, and uses the default port of those if there is none.
fn use_engine(cmd: &mut Command, engine_url: &str) {
    let (scheme, address) = engine_url.split_once("://").unwrap_or(("", engine_url));

    let host = match scheme {
        "tcp" | "http" => format!("tcp://{}", with_port(address, 80)),
        "https" => {
            cmd.env("DOCKER_TLS_VERIFY", "1");
            format!("tcp://{}", with_port(address, 443))
        }
        _ => {
            // These are meant for another engine, and the command fails without the certificates.
            cmd.env_remove("DOCKER_TLS_VERIFY");
            cmd.env_remove("DOCKER_TLS");
            engine_url.to_owned()
        }
    };
    cmd.env("DOCKER_HOST", host);
    cmd.env_remove("DOCKER_CONTEXT");
}

/// Add the port to an address like `host/path` if it has none.
fn with_port(address: &str, port: u16) -> String {
    let (authority, path) = address.split_at(address.find('/').unwrap_or(address.len()));
    // The colons within the brackets of an IPv6 address don't count.
    let host_end = authority.rfind(']').unwrap_or(0);
    if authority[host_end..].contains(':') {
        address.to_owned()
    } else {
        format!("{authority}:{port}{path}")
    }
}

/// Run a `docker compose` command in the directory of a compose file, on the engine at the URL.
///
/// This shells out to the `docker compose` CLI, preserving full compatibility
/// with upstream Docker Compose behavior.
pub async fn run_compose_command(
    engine_url: &str,
    dir: &Path,
    project: Option<&str>,
    action: ComposeAction,
) -> Result<ComposeResult> {
    let docker = find_docker_binary();
    let mut cmd = Command::new(&docker);
    use_engine(&mut cmd, engine_url);

    // Base args: docker compose -p <project> <action>
    cmd.arg("compose");

    if let Some(project) = project {
        cmd.arg("-p").arg(project);
    }

    cmd.args(action.to_args());
    cmd.current_dir(dir);
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());

    log::info!(
        "Running: {} compose {} in {} on {}",
        docker,
        action.to_args().join(" "),
        dir.display(),
        engine_url
    );

    let output = cmd
        .output()
        .await
        .with_context(|| format!("Failed to execute {docker} compose in {}", dir.display()))?;

    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    let exit_code = output.status.code().unwrap_or(-1);

    if !output.status.success() {
        log::warn!("docker compose exited with code {}: {}", exit_code, stderr);
    }

    Ok(ComposeResult {
        success: output.status.success(),
        stdout,
        stderr,
        exit_code,
    })
}

/// Run a `docker compose` command for every compose file of a stack, on the engine at the URL.
///
/// The files of a nested stack are run one by one from their own directory, so that relative paths,
/// `.env` and override files work as usual. They share one project, named after the stack.
///
/// `projects` maps the directories that already have containers to the project of those. It is kept,
/// so that a service that was started by hand can be stopped, and isn't created a second time.
///
/// A failing file doesn't keep the others from being run. The error names all that failed.
pub async fn run_stack_command(
    engine_url: &str,
    stack_path: &Path,
    layout: &StackLayout,
    projects: &HashMap<PathBuf, String>,
    action: ComposeAction,
) -> Result<()> {
    let files = discovery::list_compose_files(stack_path, layout);
    anyhow::ensure!(
        !files.is_empty(),
        "No compose file found in {}",
        stack_path.display()
    );

    let mut errors = Vec::new();
    for file in files {
        let dir = file.parent().unwrap_or(stack_path);
        let project = projects.get(dir).cloned().or_else(|| match layout {
            StackLayout::Flat | StackLayout::Modular => None,
            StackLayout::Nested => nested_project_name(stack_path, &file),
        });

        let result = run_compose_command(engine_url, dir, project.as_deref(), action.clone()).await;
        let error = match result {
            Ok(result) if result.success => continue,
            Ok(result) => result.error_summary(),
            Err(e) => format!("{e:#}"),
        };
        errors.push(match dir.strip_prefix(stack_path) {
            Ok(service) if !service.as_os_str().is_empty() => {
                format!("{}: {error}", service.display())
            }
            _ => error,
        });
    }

    anyhow::ensure!(errors.is_empty(), "{}", errors.join("; "));
    Ok(())
}

/// The project name for a file of a nested stack, or `None` if the file sets one itself.
fn nested_project_name(stack_path: &Path, compose_file: &Path) -> Option<String> {
    let has_name = std::fs::read_to_string(compose_file)
        .ok()
        .and_then(|content| serde_yaml::from_str::<serde_yaml::Value>(&content).ok())
        .is_some_and(|compose| compose.get("name").is_some());
    if has_name {
        return None;
    }

    project_name(stack_path)
}

/// The project name that Docker Compose derives from a directory.
pub(super) fn project_name(stack_path: &Path) -> Option<String> {
    let name: String = stack_path
        .file_name()?
        .to_string_lossy()
        .to_lowercase()
        .chars()
        .filter(|c| matches!(c, 'a'..='z' | '0'..='9' | '_' | '-'))
        .collect();
    let name = name.trim_start_matches(['_', '-']);
    (!name.is_empty()).then(|| name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_nested_project_name() {
        let tmp = tempfile::TempDir::new().unwrap();
        let stack = tmp.path().join("_My Stack.2");
        std::fs::create_dir(&stack).unwrap();
        let file = stack.join("compose.yml");

        std::fs::write(&file, "services: {}").unwrap();
        assert_eq!(
            nested_project_name(&stack, &file).as_deref(),
            Some("mystack2")
        );

        std::fs::write(&file, "name: custom\nservices: {}").unwrap();
        assert_eq!(nested_project_name(&stack, &file), None);
    }

    #[test]
    fn test_use_engine() {
        for (url, host, tls) in [
            (
                "unix:///run/user/1000/podman/podman.sock",
                "unix:///run/user/1000/podman/podman.sock",
                Some(None),
            ),
            ("ssh://me@nas:2222", "ssh://me@nas:2222", Some(None)),
            // Whether these use TLS is up to the environment, as in the app.
            ("tcp://nas:2375", "tcp://nas:2375", None),
            ("http://nas/docker", "tcp://nas:80/docker", None),
            ("http://[::1]", "tcp://[::1]:80", None),
            ("tcp://[::1]:2375", "tcp://[::1]:2375", None),
            ("https://nas", "tcp://nas:443", Some(Some("1"))),
        ] {
            let mut cmd = Command::new("docker");
            use_engine(&mut cmd, url);
            let env: HashMap<_, _> = cmd
                .as_std()
                .get_envs()
                .map(|(key, value)| (key.to_str().unwrap(), value.map(|v| v.to_str().unwrap())))
                .collect();
            assert_eq!(env["DOCKER_HOST"], Some(host));
            assert_eq!(env["DOCKER_CONTEXT"], None);
            assert_eq!(env.get("DOCKER_TLS_VERIFY").copied(), tls, "{url}");
        }
    }

    #[test]
    fn test_error_summary_is_the_last_line() {
        let result = ComposeResult {
            success: false,
            stdout: String::new(),
            stderr: "Container a Creating\nError response from daemon: conflict\n\n".to_owned(),
            exit_code: 1,
        };
        assert_eq!(
            result.error_summary(),
            "Error response from daemon: conflict"
        );
    }
}
