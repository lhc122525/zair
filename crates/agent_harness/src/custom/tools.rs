//! Tool schemas and execution for the custom OpenAI-compatible harness.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::{ToolCall, ToolDiff, process};

const READ_MAX_BYTES: u64 = 256 * 1024;
const SEARCH_RESULT_LIMIT: usize = 100;
const GLOB_RESULT_LIMIT: usize = 200;
const EXEC_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);
const EXEC_OUTPUT_MAX_BYTES: usize = 16 * 1024;

/// The OpenAI function-calling schemas advertised to the model.
pub(crate) fn schemas() -> Vec<Value> {
    fn function(name: &str, description: &str, parameters: Value) -> Value {
        json!({
            "type": "function",
            "function": {
                "name": name,
                "description": description,
                "parameters": parameters,
            },
        })
    }
    vec![
        function(
            "read_file",
            "Read a text file. Lines are numbered to make precise edits easier.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "File path, absolute or relative to the working directory" },
                },
                "required": ["path"],
            }),
        ),
        function(
            "write_file",
            "Create a new file or overwrite an existing one with the full content.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "File path, absolute or relative to the working directory" },
                    "content": { "type": "string", "description": "The complete file content" },
                },
                "required": ["path", "content"],
            }),
        ),
        function(
            "edit_file",
            "Replace one exact occurrence of `old_string` with `new_string` in a file. The string must be unique in the file; include surrounding lines to disambiguate.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "File path, absolute or relative to the working directory" },
                    "old_string": { "type": "string", "description": "The exact text to replace" },
                    "new_string": { "type": "string", "description": "The replacement text" },
                },
                "required": ["path", "old_string", "new_string"],
            }),
        ),
        function(
            "glob",
            "List files matching a glob pattern, respecting .gitignore.",
            json!({
                "type": "object",
                "properties": {
                    "pattern": { "type": "string", "description": "Glob pattern like `src/**/*.rs`" },
                },
                "required": ["pattern"],
            }),
        ),
        function(
            "grep",
            "Search file contents with a regular expression, respecting .gitignore.",
            json!({
                "type": "object",
                "properties": {
                    "pattern": { "type": "string", "description": "Regular expression to search for" },
                    "path": { "type": "string", "description": "Optional directory or file to search instead of the working directory" },
                },
                "required": ["pattern"],
            }),
        ),
        function(
            "run_command",
            "Run a shell command in the working directory and return its output.",
            json!({
                "type": "object",
                "properties": {
                    "command": { "type": "string", "description": "The shell command to run" },
                },
                "required": ["command"],
            }),
        ),
        function(
            "todo_write",
            "Maintain a short task list so the user can follow the plan. Rewrite the whole list each time.",
            json!({
                "type": "object",
                "properties": {
                    "items": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "text": { "type": "string" },
                                "status": { "type": "string", "enum": ["pending", "in_progress", "completed"] },
                            },
                            "required": ["text", "status"],
                        },
                    },
                },
                "required": ["items"],
            }),
        ),
    ]
}

