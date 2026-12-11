use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// An MCP server as configured for one of the agents Zair drives.
///
/// Zair never connects to these servers itself: Claude Code and Codex read
/// their own configuration files, and the ACP agents are told about the
/// servers in Zair's store via the `mcpServers` field of `session/new`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct McpServer {
    pub name: String,
    #[serde(flatten)]
    pub kind: McpServerKind,
    #[serde(default, skip_serializing)]
    pub scope: McpScope,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum McpServerKind {
    Stdio {
        command: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        args: Vec<String>,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        env: BTreeMap<String, String>,
    },
    Http {
        url: String,
    },
}

/// Which file a server is stored in, and therefore where edits are written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum McpScope {
    /// Zair's own store, passed to ACP agents in `session/new`.
    #[default]
    ZairStore,
    /// Claude Code's per-project `.mcp.json`.
    ClaudeProject,
    /// Claude Code's user-level `~/.claude.json`.
    ClaudeUser,
    /// Codex's user-level `config.toml`.
    Codex,
}

impl McpServer {
    /// One-line description of how the server is launched, for list rows.
    pub fn summary(&self) -> String {
        match &self.kind {
            McpServerKind::Stdio { command, args, .. } => {
                if args.is_empty() {
                    command.clone()
                } else {
                    format!("{command} {}", args.join(" "))
                }
            }
            McpServerKind::Http { url } => url.clone(),
        }
    }
}

impl McpScope {
    pub fn label(self) -> &'static str {
        match self {
            McpScope::ZairStore => "Zair",
            McpScope::ClaudeProject => "Claude",
            McpScope::ClaudeUser => "Claude",
            McpScope::Codex => "Codex",
        }
    }
}

pub fn zair_store_path() -> PathBuf {
    paths::data_dir().join("agent_mcp.json")
}

pub fn claude_project_path(cwd: &Path) -> PathBuf {
    cwd.join(".mcp.json")
}

pub fn claude_user_path() -> Option<PathBuf> {
    crate::executable::home_dir().map(|home| home.join(".claude.json"))
}

pub fn codex_config_path() -> PathBuf {
    std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            crate::executable::home_dir()
                .unwrap_or_else(crate::executable::scratch_dir)
                .join(".codex")
        })
        .join("config.toml")
}

/// Every server Zair can see across all configuration sources, best effort.
/// Sources that fail to parse or don't exist are skipped.
pub fn list_servers(cwd: &Path) -> Vec<McpServer> {
    let mut servers = Vec::new();
    servers.extend(read_json_map(&zair_store_path(), "mcpServers", McpScope::ZairStore));
    servers.extend(read_json_map(
        &claude_project_path(cwd),
        "mcpServers",
        McpScope::ClaudeProject,
    ));
    if let Some(path) = claude_user_path() {
        servers.extend(read_json_map(&path, "mcpServers", McpScope::ClaudeUser));
    }
    servers.extend(read_codex_servers(&codex_config_path()));
    // A later source wins so that a project override shadows a user entry.
    servers.sort_by(|a, b| a.name.cmp(&b.name));
    servers.dedup_by(|a, b| {
        if a.name == b.name {
            *a = b.clone();
            true
        } else {
            false
        }
    });
    servers
}

/// `mcpServers` entries for ACP `session/new`, taken from Zair's own store.
pub fn acp_servers_json() -> Vec<Value> {
    read_json_map(&zair_store_path(), "mcpServers", McpScope::ZairStore)
        .into_iter()
        .map(|server| match server.kind {
            McpServerKind::Stdio { command, args, env } => {
                let env: Vec<Value> = env
                    .into_iter()
                    .map(|(name, value)| json!({ "name": name, "value": value }))
                    .collect();
                json!({ "name": server.name, "command": command, "args": args, "env": env })
            }
            McpServerKind::Http { url } => json!({
                "type": "http",
                "name": server.name,
                "url": url,
                "headers": [],
            }),
        })
        .collect()
}

