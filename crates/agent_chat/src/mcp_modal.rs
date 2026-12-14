use std::path::PathBuf;

use agent_harness::mcp::{self, McpScope, McpServer, McpServerKind};
use crate::{
    AgentKind, ConfirmMcpServer,
    chat_style::{hairline, ink, text_faint, wash},
};
use editor::Editor;
use gpui::{
    App, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, IntoElement,
    ParentElement, Render, ScrollHandle, SharedString, Styled, WeakEntity, Window, div, px,
};
use i18n::t;
use ui::{IconButton, IconButtonShape, prelude::*};
use util::ResultExt;
use workspace::{ModalView, Workspace};

const MODAL_WIDTH: f32 = 560.;
const LIST_MAX_HEIGHT: f32 = 380.;

/// The configuration targets that make sense for one agent, in cycle order.
fn scopes_for_kind(kind: AgentKind) -> &'static [McpScope] {
    match kind {
        AgentKind::Claude => &[
            McpScope::ClaudeProject,
            McpScope::ClaudeUser,
            McpScope::ZairStore,
        ],
        AgentKind::Codex => &[McpScope::Codex, McpScope::ZairStore],
        AgentKind::Opencode
        | AgentKind::Antigravity
        | AgentKind::Custom
        | AgentKind::CustomAcp => &[McpScope::ZairStore],
    }
}

pub(crate) struct McpModal {
    kind: AgentKind,
    cwd: PathBuf,
    servers: Vec<McpServer>,
    creating: bool,
    /// `true` when the form targets an HTTP server instead of a stdio one.
    http_kind: bool,
    scope_index: usize,
    name_editor: Entity<Editor>,
    value_editor: Entity<Editor>,
    error: Option<SharedString>,
    /// Name of the server awaiting delete confirmation.
    pending_delete: Option<String>,
    scroll_handle: ScrollHandle,
    focus_handle: FocusHandle,
}

impl McpModal {
    pub(crate) fn open(
        kind: AgentKind,
        cwd: PathBuf,
        workspace: WeakEntity<Workspace>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let name_editor = cx.new(|cx| {
            let mut editor = Editor::single_line(window, cx);
            editor.set_placeholder_text(t!("lowercase-with-hyphens").as_ref(), window, cx);
            editor
        });
        let value_editor = cx.new(|cx| {
            let mut editor = Editor::single_line(window, cx);
            editor.set_placeholder_text(t!("command-and-arguments").as_ref(), window, cx);
            editor
        });
        workspace
            .update(cx, |workspace, cx| {
                workspace.toggle_modal(window, cx, |window, cx| {
                    Self::new(
                        kind,
                        cwd,
                        name_editor.clone(),
                        value_editor.clone(),
                        window,
                        cx,
                    )
                });
            })
            .log_err();
    }

    fn new(
        kind: AgentKind,
        cwd: PathBuf,
        name_editor: Entity<Editor>,
        value_editor: Entity<Editor>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut modal = Self {
            kind,
            cwd,
            servers: Vec::new(),
            creating: false,
            http_kind: false,
            scope_index: 0,
            name_editor,
            value_editor,
            error: None,
            pending_delete: None,
            scroll_handle: ScrollHandle::new(),
            focus_handle: cx.focus_handle(),
        };
        modal.reload();
        cx.focus_self(window);
        modal
    }

    fn reload(&mut self) {
        self.servers = mcp::list_servers(&self.cwd);
    }