pub(crate) fn tool_names() -> Vec<String> {
    schemas()
        .into_iter()
        .filter_map(|schema| {
            schema
                .pointer("/function/name")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .collect()
}

/// Which permission gate a tool call needs before it may run.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ToolPermission {
    Free,
    Edit,
    Execute,
}

pub(crate) fn permission(call: &ToolCall) -> ToolPermission {
    match call {
        ToolCall::WriteFile { .. } | ToolCall::EditFile { .. } | ToolCall::ApplyPatch { .. } => {
            ToolPermission::Edit
        }
        ToolCall::Exec { .. } => ToolPermission::Execute,
        _ => ToolPermission::Free,
    }
}

/// Mirror of the OpenCode harness: `FullAccess` allows everything,
/// `AcceptEdits` allows edits, anything else asks.
pub(crate) fn auto_approves(mode: crate::PermissionMode, needed: ToolPermission) -> bool {
    match mode {
        crate::PermissionMode::FullAccess => true,
        crate::PermissionMode::AcceptEdits => needed == ToolPermission::Edit,
        _ => false,
    }
}

/// Executes a call and returns `(output, diff)`, or an error message for the model.
pub(crate) async fn execute(call: &ToolCall, cwd: &Path) -> Result<(String, Option<ToolDiff>), String> {
    match call {
        ToolCall::ReadFile { path } => read_file(&resolve(cwd, path)).await,
        ToolCall::WriteFile { path, content } => {
            let content = content.clone().unwrap_or_default();
            write_file(&resolve(cwd, path), &content).await
        }
        ToolCall::EditFile {
            path,
            old_string,
            new_string,
        } => {
            let old_string = old_string.clone().unwrap_or_default();
            let new_string = new_string.clone().unwrap_or_default();
            edit_file(&resolve(cwd, path), &old_string, &new_string).await
        }
        ToolCall::Glob { pattern } => glob(cwd, pattern).await,
        ToolCall::Search { pattern, path } => {
            let base = path.as_deref().map(Path::new).unwrap_or(cwd);
            grep(cwd, base, pattern).await
        }
        ToolCall::Exec { command } => run_command(cwd, command).await,
        ToolCall::Todo { items } => Ok((
            format!("Todo list updated ({} items).", items.len()),
            None,
        )),
        ToolCall::Unknown { name, .. } => Err(format!("Unknown tool: {name}")),
        other => Err(format!("Tool not available: {other:?}")),
    }
}

fn resolve(cwd: &Path, path: &str) -> PathBuf {
    let path = Path::new(path);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        cwd.join(path)
    }
}

fn truncated_label(limit: u64) -> String {
    format!("… [truncated at {limit} bytes]")
}

async fn read_file(path: &Path) -> Result<(String, Option<ToolDiff>), String> {
    let bytes = tokio::fs::read(path)
        .await
        .map_err(|error| format!("Couldn't read {}: {error}", path.display()))?;
    let total = bytes.len() as u64;
    let bytes = if total > READ_MAX_BYTES {
        bytes
            .into_iter()
            .take(READ_MAX_BYTES as usize)
            .collect::<Vec<u8>>()
    } else {
        bytes
    };
    let text = String::from_utf8(bytes)
        .map_err(|_| format!("{} is not a UTF-8 text file", path.display()))?;
    let mut numbered = String::new();
    for (index, line) in text.lines().enumerate() {
        numbered.push_str(&format!("{:>6}\t{line}\n", index + 1));
    }
    if total > READ_MAX_BYTES {
        numbered.push_str(&truncated_label(READ_MAX_BYTES));
    }
    Ok((numbered, None))
}

async fn write_file(path: &Path, content: &str) -> Result<(String, Option<ToolDiff>), String> {
    let old_text = match tokio::fs::read_to_string(path).await {
        Ok(existing) => Some(existing),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => {
            return Err(format!("Couldn't read {}: {error}", path.display()));
        }
    };
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|error| format!("Couldn't create {}: {error}", parent.display()))?;
    }
    tokio::fs::write(path, content)
        .await
        .map_err(|error| format!("Couldn't write {}: {error}", path.display()))?;
    let diff = ToolDiff {
        path: path.display().to_string(),
        old_text,
        new_text: content.to_owned(),
    };
    Ok((
        format!("Wrote {} ({} bytes)", path.display(), content.len()),
        Some(diff),
    ))
}

async fn edit_file(
    path: &Path,
    old_string: &str,
    new_string: &str,
) -> Result<(String, Option<ToolDiff>), String> {
    let text = tokio::fs::read_to_string(path)
        .await
        .map_err(|error| format!("Couldn't read {}: {error}", path.display()))?;
    if old_string.is_empty() {
        return Err("old_string must not be empty; use write_file to create a file".into());
    }
    let matches = text.matches(old_string).count();
    let updated = if matches == 1 {
        text.replacen(old_string, new_string, 1)
    } else if matches > 1 {
        return Err(format!(
            "old_string matched {matches} locations; include more surrounding lines to make it unique"
        ));
    } else {
        // Exact match failed; weaker models often get whitespace or line
        // endings slightly wrong, so try a line-level tolerant match.
        match fuzzy_replace(&text, old_string, new_string) {
            FuzzyReplace::Replaced(updated) => updated,
            FuzzyReplace::Ambiguous(matches) => {
                return Err(i18n::t!(
                    "old_string matched {matches} locations after ignoring whitespace differences; include more surrounding lines to make it unique",
                    matches = matches
                )
                .to_string());
            }
            FuzzyReplace::NotFound => {
                return Err(i18n::t!(
                    "old_string wasn't found in the file, even after ignoring whitespace differences; read it again and copy exactly"
                )
                .to_string());
            }
        }
    };
    tokio::fs::write(path, &updated)
        .await
        .map_err(|error| format!("Couldn't write {}: {error}", path.display()))?;
    let diff = ToolDiff {
        path: path.display().to_string(),
        old_text: Some(text),
        new_text: updated,
    };
    Ok((format!("Edited {}", path.display()), Some(diff)))
}