/// Adds a server named `name` to the file backing `scope`.
/// `cwd` is required for `McpScope::ClaudeProject`.
pub fn add_server(
    name: &str,
    kind: &McpServerKind,
    scope: McpScope,
    cwd: Option<&Path>,
) -> Result<(), String> {
    match scope {
        McpScope::ZairStore => write_json_map(&zair_store_path(), name, kind),
        McpScope::ClaudeProject => {
            let cwd = cwd.ok_or_else(|| "missing project directory".to_owned())?;
            write_json_map(&claude_project_path(cwd), name, kind)
        }
        McpScope::ClaudeUser => {
            let path = claude_user_path().ok_or_else(|| "no home directory".to_owned())?;
            write_json_map(&path, name, kind)
        }
        McpScope::Codex => write_codex_server(&codex_config_path(), name, kind),
    }
}

/// Removes the server `name` from the file backing `scope`.
/// `cwd` is required for `McpScope::ClaudeProject`.
pub fn remove_server(name: &str, scope: McpScope, cwd: Option<&Path>) -> Result<(), String> {
    match scope {
        McpScope::ZairStore => remove_json_entry(&zair_store_path(), "mcpServers", name),
        McpScope::ClaudeProject => {
            let cwd = cwd.ok_or_else(|| "missing project directory".to_owned())?;
            remove_json_entry(&claude_project_path(cwd), "mcpServers", name)
        }
        McpScope::ClaudeUser => {
            let path = claude_user_path().ok_or_else(|| "no home directory".to_owned())?;
            remove_json_entry(&path, "mcpServers", name)
        }
        McpScope::Codex => remove_codex_server(&codex_config_path(), name),
    }
}

fn json_kind(name: &str, kind: &McpServerKind) -> Result<Value, String> {
    serde_json::to_value(McpServer {
        name: name.to_owned(),
        kind: kind.clone(),
        scope: McpScope::ZairStore,
    })
    .map_err(|error| error.to_string())
}

