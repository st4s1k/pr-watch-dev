use super::GcpError;
use crate::cmds::files;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const SSH_USER: &str = "prw";
pub const SSH_BIN: &str = "/usr/bin/ssh";
pub const SSH_KEYGEN_BIN: &str = "/usr/bin/ssh-keygen";
pub const SSH_DIR_NAME: &str = "gcp-ssh";
pub const SSH_READY_TRIES: u32 = 20;
pub const SSH_READY_POLL_SECS: u64 = 3;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SshPaths {
    pub dir: PathBuf,
    pub private_key: PathBuf,
    pub public_key: PathBuf,
    pub known_hosts: PathBuf,
    pub control_path: PathBuf,
}

impl SshPaths {
    pub fn in_state(state_dir: &Path) -> Self {
        let dir = state_dir.join(SSH_DIR_NAME);
        Self {
            private_key: dir.join("id_ed25519"),
            public_key: dir.join("id_ed25519.pub"),
            known_hosts: dir.join("known_hosts"),
            control_path: dir.join("ctrl-%r@%h:%p"),
            dir,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SshOutput {
    pub status: i32,
    pub stdout: String,
    pub stderr: String,
}

pub trait SshTransport: Send + Sync {
    fn ensure_keypair(&self, paths: &SshPaths) -> Result<String, GcpError>;
    fn exec(&self, paths: &SshPaths, host: &str, remote_cmd: &str) -> Result<SshOutput, GcpError>;
    fn exec_with_stdin(
        &self,
        paths: &SshPaths,
        host: &str,
        remote_cmd: &str,
        stdin_bytes: &[u8],
    ) -> Result<SshOutput, GcpError>;
}

pub struct SystemSsh;

impl SystemSsh {
    pub fn build_ssh_args(paths: &SshPaths, host: &str, remote_cmd: Option<&str>) -> Vec<String> {
        let mut args = vec![
            "-o".to_string(),
            "StrictHostKeyChecking=yes".to_string(),
            "-o".to_string(),
            format!("UserKnownHostsFile={}", paths.known_hosts.display()),
            "-o".to_string(),
            "ForwardAgent=no".to_string(),
            "-o".to_string(),
            "ControlMaster=auto".to_string(),
            "-o".to_string(),
            "ControlPersist=10m".to_string(),
            "-o".to_string(),
            format!("ControlPath={}", paths.control_path.display()),
            "-o".to_string(),
            "BatchMode=yes".to_string(),
            "-o".to_string(),
            "ConnectTimeout=15".to_string(),
            "-i".to_string(),
            paths.private_key.display().to_string(),
            format!("{SSH_USER}@{host}"),
        ];
        if let Some(cmd) = remote_cmd {
            args.push(cmd.to_string());
        }
        args
    }

    pub fn git_ssh_command(paths: &SshPaths) -> String {
        let known = shell_quote(&paths.known_hosts.display().to_string());
        let ctrl = shell_quote(&paths.control_path.display().to_string());
        let key = shell_quote(&paths.private_key.display().to_string());
        format!(
            "{SSH_BIN} -o StrictHostKeyChecking=yes -o UserKnownHostsFile={known} -o ForwardAgent=no -o ControlMaster=auto -o ControlPersist=10m -o ControlPath={ctrl} -o BatchMode=yes -o ConnectTimeout=15 -i {key}"
        )
    }

    pub fn parse_ed25519_host_key(serial_output: &str) -> Option<String> {
        for line in serial_output.lines() {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("PRW-HOST-KEY:") {
                if let Some(key) = extract_ed25519_tokens(rest) {
                    return Some(key);
                }
            }
        }
        for line in serial_output.lines() {
            if let Some(key) = extract_ed25519_tokens(line) {
                return Some(key);
            }
        }
        None
    }

    pub fn write_known_hosts(
        known_hosts_path: &Path,
        host: &str,
        ed25519_pub_key: &str,
    ) -> Result<(), GcpError> {
        let host = host.trim();
        let key = extract_ed25519_tokens(ed25519_pub_key)
            .ok_or_else(|| GcpError::Ssh("invalid Ed25519 host key".to_string()))?;
        if host.is_empty() || host.chars().any(char::is_whitespace) {
            return Err(GcpError::Ssh("invalid SSH host".to_string()));
        }
        if let Some(parent) = known_hosts_path.parent() {
            fs::create_dir_all(parent)?;
            set_mode(parent, 0o700)?;
        }
        let content = format!("{host} {key}\n");
        files::put_unique(known_hosts_path, &content)
            .map_err(|err| GcpError::Ssh(err.to_string()))?;
        set_mode(known_hosts_path, 0o600)?;
        Ok(())
    }

    pub fn push_git_ref(
        repo: &Path,
        ssh_cmd: &str,
        remote_url: &str,
        sha: &str,
        branch: &str,
    ) -> Result<(), GcpError> {
        let refspec = format!("{sha}:refs/heads/{branch}");
        let out = Command::new("git")
            .current_dir(repo)
            .env("GIT_SSH_COMMAND", ssh_cmd)
            .args(["push", "-q", "--force", remote_url, &refspec])
            .output()?;
        if out.status.success() {
            Ok(())
        } else {
            Err(GcpError::Ssh(
                String::from_utf8_lossy(&out.stderr).trim().to_string(),
            ))
        }
    }

    pub fn wait_ready(
        ssh: &dyn SshTransport,
        paths: &SshPaths,
        ip: &str,
        sleep: &dyn Fn(u64),
        stop: &dyn Fn() -> bool,
    ) -> Result<(), GcpError> {
        let mut last_err = String::new();
        for attempt in 0..SSH_READY_TRIES {
            if stop() {
                return Err(GcpError::Preempted(
                    "check cancelled while waiting for SSH".to_string(),
                ));
            }
            match ssh.exec(paths, ip, "true") {
                Ok(out) if out.status == 0 => return Ok(()),
                Ok(out) => {
                    let detail = out.stderr.trim();
                    last_err = if detail.is_empty() {
                        format!("exit {}", out.status)
                    } else {
                        detail.to_string()
                    };
                }
                Err(err) => {
                    last_err = err.to_string();
                }
            }
            if attempt + 1 < SSH_READY_TRIES {
                if stop() {
                    return Err(GcpError::Preempted(
                        "check cancelled while waiting for SSH".to_string(),
                    ));
                }
                sleep(SSH_READY_POLL_SECS);
            }
        }
        Err(GcpError::Ssh(format!(
            "GCP VM SSH on {ip} did not become ready in time ({last_err})"
        )))
    }
}

impl SshTransport for SystemSsh {
    fn ensure_keypair(&self, paths: &SshPaths) -> Result<String, GcpError> {
        fs::create_dir_all(&paths.dir)?;
        set_mode(&paths.dir, 0o700)?;
        if !paths.private_key.is_file() || !paths.public_key.is_file() {
            for key in [&paths.private_key, &paths.public_key] {
                if let Err(err) = fs::remove_file(key) {
                    if err.kind() != std::io::ErrorKind::NotFound {
                        eprintln!("gcp-ssh: could not remove {}: {err}", key.display());
                    }
                }
            }
            let out = Command::new(SSH_KEYGEN_BIN)
                .args([
                    "-t",
                    "ed25519",
                    "-N",
                    "",
                    "-f",
                    &paths.private_key.display().to_string(),
                    "-C",
                    "prw-dev-gcp",
                ])
                .stdin(Stdio::null())
                .output()?;
            if !out.status.success() {
                return Err(GcpError::Ssh(
                    String::from_utf8_lossy(&out.stderr).trim().to_string(),
                ));
            }
        }
        set_mode(&paths.private_key, 0o600)?;
        let pub_key = fs::read_to_string(&paths.public_key)?.trim().to_string();
        if extract_ed25519_tokens(&pub_key).is_none() {
            return Err(GcpError::Ssh(
                "generated SSH public key is not Ed25519".to_string(),
            ));
        }
        Ok(pub_key)
    }

    fn exec(&self, paths: &SshPaths, host: &str, remote_cmd: &str) -> Result<SshOutput, GcpError> {
        let args = Self::build_ssh_args(paths, host, Some(remote_cmd));
        let out = Command::new(SSH_BIN)
            .args(&args)
            .stdin(Stdio::null())
            .output()?;
        Ok(SshOutput {
            status: out.status.code().unwrap_or(255),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        })
    }

    fn exec_with_stdin(
        &self,
        paths: &SshPaths,
        host: &str,
        remote_cmd: &str,
        stdin_bytes: &[u8],
    ) -> Result<SshOutput, GcpError> {
        use std::io::Write as _;
        let args = Self::build_ssh_args(paths, host, Some(remote_cmd));
        let mut child = Command::new(SSH_BIN)
            .args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(stdin_bytes)?;
        }
        let out = child.wait_with_output()?;
        Ok(SshOutput {
            status: out.status.code().unwrap_or(255),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        })
    }
}

fn extract_ed25519_tokens(line: &str) -> Option<String> {
    let at = line.find("ssh-ed25519 ")?;
    let rest = &line[at..];
    let mut parts = rest.split_whitespace();
    let kind = parts.next()?;
    let key = parts.next()?;
    let valid_b64 = key.len() >= 32
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='));
    (kind == "ssh-ed25519" && valid_b64).then(|| format!("{kind} {key}"))
}

fn shell_quote(raw: &str) -> String {
    format!("'{}'", raw.replace('\'', "'\\''"))
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) -> Result<(), GcpError> {
    use std::os::unix::fs::PermissionsExt as _;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
    Ok(())
}

#[cfg(not(unix))]
fn set_mode(_path: &Path, _mode: u32) -> Result<(), GcpError> {
    Ok(())
}