    fn scopes(&self) -> &'static [McpScope] {
        scopes_for_kind(self.kind)
    }

    fn scope(&self) -> McpScope {
        self.scopes()[self.scope_index % self.scopes().len()]
    }

    fn cycle_scope(&mut self, cx: &mut Context<Self>) {
        self.scope_index = (self.scope_index + 1) % self.scopes().len();
        cx.notify();
    }

    fn toggle_creating(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.creating = !self.creating;
        self.error = None;
        if self.creating {
            self.name_editor.update(cx, |editor, cx| {
                editor.focus_handle(cx).focus(window, cx);
            });
        }
        cx.notify();
    }

    fn clear_creating(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.creating = false;
        self.error = None;
        self.name_editor
            .update(cx, |editor, cx| editor.set_text("", window, cx));
        self.value_editor
            .update(cx, |editor, cx| editor.set_text("", window, cx));
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    fn confirm_server(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.creating {
            return;
        }
        self.error = None;
        let name = self.name_editor.read(cx).text(cx).trim().to_string();
        let value = self.value_editor.read(cx).text(cx).trim().to_string();
        if let Some(error) = validate_name(&name) {
            self.error = Some(error);
            cx.notify();
            return;
        }
        if self.http_kind {
            if value.is_empty() {
                self.error = Some(t!("Enter a server URL"));
                cx.notify();
                return;
            }
        } else if value.is_empty() {
            self.error = Some(t!("Enter a command"));
            cx.notify();
            return;
        }
        let kind = if self.http_kind {
            McpServerKind::Http { url: value }
        } else {
            let mut parts = value.split_whitespace();
            let command = parts.next().unwrap_or_default().to_string();
            let args: Vec<String> = parts.map(str::to_owned).collect();
            McpServerKind::Stdio {
                command,
                args,
                env: Default::default(),
            }
        };
        let scope = self.scope();
        if let Err(error) = mcp::add_server(&name, &kind, scope, Some(&self.cwd)) {
            self.error = Some(SharedString::from(error));
            cx.notify();
            return;
        }
        self.reload();
        self.clear_creating(window, cx);
        cx.notify();
    }

    fn request_delete(&mut self, name: &str, cx: &mut Context<Self>) {
        self.pending_delete = Some(name.to_string());
        self.error = None;
        cx.notify();
    }

    fn cancel_delete(&mut self, cx: &mut Context<Self>) {
        self.pending_delete = None;
        cx.notify();
    }

    fn confirm_delete(&mut self, cx: &mut Context<Self>) {
        let Some(name) = self.pending_delete.take() else {
            return;
        };
        self.error = None;
        let Some(server) = self
            .servers
            .iter()
            .find(|server| server.name == name)
            .cloned()
        else {
            return;
        };
        if let Err(error) = mcp::remove_server(&name, server.scope, Some(&self.cwd)) {
            self.error = Some(SharedString::from(error));
            cx.notify();
            return;
        }
        self.reload();
        cx.notify();
    }

    fn render_row(&self, server: &McpServer, cx: &Context<Self>) -> impl IntoElement {
        let name = server.name.clone();
        let muted = text_faint(cx);
        let ink_color = ink(0.85, cx);
        let summary = server.summary();
        let source = SharedString::from(server.scope.label());
        let scope_hint = match server.scope {
            McpScope::ClaudeProject => t!("Project .mcp.json"),
            McpScope::ClaudeUser => t!("~/.claude.json"),
            McpScope::Codex => t!("~/.codex/config.toml"),
            McpScope::ZairStore => t!("Zair (passed to ACP agents)"),
        };
        v_flex()
            .px_2()
            .py_1p5()
            .rounded_md()
            .gap_0p5()
            .hover(|style| style.bg(wash(0.6, cx)))
            .child(
                h_flex()
                    .gap_1p5()
                    .items_center()
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(ink_color)
                            .child(name.clone()),
                    )
                    .child(
                        div()
                            .px_1p5()
                            .py_0p5()
                            .rounded_sm()
                            .bg(ink(0.1, cx))
                            .text_size(px(10.5))
                            .text_color(muted)
                            .child(source),
                    )
                    .child(
                        h_flex()
                            .flex_1()
                            .justify_end()
                            .gap_0p5()
                            .child({
                                let confirming =
                                    self.pending_delete.as_deref() == Some(name.as_str());
                                if confirming {
                                    h_flex()
                                        .gap_0p5()
                                        .items_center()
                                        .child(
                                            div()
                                                .text_size(px(11.))
                                                .text_color(cx.theme().status().error)
                                                .child(t!("Remove this server?")),
                                        )
                                        .child(
                                            IconButton::new(
                                                SharedString::from(format!("confirm-remove-{name}")),
                                                IconName::Trash,
                                            )
                                            .shape(IconButtonShape::Square)
                                            .icon_color(ui::Color::Error)
                                            .tooltip(ui::Tooltip::text(t!("Remove permanently")))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.confirm_delete(cx);
                                            })),
                                        )
                                        .child(
                                            IconButton::new(
                                                SharedString::from(format!("cancel-remove-{name}")),
                                                IconName::Close,
                                            )
                                            .shape(IconButtonShape::Square)
                                            .tooltip(ui::Tooltip::text(t!("Cancel")))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.cancel_delete(cx);
                                            })),
                                        )
                                        .into_any_element()
                                } else {
                                    IconButton::new(
                                        SharedString::from(format!("remove-server-{name}")),
                                        IconName::Trash,
                                    )
                                    .shape(IconButtonShape::Square)
                                    .tooltip(ui::Tooltip::text(t!("Remove this server")))
                                    .on_click({
                                        cx.listener(move |this, _, _, cx| {
                                            this.request_delete(&name, cx);
                                        })
                                    })
                                    .into_any_element()
                                }
                            }),
                    ),
            )
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(muted)
                    .max_w_full()
                    .truncate()
                    .child(format!("{scope_hint} · {summary}")),
            )
    }

    fn render_scope_chip(&self, cx: &Context<Self>) -> impl IntoElement {
        let scope = self.scope();
        let hint = match scope {
            McpScope::ClaudeProject => t!("Project .mcp.json"),
            McpScope::ClaudeUser => t!("~/.claude.json"),
            McpScope::Codex => t!("~/.codex/config.toml"),
            McpScope::ZairStore => t!("Zair (passed to ACP agents)"),
        };
        div()
            .id("mcp-scope-chip")
            .px_2()
            .py_1()
            .rounded_sm()
            .bg(ink(0.1, cx))
            .text_size(px(11.5))
            .text_color(ink(0.85, cx))
            .hover(|style| style.bg(ink(0.16, cx)))
            .tooltip(ui::Tooltip::text(t!("Click to change where the server is saved")))
            .on_click(cx.listener(|this, _, _, cx| this.cycle_scope(cx)))
            .child(hint)
    }
}