#[derive(Debug)]
enum FuzzyReplace {
    Replaced(String),
    Ambiguous(usize),
    NotFound,
}

/// Finds exactly one whitespace-tolerant match of `old` in `text` and
/// returns the file content with that line range replaced. Trailing
/// whitespace, `\r\n` vs `\n` and blank boundary lines are ignored while
/// leading indentation is preserved; the result keeps the file's
/// line-ending style.
fn fuzzy_replace(text: &str, old: &str, new: &str) -> FuzzyReplace {
    let old_lines = pattern_lines(old);
    if old_lines.is_empty() {
        return FuzzyReplace::NotFound;
    }
    let old_keys: Vec<String> = old_lines.iter().map(|line| tolerant_key(line)).collect();
    let text_lines: Vec<&str> = text.lines().collect();
    if old_lines.len() > text_lines.len() {
        return FuzzyReplace::NotFound;
    }
    let mut matches: Vec<usize> = Vec::new();
    for start in 0..=(text_lines.len() - old_lines.len()) {
        if text_lines[start..start + old_lines.len()]
            .iter()
            .map(|line| tolerant_key(line))
            .eq(old_keys.iter().map(|key| key.as_str()))
        {
            matches.push(start);
        }
    }
    if matches.len() != 1 {
        return if matches.is_empty() {
            FuzzyReplace::NotFound
        } else {
            FuzzyReplace::Ambiguous(matches.len())
        };
    }
    let start = matches[0];
    let end = start + old_lines.len();
    let separator = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let replacement = pattern_lines(new).join(separator);
    let mut lines: Vec<&str> = text_lines[..start].to_vec();
    lines.extend(replacement.lines());
    lines.extend(text_lines[end..].iter().copied());
    let mut updated = lines.join(separator);
    if text.ends_with('\n') {
        updated.push_str(separator);
    }
    FuzzyReplace::Replaced(updated)
}

/// The pattern's lines without blank boundary lines; interior lines keep
/// their content (comparison keys are made by `tolerant_key` later).
fn pattern_lines(pattern: &str) -> Vec<&str> {
    let mut lines: Vec<&str> = pattern.lines().collect();
    while lines.first().is_some_and(|line| line.trim().is_empty()) {
        lines.remove(0);
    }
    while lines.last().is_some_and(|line| line.trim().is_empty()) {
        lines.pop();
    }
    lines
}

/// The comparison key for a line: line endings and trailing whitespace are
/// ignored, leading indentation is preserved.
fn tolerant_key(line: &str) -> String {
    line.trim_end().replace('\r', "")
}

fn walk_builder(base: &Path) -> ignore::WalkBuilder {
    let mut walk = ignore::WalkBuilder::new(base);
    walk.hidden(true).git_ignore(true).git_global(true);
    walk
}

async fn glob(cwd: &Path, pattern: &str) -> Result<(String, Option<ToolDiff>), String> {
    let pattern = normalize_pattern(cwd, pattern);
    let matcher = globset::GlobBuilder::new(&pattern)
        .literal_separator(true)
        .build()
        .map_err(|error| format!("Invalid glob pattern: {error}"))?
        .compile_matcher();
    let mut paths: Vec<String> = Vec::new();
    for entry in walk_builder(cwd).build() {
        let Ok(entry) = entry else { continue };
        let path = entry.path();
        let Ok(relative) = path.strip_prefix(cwd) else {
            continue;
        };
        if relative.as_os_str().is_empty() {
            continue;
        }
        if matcher.is_match(relative) {
            paths.push(relative.display().to_string());
            if paths.len() >= GLOB_RESULT_LIMIT {
                break;
            }
        }
    }
    paths.sort();
    if paths.len() >= GLOB_RESULT_LIMIT {
        paths.push(format!("… [limited to {GLOB_RESULT_LIMIT} files]"));
    }
    Ok((paths.join("\n"), None))
}