fn kind_from_json(value: &Value) -> Option<McpServerKind> {
    if let Some(url) = value.get("url").and_then(Value::as_str) {
        return Some(McpServerKind::Http { url: url.to_owned() });
    }
    let command = value.get("command").and_then(Value::as_str)?;
    let args = value
        .get("args")
        .and_then(Value::as_array)
        .map(|args| {
            args.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let env = value
        .get("env")
        .and_then(Value::as_object)
        .map(|env| {
            env.iter()
                .filter_map(|(key, value)| {
                    value.as_str().map(|value| (key.clone(), value.to_owned()))
                })
                .collect()
        })
        .unwrap_or_default();
    Some(McpServerKind::Stdio {
        command: command.to_owned(),
        args,
        env,
    })
}

fn read_json_map(path: &Path, key: &str, scope: McpScope) -> Vec<McpServer> {
    let Ok(content) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(value) = serde_json_lenient::from_str::<Value>(&content) else {
        return Vec::new();
    };
    let Some(entries) = value.get(key).and_then(Value::as_object) else {
        return Vec::new();
    };
    entries
        .iter()
        .filter_map(|(name, entry)| {
            let kind = kind_from_json(entry)?;
            Some(McpServer {
                name: name.clone(),
                kind,
                scope,
            })
        })
        .collect()
}

fn write_json_map(path: &Path, name: &str, kind: &McpServerKind) -> Result<(), String> {
    let mut value = std::fs::read_to_string(path)
        .ok()
        .and_then(|content| serde_json_lenient::from_str::<Value>(&content).ok())
        .unwrap_or_else(|| json!({}));
    let object = value.as_object_mut().ok_or("config root is not an object")?;
    let servers = object
        .entry("mcpServers".to_owned())
        .or_insert_with(|| json!({}));
    servers
        .as_object_mut()
        .ok_or("`mcpServers` is not an object")?
        .insert(name.to_owned(), json_kind(name, kind)?);
    let content = serde_json::to_string_pretty(&value).map_err(|error| error.to_string())?;
    write_atomically(path, &content)
}

fn remove_json_entry(path: &Path, key: &str, name: &str) -> Result<(), String> {
    let mut value: Value = std::fs::read_to_string(path)
        .ok()
        .and_then(|content| serde_json_lenient::from_str(&content).ok())
        .ok_or_else(|| "config file not found".to_owned())?;
    let removed = value
        .get_mut(key)
        .and_then(Value::as_object_mut)
        .is_some_and(|servers| servers.remove(name).is_some());
    if !removed {
        return Err(format!("`{name}` is not configured here"));
    }
    let content = serde_json::to_string_pretty(&value).map_err(|error| error.to_string())?;
    write_atomically(path, &content)
}

fn read_codex_servers(path: &Path) -> Vec<McpServer> {
    let Ok(content) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(document) = content.parse::<toml_edit::DocumentMut>() else {
        return Vec::new();
    };
    let Some(servers) = document.get("mcp_servers").and_then(|item| item.as_table()) else {
        return Vec::new();
    };
    servers
        .iter()
        .filter_map(|(name, item)| {
            let table = item.as_table()?;
            let kind = if let Some(url) = table.get("url").and_then(|url| url.as_str()) {
                McpServerKind::Http { url: url.to_owned() }
            } else {
                let command = table.get("command")?.as_str()?.to_owned();
                let args = table
                    .get("args")
                    .and_then(|args| args.as_array())
                    .map(|args| {
                        args.iter()
                            .filter_map(|arg| arg.as_str().map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default();
                let env = table
                    .get("env")
                    .and_then(|env| env.as_table())
                    .map(|env| {
                        env.iter()
                            .filter_map(|(key, value)| {
                                value.as_str().map(|value| (key.to_owned(), value.to_owned()))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                McpServerKind::Stdio { command, args, env }
            };
            Some(McpServer {
                name: name.to_owned(),
                kind,
                scope: McpScope::Codex,
            })
        })
        .collect()
}

fn write_codex_server(path: &Path, name: &str, kind: &McpServerKind) -> Result<(), String> {
    let mut document = std::fs::read_to_string(path)
        .ok()
        .and_then(|content| content.parse::<toml_edit::DocumentMut>().ok())
        .unwrap_or_else(toml_edit::DocumentMut::new);
    let servers = document
        .entry("mcp_servers")
        .or_insert(toml_edit::Item::Table(toml_edit::Table::new()))
        .as_table_mut()
        .ok_or("`mcp_servers` is not a table")?;
    servers.set_implicit(true);
    let mut table = toml_edit::Table::new();
    match kind {
        McpServerKind::Stdio { command, args, env } => {
            table.insert("command", toml_edit::value(command.clone()));
            if !args.is_empty() {
                let mut array = toml_edit::Array::new();
                for arg in args {
                    array.push(arg.clone());
                }
                table.insert("args", toml_edit::value(array));
            }
            if !env.is_empty() {
                let mut env_table = toml_edit::Table::new();
                for (key, value) in env {
                    env_table.insert(key, toml_edit::value(value.clone()));
                }
                table.insert("env", toml_edit::Item::Table(env_table));
            }
        }
        McpServerKind::Http { url } => {
            table.insert("url", toml_edit::value(url.clone()));
        }
    }
    servers.insert(name, toml_edit::Item::Table(table));
    write_atomically(path, &document.to_string())
}

fn remove_codex_server(path: &Path, name: &str) -> Result<(), String> {
    let mut document = std::fs::read_to_string(path)
        .ok()
        .and_then(|content| content.parse::<toml_edit::DocumentMut>().ok())
        .ok_or_else(|| "config file not found".to_owned())?;
    let removed = document
        .get_mut("mcp_servers")
        .and_then(|item| item.as_table_mut())
        .is_some_and(|servers| servers.remove(name).is_some());
    if !removed {
        return Err(format!("`{name}` is not configured here"));
    }
    write_atomically(path, &document.to_string())
}

fn write_atomically(path: &Path, content: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let temporary = path.with_extension("zair-tmp");
    std::fs::write(&temporary, content).map_err(|error| error.to_string())?;
    std::fs::rename(&temporary, path).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_file(content: &str) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config");
        std::fs::write(&path, content).unwrap();
        (dir, path)
    }

    #[test]
    fn json_map_roundtrip_stdio_and_http() {
        let (dir, path) = temp_file(
            r#"{"mcpServers": {"existing": {"command": "cmd", "args": ["a"]}}}"#,
        );
        write_json_map(
            &path,
            "chrome",
            &McpServerKind::Stdio {
                command: "npx".to_owned(),
                args: vec!["chrome-devtools-mcp@latest".to_owned()],
                env: BTreeMap::new(),
            },
        )
        .unwrap();
        write_json_map(&path, "remote", &McpServerKind::Http { url: "https://x".to_owned() })
            .unwrap();
        let servers = read_json_map(&path, "mcpServers", McpScope::ZairStore);
        let by_name = |name: &str| servers.iter().find(|server| server.name == name);
        assert_eq!(servers.len(), 3);
        let chrome = by_name("chrome").unwrap();
        assert_eq!(
            chrome.kind,
            McpServerKind::Stdio {
                command: "npx".to_owned(),
                args: vec!["chrome-devtools-mcp@latest".to_owned()],
                env: BTreeMap::new(),
            }
        );
        assert_eq!(by_name("existing").unwrap().kind, McpServerKind::Stdio {
            command: "cmd".to_owned(),
            args: vec!["a".to_owned()],
            env: BTreeMap::new(),
        });
        assert_eq!(
            by_name("remote").unwrap().kind,
            McpServerKind::Http { url: "https://x".to_owned() }
        );
        let content = std::fs::read_to_string(&path).unwrap();
        assert!(content.contains("existing"));
        drop(dir);
    }

    #[test]
    fn json_map_remove_keeps_other_entries() {
        let (dir, path) = temp_file(r#"{"other": 1, "mcpServers": {"a": {"command": "x"}, "b": {"url": "u"}}}"#);
        remove_json_entry(&path, "mcpServers", "a").unwrap();
        let servers = read_json_map(&path, "mcpServers", McpScope::ZairStore);
        assert_eq!(servers.len(), 1);
        assert_eq!(servers[0].name, "b");
        let content = std::fs::read_to_string(&path).unwrap();
        assert!(content.contains("other"));
        assert!(!content.contains("\"a\""));
        assert!(remove_json_entry(&path, "mcpServers", "a").is_err());
        drop(dir);
    }

    #[test]
    fn codex_toml_roundtrip_preserves_document() {
        let (dir, path) = temp_file("# my settings\nmodel = \"gpt-5\"\n[mcp_servers.old]\ncommand = \"old\"\n");
        write_codex_server(
            &path,
            "chrome",
            &McpServerKind::Stdio {
                command: "npx".to_owned(),
                args: vec!["chrome-devtools-mcp@latest".to_owned()],
                env: BTreeMap::new(),
            },
        )
        .unwrap();
        let content = std::fs::read_to_string(&path).unwrap();
        assert!(content.contains("# my settings"));
        assert!(content.contains("model = \"gpt-5\""));
        let servers = read_codex_servers(&path);
        assert_eq!(servers.len(), 2);
        assert_eq!(servers[0].name, "old");
        assert_eq!(servers[1].name, "chrome");
        assert_eq!(servers[1].scope, McpScope::Codex);
        remove_codex_server(&path, "old").unwrap();
        let servers = read_codex_servers(&path);
        assert_eq!(servers.len(), 1);
        assert_eq!(servers[0].name, "chrome");
        assert!(remove_codex_server(&path, "gone").is_err());
        drop(dir);
    }

    #[test]
    fn acp_json_uses_acp_shapes() {
        let (dir, path) = temp_file(
            r#"{"mcpServers": {"c": {"command": "npx", "args": ["m"], "env": {"K": "V"}}, "h": {"url": "https://x"}}}"#,
        );
        let servers = read_json_map(&path, "mcpServers", McpScope::ZairStore);
        let json: Vec<Value> = servers
            .iter()
            .map(|server| match server.kind.clone() {
                McpServerKind::Stdio { command, args, env } => {
                    let env: Vec<Value> = env
                        .into_iter()
                        .map(|(name, value)| json!({ "name": name, "value": value }))
                        .collect();
                    json!({ "name": server.name, "command": command, "args": args, "env": env })
                }
                McpServerKind::Http { url } => json!({
                    "type": "http",
                    "name": server.name,
                    "url": url,
                    "headers": [],
                }),
            })
            .collect();
        assert_eq!(json[0]["command"], "npx");
        assert_eq!(json[0]["env"][0]["name"], "K");
        assert_eq!(json[0]["env"][0]["value"], "V");
        assert_eq!(json[1]["type"], "http");
        assert_eq!(json[1]["url"], "https://x");
        drop(dir);
    }
}
