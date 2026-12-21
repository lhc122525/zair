//! Portions are MIT licensed, see LICENSE-THIRD-PARTY.

use async_trait::async_trait;
use futures::stream::BoxStream;
use tokio::sync::{mpsc, oneshot, watch};
pub use tokio_util::sync::CancellationToken;

pub use proto::*;

#[derive(Debug, thiserror::Error)]
pub enum HarnessError {
    #[error("{}", i18n::t!("harness binary not found: {detail}", detail = .0))]
    NotInstalled(String),
    #[error("{}", missing_agent_message(*.0))]
    AgentMissing(HarnessId),
    #[error("{}", i18n::t!("harness protocol error: {detail}", detail = translated_detail(.0)))]
    Protocol(String),
    #[error(transparent)]
    Discovery(#[from] CatalogFailure),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
}

fn missing_agent_message(agent: HarnessId) -> i18n::SharedString {
    match agent {
        HarnessId::ClaudeCode => i18n::t!(
            "Claude Code isn't installed. Install it, or use OpenCode to connect your own API or a local model."
        ),
        HarnessId::Codex => i18n::t!(
            "Codex isn't installed. Install it, or use OpenCode to connect your own API or a local model."
        ),
        HarnessId::Opencode => i18n::t!("OpenCode isn't installed. Install it and try again."),
        HarnessId::Antigravity => {
            i18n::t!("Antigravity isn't installed. Install the Antigravity CLI and try again.")
        }
        HarnessId::Custom => i18n::t!(
            "No custom model is configured yet. Add one from the new chat menu to talk to any OpenAI-compatible API."
        ),
        HarnessId::CustomAcp => i18n::t!(
            "This agent's command isn't on PATH. Open the agent registry and set its command to a full path."
        ),
    }
}

impl HarnessError {
    pub(crate) fn agent_missing(agent: HarnessId, searched: &str) -> Self {
        log::info!("{agent:?} executable not found: {searched}");
        Self::AgentMissing(agent)
    }
}

/// The official installer command for the current platform, if one is known to
/// work unattended. Antigravity has no scripted installer, so it gets none.
pub fn install_command(agent: HarnessId) -> Option<&'static str> {
    match agent {
        HarnessId::ClaudeCode => Some(if cfg!(windows) {
            "irm https://claude.ai/install.ps1 | iex"
        } else {
            "curl -fsSL https://claude.ai/install.sh | bash"
        }),
        HarnessId::Codex => Some("npm install -g @openai/codex"),
        HarnessId::Opencode => Some(if cfg!(windows) {
            "npm install -g opencode-ai"
        } else {
            "curl -fsSL https://opencode.ai/install | bash"
        }),
        HarnessId::Antigravity | HarnessId::Custom | HarnessId::CustomAcp => None,
    }
}

/// Where the agent's own installation instructions live.
pub fn install_docs(agent: HarnessId) -> Option<&'static str> {
    match agent {
        HarnessId::ClaudeCode => Some("https://code.claude.com/docs/en/setup"),
        HarnessId::Codex => Some("https://developers.openai.com/codex/cli/"),
        HarnessId::Opencode => Some("https://opencode.ai/docs/installation"),
        HarnessId::Antigravity => Some("https://antigravity.google"),
        HarnessId::Custom | HarnessId::CustomAcp => None,
    }
}