/// Patterns written against the working directory must not start with `/`.
/// Backslashes are normalized so models can use either separator on Windows.
fn normalize_pattern(cwd: &Path, pattern: &str) -> String {
    let unified = pattern.replace('\\', "/");
    let absolute = unified.starts_with('/') || Path::new(&unified).is_absolute();
    if absolute {
        let working = cwd.display().to_string().replace('\\', "/");
        if let Some(rest) = unified.strip_prefix(&working) {
            return rest.trim_start_matches('/').to_owned();
        }
        return unified.trim_start_matches('/').to_owned();
    }
    unified
}

async fn grep(cwd: &Path, base: &Path, pattern: &str) -> Result<(String, Option<ToolDiff>), String> {
    let matcher = regex::RegexBuilder::new(pattern)
        .size_limit(10 * 1024 * 1024)
        .build()
        .map_err(|error| format!("Invalid regular expression: {error}"))?;
    let mut results: Vec<String> = Vec::new();
    let mut truncated = false;
    for entry in walk_builder(base).build() {
        let Ok(entry) = entry else { continue };
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Ok(bytes) = tokio::fs::read(path).await else {
            continue;
        };
        if bytes.len() > READ_MAX_BYTES as usize {
            continue;
        }
        let Ok(text) = String::from_utf8(bytes) else {
            continue;
        };
        let display = path
            .strip_prefix(cwd)
            .unwrap_or(path)
            .display()
            .to_string();
        for (index, line) in text.lines().enumerate() {
            if matcher.is_match(line) {
                if results.len() >= SEARCH_RESULT_LIMIT {
                    truncated = true;
                    break;
                }
                results.push(format!("{}:{}: {}", display, index + 1, line.trim()));
            }
        }
        if truncated {
            break;
        }
    }
    if results.is_empty() {
        return Ok((format!("No matches for {pattern}"), None));
    }
    let mut output = results.join("\n");
    if truncated {
        output.push_str(&format!("\n… [limited to {SEARCH_RESULT_LIMIT} matches]"));
    }
    Ok((output, None))
}

async fn run_command(cwd: &Path, command: &str) -> Result<(String, Option<ToolDiff>), String> {
    let mut shell = process::command(shell_program());
    shell
        .args(shell_args(command))
        .current_dir(cwd)
        .stdin(process::Stdio::null())
        .stdout(process::Stdio::piped())
        .stderr(process::Stdio::piped());
    #[cfg(windows)]
    {
        shell.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let child = shell
        .spawn()
        .map_err(|error| format!("Couldn't start the command: {error}"))?;
    let finished = tokio::time::timeout(EXEC_TIMEOUT, child.wait_with_output()).await;
    let output = match finished {
        Ok(Ok(output)) => output,
        Ok(Err(error)) => return Err(format!("Command failed: {error}")),
        Err(_elapsed) => {
            return Err(format!(
                "Command timed out after {} seconds and was stopped",
                EXEC_TIMEOUT.as_secs()
            ));
        }
    };
    let mut report = String::new();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !stdout.trim().is_empty() {
        report.push_str(&capture_section("stdout", &stdout));
    }
    if !stderr.trim().is_empty() {
        report.push_str(&capture_section("stderr", &stderr));
    }
    if report.is_empty() {
        report.push_str("(no output)\n");
    }
    if let Some(code) = output.status.code() {
        if code != 0 {
            report.push_str(&format!("exit code: {code}\n"));
        }
    } else if !output.status.success() {
        report.push_str("the command was terminated\n");
    }
    Ok((report, None))
}

#[cfg(windows)]
fn shell_program() -> &'static str {
    // `cmd` is always present and needs no PATH lookup, unlike PowerShell.
    "cmd"
}

#[cfg(windows)]
fn shell_args(command: &str) -> [String; 2] {
    ["/C".into(), command.into()]
}

#[cfg(not(windows))]
fn shell_program() -> &'static str {
    "sh"
}