fn validate_name(name: &str) -> Option<SharedString> {
    if name.is_empty() {
        return Some(t!("Enter a server name"));
    }
    if name.len() > 64 {
        return Some(t!("Server name must be 64 characters or fewer"));
    }
    if !name
        .chars()
        .all(|character| character.is_ascii_lowercase() || character.is_ascii_digit() || character == '-')
    {
        return Some(t!("lowercase-with-hyphens"));
    }
    if name.starts_with('-') || name.ends_with('-') || name.contains("--") {
        return Some(t!("Use single hyphens, not at the ends"));
    }
    None
}

impl Render for McpModal {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let servers = self.servers.clone();
        let empty = servers.is_empty();
        let error_color = cx.theme().status().error;

        v_flex()
            .key_context("McpModal")
            .on_action(cx.listener(|this, _: &ConfirmMcpServer, window, cx| {
                this.confirm_server(window, cx);
            }))
            .on_action(cx.listener(|this, _: &menu::Cancel, window, cx| {
                if this.creating {
                    this.clear_creating(window, cx);
                } else {
                    cx.emit(DismissEvent);
                }
            }))
            .elevation_2(cx)
            .w(px(MODAL_WIDTH))
            .font_buffer(cx)
            .child(
                h_flex()
                    .px_3()
                    .pt_3()
                    .pb_2()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(ink(0.92, cx))
                            .child(t!("MCP servers")),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(11.))
                            .text_color(text_faint(cx))
                            .truncate()
                            .child(format!("{} · {}", self.kind.label(), self.cwd.display())),
                    ),
            )
            .child(div().h(px(1.)).bg(hairline(0.5, cx)))
            .child(
                div()
                    .id("mcp-list")
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll_handle)
                    .max_h(px(LIST_MAX_HEIGHT))
                    .px_2()
                    .py_1()
                    .gap_1()
                    .when(empty, |list| {
                        list.child(
                            div()
                                .p_4()
                                .text_size(px(12.))
                                .text_color(text_faint(cx))
                                .child(t!("No MCP servers configured yet")),
                        )
                    })
                    .children(servers.iter().map(|server| self.render_row(server, cx))),
            )
            .children(self.error.as_ref().map(|error| {
                div()
                    .px_3()
                    .pb_2()
                    .text_size(px(11.5))
                    .text_color(error_color)
                    .child(error.clone())
            }))
            .child(div().h(px(1.)).bg(hairline(0.5, cx)))
            .child(
                h_flex()
                    .px_3()
                    .py_2()
                    .items_center()
                    .gap_2()
                    .when(!self.creating, |footer| {
                        footer
                            .child(
                                ui::Button::new("add-server", t!("Add server…"))
                                    .style(ui::ButtonStyle::Subtle)
                                    .size(ui::ButtonSize::Medium)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.toggle_creating(window, cx);
                                    })),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .text_size(px(11.))
                                    .text_color(text_faint(cx))
                                    .truncate()
                                    .child(t!(
                                        "MCP servers extend the agent with extra tools"
                                    )),
                            )
                    })
                    .when(self.creating, |footer| {
                        footer
                            .child(
                                div()
                                    .w(px(130.))
                                    .child(self.name_editor.clone()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_24()
                                    .child(self.value_editor.clone()),
                            )
                            .child(
                                div()
                                    .id("mcp-kind-chip")
                                    .px_2()
                                    .py_1()
                                    .rounded_sm()
                                    .bg(ink(0.1, cx))
                                    .text_size(px(11.5))
                                    .text_color(ink(0.85, cx))
                                    .hover(|style| style.bg(ink(0.16, cx)))
                                    .tooltip(ui::Tooltip::text(t!(
                                        "Click to switch between command and URL"
                                    )))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.http_kind = !this.http_kind;
                                        cx.notify();
                                    }))
                                    .child(if self.http_kind {
                                        t!("HTTP")
                                    } else {
                                        t!("Command")
                                    }),
                            )
                            .child(self.render_scope_chip(cx))
                            .child(
                                ui::Button::new("confirm-server", t!("Add"))
                                    .style(ui::ButtonStyle::Filled)
                                    .size(ui::ButtonSize::Medium)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.confirm_server(window, cx);
                                    })),
                            )
                            .child(
                                IconButton::new("cancel-server", IconName::Close)
                                    .shape(IconButtonShape::Square)
                                    .tooltip(ui::Tooltip::text(t!("Cancel")))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.clear_creating(window, cx);
                                    })),
                            )
                    }),
            )
    }
}

impl EventEmitter<DismissEvent> for McpModal {}

impl Focusable for McpModal {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl ModalView for McpModal {}

#[cfg(test)]
mod tests {
    use super::validate_name;

    #[test]
    fn mcp_name_validation_rejects_invalid_names() {
        assert!(validate_name("").is_some());
        assert!(validate_name("Chrome DevTools").is_some());
        assert!(validate_name("-lead").is_some());
        assert!(validate_name("lead-").is_some());
        assert!(validate_name("double--hyphen").is_some());
        assert!(validate_name(&"a".repeat(65)).is_some());
        assert_eq!(validate_name("chrome-devtools"), None);
        assert_eq!(validate_name("v2"), None);
    }
}