/// Proxy variables for install downloads, for the "install via proxy" action.
/// Terminal sessions on Windows don't inherit the system proxy, so the
/// installers fail to reach the download servers on networks that need one;
/// other platforms rely on the shell session's own proxy environment.
pub fn install_proxy_env() -> Vec<(String, String)> {
    #[cfg(windows)]
    {
        windows_proxy_env()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

#[cfg(windows)]
fn windows_proxy_env() -> Vec<(String, String)> {
    use std::net::{TcpStream, ToSocketAddrs};
    use std::time::Duration;

    // The registry's system proxy first — its address survives even after the
    // toggle is turned off. Then the default mixed ports of the popular proxy
    // tools, for setups that never enabled the system proxy. A TCP connect
    // picks whichever is actually alive, so stale addresses and machines
    // without a proxy stay untouched.
    let mut candidates = Vec::new();
    if let Ok(settings) = windows_registry::CURRENT_USER
        .open("Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings")
        && let Ok(server) = settings.get_string("ProxyServer")
    {
        candidates.push(proxy_server_address(&server));
    }
    candidates.extend(
        ["127.0.0.1:7897", "127.0.0.1:7890", "127.0.0.1:10809"]
            .into_iter()
            .map(str::to_owned),
    );
    let Some(proxy) = candidates.iter().find_map(|address| {
        let socket = address.to_socket_addrs().ok()?.next()?;
        TcpStream::connect_timeout(&socket, Duration::from_millis(200)).ok()?;
        Some(format!("http://{address}"))
    }) else {
        return Vec::new();
    };
    // Chinese registry mirrors are reachable directly, and the proxy's routing
    // rules often kill those CONNECT handshakes, so exclude them (npm's
    // npmmirror is the common case).
    const NO_PROXY_HOSTS: &str = "npmmirror.com,.taobao.org,.cnpmjs.org";
    // Don't override variables the session already provides.
    let unset = |name: &str| {
        std::env::var_os(name).is_none() && std::env::var_os(name.to_lowercase()).is_none()
    };
    ["HTTP_PROXY", "HTTPS_PROXY"]
        .into_iter()
        .filter(|name| unset(name))
        .map(|name| (name.to_string(), proxy.clone()))
        .chain(
            ["NO_PROXY", "no_proxy"]
                .into_iter()
                .filter(|name| unset(name))
                .map(|name| (name.to_string(), NO_PROXY_HOSTS.to_string())),
        )
        .collect()
}

/// `ProxyServer` is either `host:port` or per-protocol `http=…;https=…`.
#[cfg(windows)]
fn proxy_server_address(server: &str) -> String {
    server
        .split(';')
        .filter_map(|entry| entry.split_once('='))
        .find(|(protocol, _)| matches!(*protocol, "http" | "https"))
        .map(|(_, address)| address)
        .unwrap_or(server)
        .trim()
        .to_owned()
}

fn translated_detail(detail: &str) -> i18n::SharedString {
    i18n::lookup(detail).unwrap_or_else(|| detail.to_owned().into())
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TurnSettings {
    pub model: Option<String>,
    pub reasoning: Option<ReasoningLevel>,
    pub model_options: serde_json::Map<String, serde_json::Value>,
}

pub struct SteerMessage {
    pub prompt: String,
    pub message_id: Option<String>,
    /// Absolute image file paths.
    pub attachments: Vec<String>,
    pub skills: Vec<SkillRef>,
    /// Set when the settings changed since the run started; they apply from the next turn on.
    pub settings: Option<TurnSettings>,
}

pub enum Steer {
    Message(SteerMessage),
    /// Stops the running turn only. The sender fires just before its `Done` if the run goes on.
    StopTurn(oneshot::Sender<()>),
}

pub(crate) fn acknowledge_stop(stop: &mut Option<oneshot::Sender<()>>) {
    if let Some(stop) = stop.take()
        && stop.send(()).is_err()
    {
        log::debug!("nothing waited for the turn stop to land");
    }
}

/// False once the kill timer may have signalled the agent: the run is then ending, not stopped.
pub(crate) fn confirm_stop(
    stop: &mut Option<oneshot::Sender<()>>,
    kill_starts_at: Option<tokio::time::Instant>,
    escalation: &mut Option<tokio::task::JoinHandle<()>>,
) -> bool {
    if !kill_starts_at.is_some_and(|kill_starts_at| tokio::time::Instant::now() < kill_starts_at) {
        return false;
    }
    if let Some(escalation) = escalation.take() {
        escalation.abort();
    }
    acknowledge_stop(stop);
    true
}

pub struct RunControls {
    pub request_input: Box<
        dyn Fn(Vec<UserInputQuestion>) -> oneshot::Receiver<Vec<UserInputAnswer>> + Send + Sync,
    >,
    pub steering: mpsc::Receiver<Steer>,
    pub interrupt: CancellationToken,
    /// Permission mode changes made while the run is going.
    pub permission: watch::Receiver<PermissionMode>,
}

#[derive(Clone, Debug)]
pub struct ModelCatalog {
    pub models: Vec<Model>,
    pub source: &'static str,
}

#[derive(Clone, Debug)]
pub struct ModelContext {
    pub hash: String,
    pub binary_path: std::path::PathBuf,
    pub binary_version: Option<String>,
}

#[async_trait]
pub trait Harness: Send + Sync {
    fn id(&self) -> HarnessId;
    fn display_name(&self) -> &str;
    fn supports_steering(&self) -> bool;
    fn steering_mode(&self) -> SteeringMode;
    fn reasoning_levels(&self) -> &[ReasoningLevel];
    /// Whether `Steer::StopTurn` ends a turn without ending the run.
    fn stops_turn_in_place(&self) -> bool {
        false
    }
    /// Whether a running agent can switch from `before` to `after` without a restart.
    fn applies_settings_live(&self, _before: &TurnSettings, _after: &TurnSettings) -> bool {
        false
    }
    /// The app is quitting, so helper processes that outlive a closed stdin must be killed now.
    fn app_quitting(&self) {}
    fn installed(&self) -> bool {
        true
    }
    fn executable_path(&self) -> Option<std::path::PathBuf> {
        None
    }
    fn update_args(&self) -> &'static [&'static str] {
        &[]
    }
    async fn models(&self) -> Result<Vec<Model>, HarnessError>;
    fn model_context(&self) -> Result<Option<ModelContext>, HarnessError> {
        Ok(None)
    }
    fn fallback_models(&self) -> Vec<Model> {
        Vec::new()
    }
    async fn model_catalog(&self, _force: bool) -> Result<ModelCatalog, HarnessError> {
        self.models().await.map(|models| ModelCatalog {
            models,
            source: "live",
        })
    }

    async fn commands(&self, _cwd: &std::path::Path) -> Result<Vec<SlashCommand>, HarnessError> {
        Ok(Vec::new())
    }

    async fn skills(&self, _cwd: &std::path::Path) -> Result<Vec<Skill>, HarnessError> {
        Ok(Vec::new())
    }

    /// Chats saved for `cwd` by the agent's own app, newest first.
    async fn external_sessions(
        &self,
        _cwd: &std::path::Path,
    ) -> Result<Vec<ExternalSession>, HarnessError> {
        Ok(Vec::new())
    }

    /// A saved chat replayed as events, with the user's prompts as `UserMessage`.
    async fn external_history(
        &self,
        _cwd: &std::path::Path,
        _session_id: &str,
    ) -> Result<Vec<AgentEvent>, HarnessError> {
        Ok(Vec::new())
    }

    async fn run(
        &self,
        request: RunRequest,
        controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError>;
}

pub mod accounts;
pub mod acp;
pub mod antigravity;
mod catalog;
mod catalog_failure;
pub use catalog_failure::{CatalogFailure, CatalogFailureCode};
pub mod claude;
pub mod codex;
pub mod custom;
pub(crate) mod executable;
pub(crate) mod jsonrpc;
pub mod mcp;
mod model_context;
pub mod opencode;
pub mod process;
mod proto;
pub mod registry;
pub mod update;
pub mod usage;
pub mod view;

pub fn leading_command(text: &str) -> Option<(&str, &str)> {
    let trimmed = text.trim_start_matches([' ', '\t', '\r', '\n']);
    let indent = text[..text.len() - trimmed.len()]
        .rsplit(['\n', '\r'])
        .next()
        .unwrap_or_default();
    if indent.contains('\t') || indent.len() >= 4 {
        return None;
    }
    let rest = trimmed.strip_prefix('/')?;
    let mut parts = rest.splitn(2, char::is_whitespace);
    let name = parts.next().filter(|name| !name.is_empty())?;
    Some((name, parts.next().unwrap_or_default().trim()))
}

/// npm-shim CLIs are `#!/usr/bin/env node` scripts whose `node` sits beside them.
pub fn compose_child_path(cmd: &mut process::Command, exe: &std::path::Path) {
    compose_path(
        cmd.as_std_mut(),
        exe.parent().filter(|d| !d.as_os_str().is_empty()),
    );
}

fn compose_path<'a>(
    cmd: &mut std::process::Command,
    executable_dir: impl IntoIterator<Item = &'a std::path::Path>,
) {
    let mut paths: Vec<std::path::PathBuf> = Vec::new();
    for dir in executable_dir {
        paths.push(dir.to_path_buf());
    }
    if let Some(path) = std::env::var_os("PATH") {
        paths.extend(std::env::split_paths(&path));
    }
    let mut seen = std::collections::HashSet::new();
    paths.retain(|p| !p.as_os_str().is_empty() && seen.insert(p.clone()));
    if let Ok(joined) = std::env::join_paths(paths) {
        cmd.env("PATH", joined);
    }
}

#[derive(Clone, Default)]
pub(crate) struct StderrTail(std::sync::Arc<std::sync::Mutex<std::collections::VecDeque<String>>>);

impl StderrTail {
    const KEEP_LINES: usize = 6;
    const KEEP_BYTES: usize = 700;

    pub(crate) fn push(&self, line: &str) {
        let line = line.trim();
        if line.is_empty() {
            return;
        }
        let mut tail = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        tail.push_back(line.chars().take(Self::KEEP_BYTES).collect());
        while tail.len() > Self::KEEP_LINES {
            tail.pop_front();
        }
    }

    pub(crate) fn snapshot(&self) -> Option<String> {
        let tail = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if tail.is_empty() {
            return None;
        }
        let mut joined = tail.iter().cloned().collect::<Vec<_>>().join("\n");
        let mut start = joined.len().saturating_sub(Self::KEEP_BYTES * 2);
        while !joined.is_char_boundary(start) {
            start += 1;
        }
        joined.drain(..start);
        Some(joined)
    }
}

pub(crate) fn describe_exit(status: Option<std::process::ExitStatus>) -> String {
    let Some(status) = status else {
        return i18n::t!("still running").to_string();
    };
    if let Some(code) = status.code() {
        return i18n::t!("exit code {code}", code = code).to_string();
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return i18n::t!("killed by signal {signal}", signal = signal).to_string();
        }
    }
    i18n::t!("unknown exit").to_string()
}

fn redact_secrets(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let markers = ["bearer ", "basic ", "sk-", "ghp_", "xox", "api_key="];
    let mut result = String::new();
    let mut offset = 0;
    while let Some((start, marker)) = markers
        .iter()
        .filter_map(|marker| {
            lower[offset..]
                .find(marker)
                .map(|at| (offset + at, *marker))
        })
        .min_by_key(|(at, _)| *at)
    {
        let credential = if marker.ends_with(' ') || marker.ends_with('=') {
            start + marker.len()
        } else {
            start
        };
        let credential = credential + text[credential..].len()
            - text[credential..]
                .trim_start_matches(|c: char| c.is_whitespace() || c == '\"' || c == '\'')
                .len();
        let end = text[credential..]
            .find(|c: char| {
                c.is_whitespace() || matches!(c, '\"' | '\'' | ',' | ';' | '&' | '<' | '>')
            })
            .map_or(text.len(), |at| credential + at);
        result.push_str(&text[offset..credential]);
        result.push_str("[REDACTED]");
        offset = end.max(start + marker.len());
    }
    result.push_str(&text[offset..]);
    result
}

#[cfg(test)]
#[test]
fn crash_diagnostics_redact_credentials_but_keep_context() {
    let raw = "request failed: Bearer secret-one Basic secret-two sk-private ghp-private ghp_private xoxp-private api_key=private&code=401 café";
    let clean = redact_secrets(raw);
    assert_eq!(
        clean,
        "request failed: Bearer [REDACTED] Basic [REDACTED] [REDACTED] ghp-private [REDACTED] [REDACTED] api_key=[REDACTED]&code=401 café"
    );
    assert_eq!(
        redact_secrets("Authorization: bEaReR token"),
        "Authorization: bEaReR [REDACTED]"
    );
    assert_eq!(
        redact_secrets("Bearer   hidden api_key=\"secret\""),
        "Bearer   [REDACTED] api_key=\"[REDACTED]\""
    );
    let tail = StderrTail::default();
    tail.push(raw);
    let message = crash_message("agent", None, &tail);
    assert!(message.ends_with(&clean));
    assert!(!message.contains("secret-one"));
}

pub(crate) fn crash_message(
    name: &str,
    status: Option<std::process::ExitStatus>,
    stderr: &StderrTail,
) -> String {
    let status = describe_exit(status);
    match stderr.snapshot() {
        Some(tail) => i18n::t!(
            "{name} exited unexpectedly ({status}): {output}",
            name = name,
            status = status,
            output = redact_secrets(&tail)
        )
        .to_string(),
        None => i18n::t!(
            "{name} exited unexpectedly ({status})",
            name = name,
            status = status
        )
        .to_string(),
    }
}

pub use acp::{
    ACP_PRESETS, ACP_AGENTS_FILE, AcpAgent, AcpAgentSpec, AcpAgentsConfig, AcpHarness, AcpPreset,
    CustomAcpAgent, acp_agents_path, load_acp_agents, save_acp_agents,
};
pub use claude::ClaudeHarness;
pub use codex::CodexHarness;
pub use custom::{CustomHarness, CustomModelConfig, CustomModelsConfig};
pub use opencode::OpencodeHarness;
pub use registry::{
    RegistryBinaryTarget, RegistryDistribution, RegistryEntry, RegistryIndex, RegistryLaunch,
    RegistryPackage, ensure_icon, fetch_registry, from_registry_launch, install_registry_agent,
    launch_on_current_platform, launch_runner_installed, load_cached_registry,
    registry_cache_fresh, registry_dir, remove_installed_binary,
};

#[cfg_attr(not(unix), allow(unused_variables))]
pub(crate) async fn shutdown_child(child: &mut process::Child, kill_grace: std::time::Duration) {
    #[cfg(not(unix))]
    {
        child.start_kill().ok();
        child.wait().await.ok();
    }
    #[cfg(unix)]
    {
        let target = process::signal_target(child);
        if matches!(child.try_wait(), Ok(Some(_))) {
            if let Some(group) = target.filter(|pid| *pid < 0) {
                send_signal(&group, Signal::Kill);
            }
            return;
        }
        if let Some(pid) = target {
            send_signal(&pid, Signal::Term);
            if tokio::time::timeout(kill_grace, child.wait()).await.is_ok() {
                if pid < 0 {
                    send_signal(&pid, Signal::Kill);
                }
                return;
            }
        }
        if let Some(pid) = target {
            send_signal(&pid, Signal::Kill);
        }
        child.start_kill().ok();
        if let Err(error) = child.wait().await {
            log::warn!("failed to reap agent process: {error}");
        }
    }
}

#[cfg(unix)]
#[derive(Clone, Copy)]
pub(crate) enum Signal {
    Term,
    Kill,
}

#[cfg(unix)]
pub(crate) fn send_signal(pid: &i32, signal: Signal) {
    let sig = match signal {
        Signal::Term => libc::SIGTERM,
        Signal::Kill => libc::SIGKILL,
    };
    // SAFETY: kill(2) targets an owned child or its private process group.
    unsafe {
        libc::kill(*pid, sig);
    }
}

#[cfg(test)]
mod stderr_tests {
    #[test]
    fn stderr_tail_truncates_at_utf8_boundaries() {
        let tail = super::StderrTail::default();
        tail.push(&"界".repeat(700));
        tail.push(&"界".repeat(700));
        tail.push("last stderr line");
        let snapshot = tail.snapshot().unwrap();
        assert!(snapshot.len() <= 1400);
        assert!(snapshot.ends_with("last stderr line"));
    }
}