#[cfg(not(windows))]
fn shell_args(command: &str) -> [String; 2] {
    ["-c".into(), command.into()]
}

fn capture_section(label: &str, text: &str) -> String {
    let trimmed = text.trim_end();
    let mut section = format!("{label}:\n");
    let mut kept = 0usize;
    for line in trimmed.lines() {
        if kept >= EXEC_OUTPUT_MAX_BYTES {
            section.push_str(&format!(
                "… [{} truncated at {EXEC_OUTPUT_MAX_BYTES} bytes]\n",
                label
            ));
            break;
        }
        section.push_str(line);
        section.push('\n');
        kept += line.len();
    }
    section
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schemas_cover_every_executable_tool() {
        let names = tool_names();
        assert_eq!(
            names,
            [
                "read_file",
                "write_file",
                "edit_file",
                "glob",
                "grep",
                "run_command",
                "todo_write",
            ]
        );
    }

    #[test]
    fn permission_gates_edits_and_execution_only() {
        let call = |name: &str, arguments: &str| {
            super::super::map_tool_call(name, &serde_json::from_str(arguments).unwrap())
        };
        assert_eq!(
            permission(&call("read_file", r#"{"path":"a"}"#)),
            ToolPermission::Free
        );
        assert_eq!(
            permission(&call("write_file", "{}")),
            ToolPermission::Edit
        );
        assert_eq!(
            permission(&call("run_command", "{}")),
            ToolPermission::Execute
        );
        assert_eq!(permission(&call("grep", "{}")), ToolPermission::Free);
    }

    #[test]
    fn full_access_auto_approves_everything_and_accept_edits_only_edits() {
        use crate::PermissionMode;
        assert!(auto_approves(PermissionMode::FullAccess, ToolPermission::Execute));
        assert!(auto_approves(PermissionMode::AcceptEdits, ToolPermission::Edit));
        assert!(!auto_approves(PermissionMode::AcceptEdits, ToolPermission::Execute));
        assert!(!auto_approves(PermissionMode::Ask, ToolPermission::Edit));
    }

    #[test]
    fn absolute_patterns_inside_the_working_directory_are_made_relative() {
        let cwd = Path::new("/home/user/project");
        assert_eq!(normalize_pattern(cwd, "src/**/*.rs"), "src/**/*.rs");
        assert_eq!(
            normalize_pattern(cwd, "/home/user/project/src/**/*.rs"),
            "src/**/*.rs"
        );
        assert_eq!(
            normalize_pattern(Path::new("C:/repo"), "C:/repo/crates/*.rs"),
            "crates/*.rs"
        );
        assert_eq!(
            normalize_pattern(Path::new("C:\\repo"), "crates\\*.rs"),
            "crates/*.rs"
        );
    }

    #[test]
    fn fuzzy_edit_matches_across_line_endings_and_trailing_whitespace() {
        let text = "fn a() {\r\n    let x = 1;   \r\n}\r\n";
        let old = "fn a() {\n    let x = 1;\n}";
        match fuzzy_replace(text, old, "fn a() {\n    let x = 2;\n}") {
            FuzzyReplace::Replaced(updated) => {
                assert_eq!(updated, "fn a() {\r\n    let x = 2;\r\n}\r\n");
            }
            other => panic!("expected a replacement, got {other:?}"),
        }
    }

    #[test]
    fn fuzzy_edit_rejects_ambiguous_matches() {
        let text = "x = 1\ny = 2\nx = 1\n";
        match fuzzy_replace(text, "x = 1", "x = 3") {
            FuzzyReplace::Ambiguous(count) => assert_eq!(count, 2),
            other => panic!("expected ambiguity, got {other:?}"),
        }
    }

    #[test]
    fn fuzzy_edit_not_found_reports_missing_pattern() {
        assert!(matches!(
            fuzzy_replace("a\nb\n", "c", "d"),
            FuzzyReplace::NotFound
        ));
    }

    #[test]
    fn fuzzy_edit_keeps_leading_indentation() {
        let text = "    one\n        two\n    three\n";
        match fuzzy_replace(text, "        two", "        five") {
            FuzzyReplace::Replaced(updated) => {
                assert_eq!(updated, "    one\n        five\n    three\n");
            }
            other => panic!("expected a replacement, got {other:?}"),
        }
    }
}
