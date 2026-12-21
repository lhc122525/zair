use crate::{
    AgentChatSettings, AgentKind, MoveChatToPanel, MoveChatToTab, ToggleChatPanel,
    agent_panel::{
        AgentPanel, agent_chat_enabled, create_custom_session, create_session, store_for,
    },
    chat_style::hairline,
    chat_view::ChatView,
    session::{AgentSession, AgentStore},
};
use anyhow::Result;
use db::kvp::KeyValueStore;
use futures::{StreamExt as _, stream::FuturesUnordered};
use gpui::{
    Action, App, AsyncWindowContext, Context, Entity, EventEmitter, ExternalPaths, FocusHandle,
    Focusable, Global, IntoElement, ParentElement, Pixels, Render, Styled, WeakEntity, Window, div,
    px,
};
use i18n::{n, t};
use project::Project;
use task::{
    HideStrategy, RevealStrategy, RevealTarget, SaveStrategy, Shell, SpawnInTerminal, TaskId,
};
use terminal_view::{TerminalView, default_working_directory, terminal_panel::TerminalPanel};
use serde::{Deserialize, Serialize};
use settings::{DockSide, Settings as _};
use std::path::PathBuf;
use std::sync::Arc;
use ui::{ContextMenu, IconButton, IconName, PopoverMenu, Tooltip, prelude::*};
use util::ResultExt as _;
use workspace::{
    DraggedSelection, ItemHandle, Pane, PaneSearchBarCallbacks, Workspace, WorkspaceId,
    dock::{DockPosition, Panel, PanelEvent},
    pane::{self, DraggedTab},
};

const CHAT_PANEL_KEY: &str = "AgentChatPanel";

const OPENS_IN_PANEL_KEY: &str = "agent_chat_opens_in_panel";
const SHOW_CHAT_LIST_KEY: &str = "agent_chat_panel_show_list";
const CHAT_LIST_WIDTH: f32 = 260.;

struct OpensInPanel(bool);

impl Global for OpensInPanel {}

fn opens_in_panel(cx: &App) -> bool {
    cx.try_global::<OpensInPanel>()
        .is_some_and(|opens_in_panel| opens_in_panel.0)
}

fn remember_where_chats_open(in_panel: bool, cx: &mut App) {
    if opens_in_panel(cx) == in_panel {
        return;
    }
    cx.set_global(OpensInPanel(in_panel));
    let db = KeyValueStore::global(cx);
    db::write_and_log(cx, move || async move {
        if in_panel {
            db.write_kvp(OPENS_IN_PANEL_KEY.into(), "1".into()).await
        } else {
            db.delete_kvp(OPENS_IN_PANEL_KEY.into()).await
        }
    });
}

struct ShowChatList(bool);

impl Global for ShowChatList {}

fn chat_list_visible(cx: &App) -> bool {
    cx.try_global::<ShowChatList>()
        .is_some_and(|shown| shown.0)
}

fn remember_chat_list_visible(visible: bool, cx: &mut App) {
    if chat_list_visible(cx) == visible {
        return;
    }
    cx.set_global(ShowChatList(visible));
    let db = KeyValueStore::global(cx);
    // The list is on by default: an absent key means shown, "0" means hidden.
    db::write_and_log(cx, move || async move {
        if visible {
            db.delete_kvp(SHOW_CHAT_LIST_KEY.into()).await
        } else {
            db.write_kvp(SHOW_CHAT_LIST_KEY.into(), "0".into()).await
        }
    });
}

/// Flips the embedded chat list's visibility and refreshes the chat panel.
pub(crate) fn toggle_chat_list(workspace: &mut Workspace, cx: &mut Context<Workspace>) {
    remember_chat_list_visible(!chat_list_visible(cx), cx);
    if let Some(panel) = workspace.panel::<ChatPanel>(cx) {
        panel.update(cx, |_, cx| cx.notify());
        // The pane hosts the tab-bar list toggle, whose state follows the
        // global, so it needs its own notify to re-render.
        let pane = panel.read(cx).pane.clone();
        pane.update(cx, |_, cx| cx.notify());
    }
}

pub(crate) fn visible_chat(workspace: &Workspace, cx: &App) -> Option<Entity<ChatView>> {
    if !panel_is_visible(workspace, cx) {
        return None;
    }
    workspace.panel::<ChatPanel>(cx)?.read(cx).active_chat(cx)
}

pub(crate) fn docked_chat_for(
    workspace: &Workspace,
    session: &Entity<AgentSession>,
    cx: &App,
) -> Option<Entity<ChatView>> {
    let panel = workspace.panel::<ChatPanel>(cx)?;
    chat_in_pane(&panel.read(cx).pane, session, cx)
}

fn chat_in_pane(
    pane: &Entity<Pane>,
    session: &Entity<AgentSession>,
    cx: &App,
) -> Option<Entity<ChatView>> {
    pane.read(cx)
        .items_of_type::<ChatView>()
        .find(|view| view.read(cx).session() == session)
}

pub(crate) fn should_open_in_panel(workspace: &Workspace, cx: &App) -> bool {
    opens_in_panel(cx) && workspace.panel::<ChatPanel>(cx).is_some()
}

pub fn init(cx: &mut App) {
    let saved = KeyValueStore::global(cx)
        .read_kvp(OPENS_IN_PANEL_KEY)
        .log_err()
        .flatten()
        .is_some();
    cx.set_global(OpensInPanel(saved));
    let list_shown = KeyValueStore::global(cx)
        .read_kvp(SHOW_CHAT_LIST_KEY)
        .log_err()
        .flatten()
        != Some("0".into());
    cx.set_global(ShowChatList(list_shown));
    cx.observe_new(|workspace: &mut Workspace, _, _| {
        workspace
            .register_action(|workspace, _: &ToggleChatPanel, window, cx| {
                if !agent_chat_enabled(cx) {
                    return;
                }
                // Toggle visibility, like `Workspace::toggle_dock` does for whole
                // docks: a visible panel closes, focus returns to the center pane
                // when it was inside the panel. `toggle_panel_focus` would instead
                // just unfocus the panel and leave it open unless the
                // `close_panel_on_toggle` setting is enabled, so the button could
                // never collapse an open panel.
                if panel_is_visible(workspace, cx) {
                    // Check containment at the dock level rather than on the
                    // panel's focus handle: the embedded chat list is rendered
                    // as a sibling of the panel's pane, so focus inside it is
                    // not contained by the pane's handle.
                    let panel_had_focus = workspace.all_docks().iter().any(|dock| {
                        dock.read(cx).panel::<ChatPanel>().is_some()
                            && dock
                                .read(cx)
                                .focus_handle(cx)
                                .contains_focused(window, cx)
                    });
                    workspace.close_panel::<ChatPanel>(window, cx);
                    if panel_had_focus {
                        workspace
                            .active_pane()
                            .update(cx, |pane, cx| window.focus(&pane.focus_handle(cx), cx));
                    }
                } else {
                    let has_chats = workspace
                        .panel::<ChatPanel>(cx)
                        .is_some_and(|panel| panel.read(cx).has_chats(cx));
                    if has_chats || chat_list_visible(cx) {
                        workspace.focus_panel::<ChatPanel>(window, cx);
                    }
                }
            })
            .register_action(|workspace, _: &MoveChatToPanel, window, cx| {
                let active_chat = workspace
                    .active_item(cx)
                    .and_then(|item| item.downcast::<ChatView>())
                    .filter(|view| !view.read(cx).is_subagent());
                if let Some(view) = active_chat {
                    move_chat_to_panel(workspace, view, window, cx);
                }
            })
            .register_action(|workspace, _: &MoveChatToTab, window, cx| {
                let active_chat = workspace
                    .panel::<ChatPanel>(cx)
                    .and_then(|panel| panel.read(cx).active_chat(cx));
                if let Some(view) = active_chat {
                    move_chat_to_tab(workspace, view, window, cx);
                }
            })
            .register_action(|workspace, _: &zair_actions::AddSelectionToAgentThread, window, cx| {
                add_selection_to_thread(workspace, window, cx);
            })
            .register_action(
                |workspace, action: &zair_actions::AddEntryToAgentThread, window, cx| {
                    add_entry_to_thread(workspace, action.path.clone(), action.is_dir, window, cx);
                },
            );
    })
    .detach();
}

fn panel_is_visible(workspace: &Workspace, cx: &App) -> bool {
    workspace.all_docks().iter().any(|dock| {
        dock.read(cx)
            .visible_panel()
            .is_some_and(|panel| panel.panel_key() == CHAT_PANEL_KEY)
    })
}

/// Adds the active editor's or terminal's selection to the visible chat's
/// composer, opening a new Claude chat when none is visible.
fn add_selection_to_thread(
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    if !agent_chat_enabled(cx) {
        return;
    }
    // Resolve the item under focus rather than the tracked active pane: when
    // the action arrives from a docked terminal, `active_pane` may still point
    // at the center pane, so the terminal would not be the `active_item`.
    // `Workspace::item_for_action` only scans the center panes, so a docked
    // terminal is invisible to it; check the docks' terminal panel first. It
    // goes before `item_for_action` because that call never returns `None` —
    // it falls back to the active item.
    let item = [workspace.left_dock(), workspace.bottom_dock(), workspace.right_dock()]
        .iter()
        .find_map(|dock| {
            let pane = dock.read(cx).panel::<TerminalPanel>()?.read(cx).pane()?;
            let item = pane.read(cx).active_item()?;
            item.item_focus_handle(cx)
                .contains_focused(window, cx)
                .then(|| item.boxed_clone())
        })
        .or_else(|| workspace.item_for_action(window, cx));
    if let Some(editor) = item.as_deref().and_then(|item| item.downcast::<editor::Editor>()) {
        let gathered = editor.update(cx, |editor, cx| {
            let display_map = editor.display_snapshot(cx);
            let selection = editor.selections.newest::<text::Point>(&display_map);
            let excerpt = if selection.is_empty() {
                None
            } else {
                let buffer = editor.buffer().read(cx).snapshot(cx);
                let text = buffer
                    .text_for_range(selection.start..selection.end)
                    .collect::<String>();
                // 1-based, inclusive line numbers for the chip label.
                let end_row = if selection.end.column == 0 {
                    selection.end.row
                } else {
                    selection.end.row + 1
                };
                Some((text, (selection.start.row + 1, end_row)))
            };
            let singleton = editor.buffer().read(cx).as_singleton();
            let language = singleton
                .as_ref()
                .and_then(|buffer| buffer.read(cx).language())
                .map(|language| language.name().to_string());
            let path = singleton.and_then(|buffer| {
                let file = buffer.read(cx).file()?.clone();
                // Prefer the worktree-relative path: the agent's cwd is the
                // worktree root, so `@relative` matches what it can actually open.
                let relative = file.path().as_std_path().to_path_buf();
                if relative.as_os_str().is_empty() {
                    file.file_system_abs_path(cx).or(Some(relative))
                } else {
                    Some(relative)
                }
            });
            (path, language, excerpt)
        });
        let Some(path) = gathered.0 else {
            return;
        };
        let (rows, text) = gathered
            .2
            .map_or((None, String::new()), |(text, rows)| (Some(rows), text));
        let path = path.to_string_lossy().into_owned();
        let language = gathered.1;
        apply_to_chat(workspace, window, cx, |chat, window, cx| {
            chat.add_excerpt_selection(
                path.clone(),
                language.clone(),
                rows,
                text.clone(),
                window,
                cx,
            );
        });
        return;
    }
    // Terminal selections carry no file path, so they stage under a synthetic
    // pseudo-path, folding into the same excerpt badge + fenced-block flow as
    // editor selections.
    let Some(view) = item.as_deref().and_then(|item| item.downcast::<TerminalView>()) else {
        return;
    };
    let selection = view
        .read(cx)
        .terminal()
        .read(cx)
        .last_content
        .selection_text
        .clone();
    let Some(text) = selection.filter(|text| !text.trim().is_empty()) else {
        return;
    };
    apply_to_chat(workspace, window, cx, move |chat, window, cx| {
        chat.add_excerpt_selection(
            t!("Terminal Selection").to_string(),
            None,
            None,
            text.clone(),
            window,
            cx,
        );
    });
}

/// Applies `apply` to the visible chat, opening a new Claude chat when none
/// is visible.
fn apply_to_chat(
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
    apply: impl Fn(&mut ChatView, &mut Window, &mut Context<ChatView>),
) {
    let chat = match visible_chat(workspace, cx) {
        Some(chat) => chat,
        None => {
            let Some(session) = create_session(workspace, AgentKind::Claude, cx) else {
                return;
            };
            let store = store_for(workspace, cx);
            let chat = crate::agent_panel::chat_view_for(workspace, &session, cx).unwrap_or_else(
                || {
                    let project = workspace.project().clone();
                    let weak_workspace = cx.entity().downgrade();
                    let session = session.clone();
                    cx.new(|cx| {
                        ChatView::new(session, store, project, weak_workspace, window, cx)
                    })
                },
            );
            chat.update(cx, |chat, cx| apply(chat, window, cx));
            crate::agent_panel::open_chat(workspace, session, window, cx);
            return;
        }
    };
    chat.update(cx, |chat, cx| apply(chat, window, cx));
}

/// Adds a project panel entry (file or folder) to the visible chat's composer
/// as an `@path` mention, opening a new Claude chat when none is visible.
fn add_entry_to_thread(
    workspace: &mut Workspace,
    path: Arc<str>,
    is_dir: bool,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    if !agent_chat_enabled(cx) {
        return;
    }
    let path = PathBuf::from(path.to_string());
    apply_to_chat(workspace, window, cx, |chat, window, cx| {
        chat.insert_mention(path.clone(), is_dir, window, cx);
    });
}

pub(crate) fn show_chat_in_panel(
    workspace: &mut Workspace,
    session: Entity<AgentSession>,
    store: Entity<AgentStore>,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let view = match crate::agent_panel::chat_view_for(workspace, &session, cx) {
        Some(view) => view,
        None => {
            let project = workspace.project().clone();
            let weak_workspace = cx.entity().downgrade();
            cx.new(|cx| ChatView::new(session, store, project, weak_workspace, window, cx))
        }
    };
    move_chat_to_panel(workspace, view, window, cx);
}

pub(crate) fn move_chat_to_panel(
    workspace: &mut Workspace,
    view: Entity<ChatView>,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    if !agent_chat_enabled(cx) || view.read(cx).is_subagent() {
        return;
    }
    let Some(panel) = workspace.panel::<ChatPanel>(cx) else {
        return;
    };
    remember_where_chats_open(true, cx);
    for pane in workspace.panes().to_vec() {
        pane.update(cx, |pane, cx| {
            if pane.index_for_item(&view).is_some() {
                pane.remove_item(view.entity_id(), false, true, window, cx);
            }
        });
    }
    let pane = panel.read(cx).pane.clone();
    pane.update(cx, |pane, cx| {
        pane.add_item(Box::new(view), true, false, None, window, cx)
    });
    cx.defer_in(window, |workspace, window, cx| {
        workspace.focus_panel::<ChatPanel>(window, cx);
    });
}

pub(crate) fn reveal_chat(
    workspace: &mut Workspace,
    view: &Entity<ChatView>,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let Some(panel) = workspace.panel::<ChatPanel>(cx) else {
        return;
    };
    panel.read(cx).pane.clone().update(cx, |pane, cx| {
        if let Some(index) = pane.index_for_item(view) {
            pane.activate_item(index, true, false, window, cx);
        }
    });
    cx.defer_in(window, |workspace, window, cx| {
        workspace.focus_panel::<ChatPanel>(window, cx);
    });
}

pub(crate) fn move_chat_to_tab(
    workspace: &mut Workspace,
    view: Entity<ChatView>,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let Some(panel) = workspace.panel::<ChatPanel>(cx) else {
        return;
    };
    let pane = panel.read(cx).pane.clone();
    if pane.read(cx).index_for_item(&view).is_none() {
        return;
    }
    remember_where_chats_open(false, cx);
    pane.update(cx, |pane, cx| {
        pane.remove_item(view.entity_id(), false, false, window, cx)
    });
    view.update(cx, |view, cx| view.set_docked(false, window, cx));
    workspace.add_item_to_active_pane(Box::new(view), None, true, window, cx);
}

pub(crate) fn new_chat_in_panel(
    workspace: &mut Workspace,
    kind: AgentKind,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    new_chat_in_panel_for(workspace, kind, None, window, cx)
}

pub(crate) fn new_chat_in_panel_for(
    workspace: &mut Workspace,
    kind: AgentKind,
    custom_agent_id: Option<String>,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let Some(session) = create_custom_session(workspace, kind, custom_agent_id, cx) else {
        return;
    };
    let store = store_for(workspace, cx);
    store.update(cx, |store, cx| store.update_agent_if_due(kind, cx));
    let project = workspace.project().clone();
    let weak_workspace = cx.entity().downgrade();
    let view = cx.new(|cx| ChatView::new(session, store, project, weak_workspace, window, cx));
    move_chat_to_panel(workspace, view, window, cx);
}

/// Runs `command` in a fresh terminal tab via the task pathway, which wraps the
/// whole snippet for the system shell, so install scripts run verbatim. With
/// `inject_proxy`, the detected system proxy is spelled out for the session.
pub(crate) fn run_in_terminal(
    workspace: &WeakEntity<Workspace>,
    label: String,
    command: String,
    inject_proxy: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(workspace) = workspace.upgrade() else {
        return;
    };
    let env = if inject_proxy {
        agent_harness::install_proxy_env()
            .into_iter()
            .collect::<collections::HashMap<_, _>>()
    } else {
        Default::default()
    };
    let spawn_task = SpawnInTerminal {
        id: TaskId(format!("agent-chat-command:{label}")),
        full_label: label.clone(),
        label,
        command: Some(command),
        args: Vec::new(),
        // `spawn_task` recomputes the label from the command and shell.
        command_label: String::new(),
        cwd: default_working_directory(workspace.read(cx), cx),
        env,
        use_new_terminal: true,
        allow_concurrent_runs: true,
        reveal: RevealStrategy::Always,
        reveal_target: RevealTarget::Dock,
        hide: HideStrategy::Never,
        shell: Shell::System,
        show_summary: false,
        show_command: false,
        show_rerun: false,
        save: SaveStrategy::None,
    };
    let Some(panel) = workspace.read(cx).panel::<TerminalPanel>(cx) else {
        return;
    };
    panel
        .update(cx, |panel, cx| panel.spawn_task(&spawn_task, window, cx))
        .detach_and_log_err(cx);
}

fn saved_chats_key(workspace_id: WorkspaceId) -> String {
    format!("agent_chat_panel_{}", i64::from(workspace_id))
}

#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
struct SavedChats {
    chats: Vec<String>,
    active: usize,
}

impl SavedChats {
    fn parse(value: &str) -> Self {
        serde_json::from_str(value).unwrap_or_else(|_| Self {
            chats: vec![value.to_string()],
            active: 0,
        })
    }
}

fn new_chat_menu(workspace: WeakEntity<Workspace>) -> impl IntoElement {
    PopoverMenu::new("chat-panel-new-chat")
        .trigger_with_tooltip(
            IconButton::new("chat-panel-new-chat-trigger", IconName::Plus)
                .icon_size(IconSize::Small),
            Tooltip::text(t!("New Chat")),
        )
        .anchor(gpui::Anchor::TopLeft)
        .menu(move |window, cx| {
            let workspace = workspace.clone();
            let agents = AgentChatSettings::get_global(cx).agents().to_vec();
            let custom_agents = agent_harness::load_acp_agents().agents;
            Some(ContextMenu::build(window, cx, move |menu, _, _| {
                let menu = agents.into_iter().fold(menu, |menu, kind| {
                    let workspace = workspace.clone();
                    let label = if crate::session::agent_installed(kind, None) {
                        SharedString::from(kind.label())
                    } else {
                        SharedString::from(format!(
                            "{} · {}",
                            kind.label(),
                            t!("Not Installed")
                        ))
                    };
                    menu.entry(label, None, move |window, cx| {
                        workspace
                            .update(cx, |workspace, cx| {
                                new_chat_in_panel(workspace, kind, window, cx)
                            })
                            .log_err();
                    })
                });
                let menu = custom_agents.into_iter().fold(menu, |menu, agent| {
                    let workspace = workspace.clone();
                    let id = agent.id.clone();
                    let label =
                        if crate::session::agent_installed(AgentKind::CustomAcp, Some(&agent.id)) {
                            SharedString::from(crate::agent_registry_modal::entry_label(&agent))
                        } else {
                            SharedString::from(format!(
                                "{} · {}",
                                crate::agent_registry_modal::entry_label(&agent),
                                t!("Not Installed")
                            ))
                        };
                    menu.entry(
                        label,
                        None,
                        move |window, cx| {
                            let id = id.clone();
                            workspace
                                .update(cx, |workspace, cx| {
                                    new_chat_in_panel_for(
                                        workspace,
                                        AgentKind::CustomAcp,
                                        Some(id),
                                        window,
                                        cx,
                                    )
                                })
                                .log_err();
                        },
                    )
                });
                menu.separator()
                    .entry(t!("Configure Custom Models…"), None, {
                        let workspace = workspace.clone();
                        move |window, cx| {
                            workspace
                                .update(cx, |workspace, cx| {
                                    crate::custom_model_modal::toggle(workspace, window, cx)
                                })
                                .log_err();
                        }
                    })
                    .entry(t!("Add More Agents…"), None, {
                        move |window, cx| {
                            workspace
                                .update(cx, |workspace, cx| {
                                    crate::agent_registry_modal::toggle(workspace, window, cx)
                                })
                                .log_err();
                        }
                    })
            }))
        })
}

fn tab_bar_buttons(workspace: WeakEntity<Workspace>, show_list: bool) -> AnyElement {
    let toggle_list = IconButton::new("chat-panel-toggle-list", IconName::Menu)
        .icon_size(IconSize::Small)
        .toggle_state(show_list)
        .tooltip(Tooltip::text(if show_list {
            t!("Hide Chat List")
        } else {
            t!("Show Chat List")
        }))
        .on_click({
            let workspace = workspace.clone();
            move |_, window, cx| {
                let workspace = workspace.clone();
                window.defer(cx, move |_, cx| {
                    workspace
                        .update(cx, |workspace, cx| toggle_chat_list(workspace, cx))
                        .log_err();
                });
            }
        });
    let open_in_tab = IconButton::new("chat-panel-open-in-tab", IconName::Maximize)
        .icon_size(IconSize::Small)
        .tooltip(Tooltip::text(t!("Open in Tab")))
        .on_click({
            let workspace = workspace.clone();
            move |_, window, cx| {
                let workspace = workspace.clone();
                window.defer(cx, move |window, cx| {
                    workspace
                        .update(cx, |workspace, cx| {
                            let active_chat = workspace
                                .panel::<ChatPanel>(cx)
                                .and_then(|panel| panel.read(cx).active_chat(cx));
                            if let Some(view) = active_chat {
                                move_chat_to_tab(workspace, view, window, cx);
                            }
                        })
                        .log_err();
                });
            }
        });
    let close = IconButton::new("chat-panel-close", IconName::Close)
        .icon_size(IconSize::Small)
        .tooltip(Tooltip::text(t!("Close")))
        .on_click(move |_, window, cx| {
            workspace
                .update(cx, |workspace, cx| {
                    workspace.close_panel::<ChatPanel>(window, cx)
                })
                .log_err();
        });
    h_flex()
        .gap_1()
        .child(toggle_list)
        .child(open_in_tab)
        .child(close)
        .into_any_element()
}

fn is_panel_chat(item: &dyn ItemHandle, cx: &App) -> bool {
    item.downcast::<ChatView>()
        .is_some_and(|view| !view.read(cx).is_subagent())
}

fn can_drop_in_panel(dragged: &dyn std::any::Any, _: &mut Window, cx: &mut App) -> bool {
    if let Some(tab) = dragged.downcast_ref::<DraggedTab>() {
        return is_panel_chat(tab.item.as_ref(), cx);
    }
    dragged.is::<ExternalPaths>() || dragged.is::<DraggedSelection>()
}

pub struct ChatPanel {
    workspace: WeakEntity<Workspace>,
    pane: Entity<Pane>,
    chat_list: Option<Entity<AgentPanel>>,
    restoring: bool,
}

impl ChatPanel {
    pub async fn load(
        workspace: WeakEntity<Workspace>,
        mut cx: AsyncWindowContext,
    ) -> Result<Entity<Self>> {
        let (panel, saved, store) = workspace.update_in(&mut cx, |workspace, window, cx| {
            let saved = workspace
                .database_id()
                .filter(|_| agent_chat_enabled(cx))
                .and_then(|id| {
                    KeyValueStore::global(cx)
                        .read_kvp(&saved_chats_key(id))
                        .log_err()
                        .flatten()
                })
                .map(|value| SavedChats::parse(&value));
            let weak_workspace = cx.entity().downgrade();
            let project = workspace.project().clone();
            let panel = cx.new(|cx| Self::new(weak_workspace, project, window, cx));
            (panel, saved, store_for(workspace, cx))
        })?;
        if let Some(saved) = saved {
            panel.update_in(&mut cx, |panel, window, cx| {
                panel.restore(saved, store, window, cx)
            })?;
        }
        Ok(panel)
    }

    fn new(
        workspace: WeakEntity<Workspace>,
        project: Entity<Project>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let pane = cx.new(|cx| {
            let mut pane = Pane::new(
                workspace.clone(),
                project.clone(),
                Default::default(),
                Some(Arc::new(can_drop_in_panel)),
                Box::new(gpui::NoAction),
                false,
                window,
                cx,
            );
            pane.set_can_navigate(false, cx);
            pane.display_nav_history_buttons(None);
            pane.set_should_display_tab_bar(|_, _| true);
            pane.set_can_split(Some(Arc::new(|_, _, _, _| false)));
            pane.set_can_toggle_zoom(false, cx);
            pane.set_close_pane_if_empty(false, cx);
            pane.set_zoom_out_on_close(false);
            pane.set_render_trailing_tab_button(cx, {
                let workspace = workspace.clone();
                move |_, _, _| Some(new_chat_menu(workspace.clone()).into_any_element())
            });
            pane.set_render_tab_bar_buttons(cx, {
                let workspace = workspace.clone();
                move |_, _, cx| {
                    (
                        None,
                        Some(tab_bar_buttons(workspace.clone(), chat_list_visible(cx))),
                    )
                }
            });
            if let Some(callbacks) = cx.try_global::<PaneSearchBarCallbacks>() {
                let languages = Some(project.read(cx).languages().clone());
                (callbacks.setup_search_bar)(languages, pane.toolbar(), window, cx);
            }
            pane
        });
        cx.subscribe_in(&pane, window, Self::handle_pane_event)
            .detach();
        cx.observe(&pane, |_, _, cx| cx.notify()).detach();
        Self {
            workspace,
            pane,
            chat_list: None,
            restoring: false,
        }
    }

    fn chat_list(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<AgentPanel>> {
        if let Some(list) = &self.chat_list {
            return Some(list.clone());
        }
        let workspace = self.workspace.upgrade()?;
        let languages = workspace.read(cx).app_state().languages.clone();
        let store = AgentStore::global(languages, cx);
        let project = workspace.read(cx).project().clone();
        let list = cx.new(|cx| AgentPanel::new(store, project, workspace, window, cx));
        list.update(cx, |list, _| list.set_embedded());
        self.chat_list = Some(list.clone());
        Some(list)
    }

    fn handle_pane_event(
        &mut self,
        pane: &Entity<Pane>,
        event: &pane::Event,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            pane::Event::AddItem { item } => {
                if !is_panel_chat(item.as_ref(), cx) {
                    self.move_to_center(item.boxed_clone(), window, cx);
                    return;
                }
                if let Some(view) = item.downcast::<ChatView>() {
                    view.update(cx, |view, cx| view.set_docked(true, window, cx));
                }
                if let Some(workspace) = self.workspace.upgrade() {
                    workspace.update(cx, |workspace, cx| {
                        item.added_to_pane(workspace, pane.clone(), window, cx)
                    });
                }
                self.save(cx);
            }
            pane::Event::RemovedItem { item } => {
                if let Some(view) = item.downcast::<ChatView>() {
                    view.update(cx, |view, cx| view.set_docked(false, window, cx));
                }
                self.save(cx);
                if !self.has_chats(cx) && !chat_list_visible(cx) {
                    cx.emit(PanelEvent::Close);
                }
            }
            pane::Event::ActivateItem { .. } => self.save(cx),
            _ => {}
        }
    }

    fn move_to_center(
        &self,
        item: Box<dyn ItemHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pane = self.pane.clone();
        let workspace = self.workspace.clone();
        window.defer(cx, move |window, cx| {
            pane.update(cx, |pane, cx| {
                pane.remove_item(item.item_id(), false, false, window, cx)
            });
            workspace
                .update(cx, |workspace, cx| {
                    workspace.add_item_to_active_pane(item, None, true, window, cx)
                })
                .log_err();
        });
    }

    fn restore(
        &mut self,
        saved: SavedChats,
        store: Entity<AgentStore>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.restoring = true;
        cx.spawn_in(window, async move |this, cx| {
            let open = |index: usize, cx: &mut AsyncWindowContext| {
                let opening = saved.chats.get(index).map(|id| {
                    store.update(cx, |store, cx| {
                        store.open_saved_session(id.clone().into(), cx)
                    })
                });
                async move {
                    let session = match opening {
                        Some(opening) => opening.await.log_err(),
                        None => None,
                    };
                    (index, session)
                }
            };
            let mut opening = FuturesUnordered::new();
            opening.push(open(saved.active, cx));
            let mut others_started = false;
            while let Some((index, session)) = opening.next().await {
                if let Some(session) = session {
                    let restored = this.update_in(cx, |this, window, cx| {
                        this.restore_chat(&saved, index, session, &store, window, cx)
                    });
                    if restored.is_err() {
                        return;
                    }
                }
                if !std::mem::replace(&mut others_started, true) {
                    for index in (0..saved.chats.len()).filter(|index| *index != saved.active) {
                        opening.push(open(index, cx));
                    }
                }
            }
            this.update_in(cx, |this, _, cx| {
                this.restoring = false;
                this.save(cx);
                if !this.has_chats(cx) {
                    cx.emit(PanelEvent::Close);
                }
            })
            .log_err();
        })
        .detach();
    }

    fn restore_chat(
        &mut self,
        saved: &SavedChats,
        index: usize,
        session: Entity<AgentSession>,
        store: &Entity<AgentStore>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(center) = self.workspace.upgrade().filter(|_| agent_chat_enabled(cx)) else {
            return;
        };
        let shown_in_tab = center.read(cx).items_of_type::<ChatView>(cx).any(|view| {
            let view = view.read(cx);
            view.session() == &session && !view.is_subagent()
        });
        if shown_in_tab || chat_in_pane(&self.pane, &session, cx).is_some() {
            return;
        }
        let kind = session.read(cx).kind();
        store.update(cx, |store, cx| store.update_agent_if_due(kind, cx));
        let project = center.read(cx).project().clone();
        let workspace = self.workspace.clone();
        let view =
            cx.new(|cx| ChatView::new(session, store.clone(), project, workspace, window, cx));
        view.update(cx, |view, cx| view.set_docked(true, window, cx));
        let position = self.restored_position(saved, index, cx);
        self.pane.update(cx, |pane, cx| {
            let shown = pane.active_item().map(|item| item.item_id());
            let activate = shown.is_none() || index == saved.active;
            pane.add_item_inner(
                Box::new(view),
                false,
                false,
                activate,
                Some(position),
                window,
                cx,
            );
            // The pane does not move its active index when a tab is inserted before it without activating.
            let shown_at = shown
                .filter(|_| !activate)
                .and_then(|shown| pane.items().position(|item| item.item_id() == shown));
            if let Some(shown_at) = shown_at
                && shown_at != pane.active_item_index()
            {
                pane.activate_item(shown_at, false, false, window, cx);
            }
        });
    }

    fn restored_position(&self, saved: &SavedChats, index: usize, cx: &App) -> usize {
        let saved_positions: Vec<Option<usize>> = self
            .pane
            .read(cx)
            .items()
            .map(|item| {
                let id = &item
                    .downcast::<ChatView>()?
                    .read(cx)
                    .session()
                    .read(cx)
                    .metadata()
                    .id;
                saved.chats.iter().position(|chat| chat == id)
            })
            .collect();
        let comes_before = |position: &Option<usize>| position.is_some_and(|saved| saved < index);
        let comes_after = |position: &Option<usize>| position.is_some_and(|saved| saved > index);
        match saved_positions.iter().rposition(comes_before) {
            Some(previous) => previous + 1,
            None => saved_positions
                .iter()
                .position(comes_after)
                .unwrap_or(saved_positions.len()),
        }
    }

    pub(crate) fn pane(&self) -> &Entity<Pane> {
        &self.pane
    }

    pub(crate) fn has_chats(&self, cx: &App) -> bool {
        self.pane.read(cx).items_len() > 0
    }

    pub(crate) fn active_chat(&self, cx: &App) -> Option<Entity<ChatView>> {
        self.pane.read(cx).active_item()?.downcast::<ChatView>()
    }

    fn saved_chats(&self, cx: &App) -> SavedChats {
        let pane = self.pane.read(cx);
        SavedChats {
            chats: pane
                .items_of_type::<ChatView>()
                .map(|view| view.read(cx).session().read(cx).metadata().id.clone())
                .collect(),
            active: pane.active_item_index(),
        }
    }

    fn save(&self, cx: &App) {
        if self.restoring {
            return;
        }
        let Some(workspace_id) = self
            .workspace
            .upgrade()
            .and_then(|workspace| workspace.read(cx).database_id())
        else {
            return;
        };
        let key = saved_chats_key(workspace_id);
        let saved = self.saved_chats(cx);
        let value = (!saved.chats.is_empty())
            .then(|| serde_json::to_string(&saved).log_err())
            .flatten();
        let db = KeyValueStore::global(cx);
        db::write_and_log(cx, move || async move {
            match value {
                Some(value) => db.write_kvp(key, value).await,
                None => db.delete_kvp(key).await,
            }
        });
    }
}

impl EventEmitter<PanelEvent> for ChatPanel {}

impl Focusable for ChatPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.pane.focus_handle(cx)
    }
}

impl Render for ChatPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root = cx
            .try_global::<PaneSearchBarCallbacks>()
            .map(|callbacks| (callbacks.wrap_div_with_search_actions)(div(), self.pane.clone()))
            .unwrap_or_else(div);
        let list_side = AgentChatSettings::get_global(cx).chat_panel_list_side;
        let pane = div()
            .flex_1()
            .min_w_0()
            .size_full()
            .child(self.pane.clone());
        let body = if agent_chat_enabled(cx) && chat_list_visible(cx) {
            match self.chat_list(window, cx) {
                Some(list) => {
                    let list = div()
                        .w(px(CHAT_LIST_WIDTH))
                        .h_full()
                        .flex_none()
                        .overflow_hidden()
                        .when(list_side == DockSide::Left, |element| element.border_r_1())
                        .when(list_side == DockSide::Right, |element| element.border_l_1())
                        .border_color(hairline(0.12, cx))
                        .bg(cx.theme().colors().panel_background)
                        .child(list);
                    let row = h_flex().size_full();
                    match list_side {
                        DockSide::Left => row.child(list).child(pane),
                        DockSide::Right => row.child(pane).child(list),
                    }
                    .into_any_element()
                }
                None => pane.into_any_element(),
            }
        } else {
            self.pane.clone().into_any_element()
        };
        root.key_context("ChatPanel")
            .size_full()
            .bg(cx.theme().colors().editor_background)
            .child(body)
    }
}

impl Panel for ChatPanel {
    fn persistent_name() -> &'static str {
        "Chat Panel"
    }

    fn panel_key() -> &'static str {
        CHAT_PANEL_KEY
    }

    fn position(&self, _: &Window, cx: &App) -> DockPosition {
        match AgentChatSettings::get_global(cx).chat_panel_dock {
            DockSide::Left => DockPosition::Left,
            DockSide::Right => DockPosition::Right,
        }
    }

    fn position_is_valid(&self, position: DockPosition) -> bool {
        matches!(position, DockPosition::Left | DockPosition::Right)
    }

    fn set_position(&mut self, position: DockPosition, _: &mut Window, cx: &mut Context<Self>) {
        let dock = match position {
            DockPosition::Left => DockSide::Left,
            DockPosition::Right | DockPosition::Bottom => DockSide::Right,
        };
        settings::update_settings_file(<dyn fs::Fs>::global(cx), cx, move |content, _| {
            content.agent_chat.get_or_insert_default().chat_panel_dock = Some(dock);
        });
    }

    fn default_size(&self, _: &Window, cx: &App) -> Pixels {
        if chat_list_visible(cx) {
            px(420. + CHAT_LIST_WIDTH)
        } else {
            px(420.)
        }
    }

    fn min_size(&self, _: &Window, _: &App) -> Option<Pixels> {
        Some(px(300.))
    }

    fn icon(&self, _: &Window, _: &App) -> Option<IconName> {
        None
    }

    fn icon_tooltip(&self, _: &Window, _: &App) -> Option<&'static str> {
        Some(n!("Chat Panel"))
    }

    fn toggle_action(&self) -> Box<dyn Action> {
        Box::new(ToggleChatPanel)
    }

    fn activation_priority(&self) -> u32 {
        9
    }

    fn pane(&self) -> Option<Entity<Pane>> {
        Some(self.pane.clone())
    }

    fn enabled(&self, cx: &App) -> bool {
        agent_chat_enabled(cx)
            && (self.has_chats(cx) || self.restoring || chat_list_visible(cx))
    }

    fn set_active(&mut self, active: bool, _: &mut Window, cx: &mut Context<Self>) {
        let empty =
            !self.has_chats(cx) && !self.restoring && !chat_list_visible(cx);
        if active && (empty || !agent_chat_enabled(cx)) {
            cx.emit(PanelEvent::Close);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{agent_panel::chat_view_for, session::tests::new_store};
    use gpui::{TestAppContext, VisualTestContext};
    use project::FakeFs;

    struct Setup {
        workspace: Entity<Workspace>,
        panel: Entity<ChatPanel>,
        store: Entity<AgentStore>,
        project: Entity<Project>,
        directory: tempfile::TempDir,
    }

    async fn setup(cx: &mut TestAppContext) -> (Setup, &mut VisualTestContext) {
        cx.update(|cx| {
            workspace::AppState::test(cx);
            editor::init(cx);
            init(cx);
        });
        let directory = tempfile::tempdir().expect("temporary directory");
        let store = new_store(directory.path(), cx);
        store.update(cx, |store, _| store.skip_plan_usage());
        let project = Project::test(FakeFs::new(cx.executor()), [], cx).await;
        let (multi_workspace, cx) = cx.add_window_view(|window, cx| {
            workspace::MultiWorkspace::test_new(project.clone(), window, cx)
        });
        let workspace = multi_workspace.read_with(cx, |multi, _| multi.workspace().clone());
        let panel = workspace.update_in(cx, |workspace, window, cx| {
            let weak_workspace = cx.entity().downgrade();
            let project = workspace.project().clone();
            let panel = cx.new(|cx| ChatPanel::new(weak_workspace, project, window, cx));
            workspace.add_panel(panel.clone(), window, cx);
            panel
        });
        (
            Setup {
                workspace,
                panel,
                store,
                project,
                directory,
            },
            cx,
        )
    }

    fn new_session(setup: &Setup, cx: &mut VisualTestContext) -> Entity<AgentSession> {
        setup.store.update(cx, |store, cx| {
            store.create_session(AgentKind::Claude, setup.directory.path().to_path_buf(), cx)
        })
    }

    fn open_tab(setup: &Setup, cx: &mut VisualTestContext) -> Entity<ChatView> {
        let session = new_session(setup, cx);
        setup.workspace.update_in(cx, |workspace, window, cx| {
            let weak_workspace = cx.entity().downgrade();
            let (store, project) = (setup.store.clone(), setup.project.clone());
            let view =
                cx.new(|cx| ChatView::new(session, store, project, weak_workspace, window, cx));
            workspace.add_item_to_active_pane(Box::new(view.clone()), None, true, window, cx);
            view
        })
    }

    fn dock(setup: &Setup, view: &Entity<ChatView>, cx: &mut VisualTestContext) {
        setup.workspace.update_in(cx, |workspace, window, cx| {
            move_chat_to_panel(workspace, view.clone(), window, cx)
        });
        cx.run_until_parked();
    }

    fn undock(setup: &Setup, view: &Entity<ChatView>, cx: &mut VisualTestContext) {
        setup.workspace.update_in(cx, |workspace, window, cx| {
            move_chat_to_tab(workspace, view.clone(), window, cx)
        });
        cx.run_until_parked();
    }

    fn tabs(setup: &Setup, cx: &mut VisualTestContext) -> Vec<Entity<ChatView>> {
        setup.workspace.read_with(cx, |workspace, cx| {
            workspace.items_of_type::<ChatView>(cx).collect()
        })
    }

    fn docked(setup: &Setup, cx: &mut VisualTestContext) -> Vec<Entity<ChatView>> {
        setup.panel.read_with(cx, |panel, cx| {
            panel.pane.read(cx).items_of_type::<ChatView>().collect()
        })
    }

    fn active(setup: &Setup, cx: &mut VisualTestContext) -> Option<Entity<ChatView>> {
        setup.panel.read_with(cx, |panel, cx| panel.active_chat(cx))
    }

    fn is_docked(view: &Entity<ChatView>, cx: &mut VisualTestContext) -> bool {
        view.read_with(cx, |view, _| view.is_docked())
    }

    fn panel_open(setup: &Setup, cx: &mut VisualTestContext) -> bool {
        setup
            .workspace
            .read_with(cx, |workspace, cx| panel_is_visible(workspace, cx))
    }

    #[gpui::test]
    async fn chats_move_between_tabs_and_panel_tabs(cx: &mut TestAppContext) {
        let (setup, cx) = setup(cx).await;
        set_chat_list(false, cx);
        let first = open_tab(&setup, cx);
        let second = open_tab(&setup, cx);
        dock(&setup, &first, cx);
        dock(&setup, &second, cx);
        assert!(tabs(&setup, cx).is_empty());
        assert_eq!(docked(&setup, cx), vec![first.clone(), second.clone()]);
        assert_eq!(active(&setup, cx), Some(second.clone()));
        assert!(is_docked(&first, cx) && is_docked(&second, cx));
        assert!(panel_open(&setup, cx));
        let found = setup.workspace.read_with(cx, |workspace, cx| {
            chat_view_for(workspace, first.read(cx).session(), cx)
        });
        assert_eq!(found, Some(first.clone()));

        undock(&setup, &first, cx);
        assert_eq!(tabs(&setup, cx), vec![first.clone()]);
        assert_eq!(docked(&setup, cx), vec![second.clone()]);
        assert!(!is_docked(&first, cx));
        assert!(panel_open(&setup, cx));

        undock(&setup, &second, cx);
        assert!(docked(&setup, cx).is_empty());
        assert_eq!(tabs(&setup, cx).len(), 2);
        assert!(!panel_open(&setup, cx));
    }

    #[gpui::test]
    async fn the_chat_moves_itself_both_ways(cx: &mut TestAppContext) {
        let (setup, cx) = setup(cx).await;
        let chat = open_tab(&setup, cx);
        chat.update_in(cx, |chat, window, cx| {
            chat.move_to_panel(&MoveChatToPanel, window, cx)
        });
        cx.run_until_parked();
        assert!(tabs(&setup, cx).is_empty());
        assert_eq!(docked(&setup, cx), vec![chat.clone()]);

        chat.update_in(cx, |chat, window, cx| {
            chat.move_to_tab(&MoveChatToTab, window, cx)
        });
        cx.run_until_parked();
        assert_eq!(tabs(&setup, cx), vec![chat.clone()]);
        assert!(docked(&setup, cx).is_empty());
    }

    #[gpui::test]
    async fn the_docked_flag_follows_the_pane_a_chat_is_dragged_into(cx: &mut TestAppContext) {
        let (setup, cx) = setup(cx).await;
        set_chat_list(false, cx);
        let chat = open_tab(&setup, cx);
        let center = setup
            .workspace
            .read_with(cx, |workspace, _| workspace.active_pane().clone());
        let panel_pane = setup.panel.read_with(cx, |panel, _| panel.pane.clone());
        cx.update(|window, cx| {
            workspace::move_item(&center, &panel_pane, chat.entity_id(), 0, true, window, cx)
        });
        cx.run_until_parked();
        assert!(is_docked(&chat, cx));
        assert_eq!(docked(&setup, cx), vec![chat.clone()]);

        cx.update(|window, cx| {
            workspace::move_item(&panel_pane, &center, chat.entity_id(), 0, true, window, cx)
        });
        cx.run_until_parked();
        assert!(!is_docked(&chat, cx));
        assert_eq!(tabs(&setup, cx), vec![chat]);
        assert!(!panel_open(&setup, cx));
    }

    #[gpui::test]
    async fn deleting_a_docked_chat_closes_only_its_tab(cx: &mut TestAppContext) {
        let (setup, cx) = setup(cx).await;
        let kept = open_tab(&setup, cx);
        let deleted = open_tab(&setup, cx);
        dock(&setup, &kept, cx);
        dock(&setup, &deleted, cx);
        let id = deleted.read_with(cx, |chat, cx| chat.session().read(cx).metadata().id.clone());
        setup
            .store
            .update(cx, |store, cx| store.delete_session(&id, cx));
        cx.run_until_parked();
        assert_eq!(docked(&setup, cx), vec![kept]);
        assert!(tabs(&setup, cx).is_empty());
    }

    #[gpui::test]
    async fn closing_agent_chats_empties_the_panel(cx: &mut TestAppContext) {
        let (setup, cx) = setup(cx).await;
        set_chat_list(false, cx);
        let first = open_tab(&setup, cx);
        let second = open_tab(&setup, cx);
        dock(&setup, &first, cx);
        dock(&setup, &second, cx);
        cx.update(|_, cx| cx.defer(crate::close_agent_chats));
        cx.run_until_parked();
        assert!(docked(&setup, cx).is_empty());
        assert!(tabs(&setup, cx).is_empty());
        assert!(!panel_open(&setup, cx));
    }

    #[gpui::test]
    async fn picking_a_chat_opens_it_as_a_panel_tab(cx: &mut TestAppContext) {
        let (setup, cx) = setup(cx).await;
        let first = open_tab(&setup, cx);
        dock(&setup, &first, cx);

        let unopened = new_session(&setup, cx);
        setup.workspace.update_in(cx, |workspace, window, cx| {
            show_chat_in_panel(workspace, unopened.clone(), setup.store.clone(), window, cx)
        });
        cx.run_until_parked();
        let sessions: Vec<_> = docked(&setup, cx)
            .iter()
            .map(|view| view.read_with(cx, |view, _| view.session().clone()))
            .collect();
        let first_session = first.read_with(cx, |view, _| view.session().clone());
        assert_eq!(sessions, vec![first_session.clone(), unopened.clone()]);

        setup.workspace.update_in(cx, |workspace, window, cx| {
            show_chat_in_panel(workspace, first_session, setup.store.clone(), window, cx)
        });
        cx.run_until_parked();
        assert_eq!(docked(&setup, cx).len(), 2);
        assert_eq!(active(&setup, cx), Some(first.clone()));

        let tab = open_tab(&setup, cx);
        let tab_session = tab.read_with(cx, |view, _| view.session().clone());
        setup.workspace.update_in(cx, |workspace, window, cx| {
            show_chat_in_panel(workspace, tab_session, setup.store.clone(), window, cx)
        });
        cx.run_until_parked();
        assert_eq!(docked(&setup, cx).len(), 3);
        assert_eq!(active(&setup, cx), Some(tab));
        assert!(tabs(&setup, cx).is_empty());
    }

    #[gpui::test]
    async fn closing_the_last_panel_tab_closes_the_panel(cx: &mut TestAppContext) {
        let (setup, cx) = setup(cx).await;
        set_chat_list(false, cx);
        let chat = open_tab(&setup, cx);
        dock(&setup, &chat, cx);
        let panel_pane = setup.panel.read_with(cx, |panel, _| panel.pane.clone());
        panel_pane
            .update_in(cx, |pane, window, cx| {
                pane.close_item_by_id(chat.entity_id(), workspace::SaveIntent::Skip, window, cx)
            })
            .await
            .expect("chat closes");
        cx.run_until_parked();
        assert!(docked(&setup, cx).is_empty());
        assert!(!panel_open(&setup, cx));
        assert!(
            !setup
                .panel
                .read_with(cx, |panel, cx| Panel::enabled(panel, cx))
        );
    }

    fn toggle_panel(setup: &Setup, cx: &mut VisualTestContext) {
        setup.workspace.update_in(cx, |workspace, window, cx| {
            window.focus(&workspace.active_pane().focus_handle(cx), cx)
        });
        cx.dispatch_action(ToggleChatPanel);
    }

    // Sets the global directly: persisting through the KVP store would leak
    // between tests sharing the same database.
    fn set_chat_list(shown: bool, cx: &mut VisualTestContext) {
        cx.update(|_, cx| cx.set_global(ShowChatList(shown)));
    }

    #[gpui::test]
    async fn the_chat_list_keeps_the_panel_alive(cx: &mut TestAppContext) {
        let (setup, cx) = setup(cx).await;
        set_chat_list(true, cx);
        assert!(setup.panel.read_with(cx, |panel, cx| Panel::enabled(panel, cx)));

        let chat = open_tab(&setup, cx);
        dock(&setup, &chat, cx);
        let panel_pane = setup.panel.read_with(cx, |panel, _| panel.pane.clone());
        panel_pane
            .update_in(cx, |pane, window, cx| {
                pane.close_item_by_id(chat.entity_id(), workspace::SaveIntent::Skip, window, cx)
            })
            .await
            .expect("chat closes");
        cx.run_until_parked();
        assert!(docked(&setup, cx).is_empty());
        // The embedded list keeps the panel alive without any chat tabs.
        assert!(panel_open(&setup, cx));
        assert!(setup.panel.read_with(cx, |panel, cx| Panel::enabled(panel, cx)));

        set_chat_list(false, cx);
        cx.run_until_parked();
        assert!(!setup.panel.read_with(cx, |panel, cx| Panel::enabled(panel, cx)));
    }

    #[gpui::test]
    async fn the_panel_never_opens_empty(cx: &mut TestAppContext) {
        let (setup, cx) = setup(cx).await;
        set_chat_list(false, cx);
        toggle_panel(&setup, cx);
        cx.run_until_parked();
        assert!(!panel_open(&setup, cx));

        let chat = open_tab(&setup, cx);
        dock(&setup, &chat, cx);
        assert!(panel_open(&setup, cx));
        setup.workspace.update_in(cx, |workspace, window, cx| {
            workspace.close_panel::<ChatPanel>(window, cx)
        });
        cx.run_until_parked();
        assert!(!panel_open(&setup, cx));
        toggle_panel(&setup, cx);
        cx.run_until_parked();
        assert!(panel_open(&setup, cx));

        undock(&setup, &chat, cx);
        assert!(!panel_open(&setup, cx));
        toggle_panel(&setup, cx);
        cx.run_until_parked();
        assert!(!panel_open(&setup, cx));
    }

    #[gpui::test]
    async fn toggling_a_visible_panel_hides_it(cx: &mut TestAppContext) {
        let (setup, cx) = setup(cx).await;
        set_chat_list(false, cx);
        let chat = open_tab(&setup, cx);
        dock(&setup, &chat, cx);
        assert!(panel_open(&setup, cx));

        // With focus inside the panel, toggling closes it and moves focus back
        // to the center pane.
        let panel_pane = setup.panel.read_with(cx, |panel, _| panel.pane.clone());
        panel_pane.update_in(cx, |pane, window, cx| {
            window.focus(&pane.focus_handle(cx), cx)
        });
        cx.dispatch_action(ToggleChatPanel);
        cx.run_until_parked();
        assert!(!panel_open(&setup, cx));
        let center = setup
            .workspace
            .read_with(cx, |workspace, _| workspace.active_pane().clone());
        cx.update(|window, cx| {
            assert!(center.focus_handle(cx).contains_focused(window, cx));
        });

        toggle_panel(&setup, cx);
        cx.run_until_parked();
        assert!(panel_open(&setup, cx));

        // Reopening focuses the panel, so toggling once more closes it again.
        cx.dispatch_action(ToggleChatPanel);
        cx.run_until_parked();
        assert!(!panel_open(&setup, cx));
        cx.update(|window, cx| {
            assert!(center.focus_handle(cx).contains_focused(window, cx));
        });

        // Focus inside the embedded chat list counts as panel focus too, even
        // though the list renders as a sibling of the panel's pane.
        set_chat_list(true, cx);
        setup.panel.update_in(cx, |panel, window, cx| {
            panel
                .chat_list(window, cx)
                .expect("chat list should be created");
        });
        toggle_panel(&setup, cx);
        cx.run_until_parked();
        assert!(panel_open(&setup, cx));
        let list = setup
            .panel
            .read_with(cx, |panel, _| panel.chat_list.clone())
            .expect("chat list should be created");
        list.update_in(cx, |list, window, cx| {
            window.focus(&list.focus_handle(cx), cx)
        });
        cx.dispatch_action(ToggleChatPanel);
        cx.run_until_parked();
        assert!(!panel_open(&setup, cx));
        cx.update(|window, cx| {
            assert!(center.focus_handle(cx).contains_focused(window, cx));
        });

        // The chat list keeps an empty panel alive after undocking, and the
        // toggle still works on it: reopening through the chat_list_visible
        // part of the open guard, then closing with focus in the editor.
        undock(&setup, &chat, cx);
        assert!(!panel_open(&setup, cx));
        toggle_panel(&setup, cx);
        cx.run_until_parked();
        assert!(panel_open(&setup, cx));
        toggle_panel(&setup, cx);
        cx.run_until_parked();
        assert!(!panel_open(&setup, cx));
        cx.update(|window, cx| {
            assert!(center.focus_handle(cx).contains_focused(window, cx));
        });
    }

    #[gpui::test]
    async fn chats_open_where_the_last_one_was(cx: &mut TestAppContext) {
        let (setup, cx) = setup(cx).await;
        let opens_in_panel = |cx: &mut VisualTestContext| {
            setup
                .workspace
                .read_with(cx, |workspace, cx| should_open_in_panel(workspace, cx))
        };
        assert!(!opens_in_panel(cx));

        let chat = open_tab(&setup, cx);
        dock(&setup, &chat, cx);
        assert!(opens_in_panel(cx));

        setup.workspace.update_in(cx, |workspace, window, cx| {
            workspace.close_panel::<ChatPanel>(window, cx)
        });
        assert!(opens_in_panel(cx));

        undock(&setup, &chat, cx);
        assert!(!opens_in_panel(cx));
    }

    #[gpui::test]
    async fn moving_the_only_tab_of_a_split_keeps_the_other_chats(cx: &mut TestAppContext) {
        let (setup, cx) = setup(cx).await;
        let stays = open_tab(&setup, cx);
        let in_split = open_tab(&setup, cx);
        setup.workspace.update_in(cx, |workspace, window, cx| {
            workspace.split_item(
                workspace::SplitDirection::Right,
                Box::new(in_split.clone()),
                window,
                cx,
            )
        });
        cx.run_until_parked();
        dock(&setup, &in_split, cx);
        assert_eq!(docked(&setup, cx), vec![in_split]);
        assert_eq!(tabs(&setup, cx), vec![stays]);
    }

    #[gpui::test]
    async fn an_empty_panel_is_disabled_so_its_dock_moves_on(cx: &mut TestAppContext) {
        let (setup, cx) = setup(cx).await;
        set_chat_list(false, cx);
        let enabled = |cx: &mut VisualTestContext| {
            setup
                .panel
                .read_with(cx, |panel, cx| Panel::enabled(panel, cx))
        };
        assert!(!enabled(cx));
        let chat = open_tab(&setup, cx);
        dock(&setup, &chat, cx);
        assert!(enabled(cx));
        undock(&setup, &chat, cx);
        assert!(!enabled(cx));
        assert!(!panel_open(&setup, cx));
    }

    #[gpui::test]
    async fn the_panel_remembers_its_tabs_and_the_active_one(cx: &mut TestAppContext) {
        let (setup, cx) = setup(cx).await;
        let first = open_tab(&setup, cx);
        let second = open_tab(&setup, cx);
        dock(&setup, &first, cx);
        dock(&setup, &second, cx);
        setup.workspace.update_in(cx, |workspace, window, cx| {
            reveal_chat(workspace, &first, window, cx)
        });
        cx.run_until_parked();
        let id = |view: &Entity<ChatView>, cx: &mut VisualTestContext| {
            view.read_with(cx, |view, cx| view.session().read(cx).metadata().id.clone())
        };
        let expected = SavedChats {
            chats: vec![id(&first, cx), id(&second, cx)],
            active: 0,
        };
        let saved = setup.panel.read_with(cx, |panel, cx| panel.saved_chats(cx));
        assert_eq!(saved, expected);
        let encoded = serde_json::to_string(&saved).expect("saved chats encode");
        assert_eq!(SavedChats::parse(&encoded), expected);
    }

    #[gpui::test]
    async fn restoring_reopens_saved_tabs_except_ones_open_elsewhere(cx: &mut TestAppContext) {
        let (setup, cx) = setup(cx).await;
        let first = new_session(&setup, cx);
        let second = new_session(&setup, cx);
        let in_tab = open_tab(&setup, cx);
        let id = |session: &Entity<AgentSession>, cx: &mut VisualTestContext| {
            session.read_with(cx, |session, _| session.metadata().id.clone())
        };
        let in_tab_session = in_tab.read_with(cx, |view, _| view.session().clone());
        let saved = SavedChats {
            chats: vec![id(&first, cx), id(&in_tab_session, cx), id(&second, cx)],
            active: 2,
        };
        setup.panel.update_in(cx, |panel, window, cx| {
            panel.restore(saved, setup.store.clone(), window, cx)
        });
        cx.run_until_parked();
        let restored: Vec<_> = docked(&setup, cx)
            .iter()
            .map(|view| view.read_with(cx, |view, _| view.session().clone()))
            .collect();
        assert_eq!(restored, vec![first, second.clone()]);
        let active_session =
            active(&setup, cx).map(|view| view.read_with(cx, |view, _| view.session().clone()));
        assert_eq!(active_session, Some(second));
        assert!(docked(&setup, cx).iter().all(|view| is_docked(view, cx)));
        assert_eq!(tabs(&setup, cx), vec![in_tab]);
    }

    #[gpui::test]
    async fn restoring_shows_the_active_chat_first_and_keeps_the_saved_order(
        cx: &mut TestAppContext,
    ) {
        use std::{cell::RefCell, rc::Rc};

        let (setup, cx) = setup(cx).await;
        let sessions = [
            new_session(&setup, cx),
            new_session(&setup, cx),
            new_session(&setup, cx),
        ];
        let ids: Vec<String> = sessions
            .iter()
            .map(|session| session.read_with(cx, |session, _| session.metadata().id.clone()))
            .collect();
        let panel_pane = setup.panel.read_with(cx, |panel, _| panel.pane.clone());
        let added = Rc::new(RefCell::new(Vec::new()));
        let _subscription = cx.update(|_, cx| {
            let added = added.clone();
            cx.subscribe(&panel_pane, move |_, event: &pane::Event, cx| {
                if let pane::Event::AddItem { item } = event
                    && let Some(view) = item.downcast::<ChatView>()
                {
                    let id = view.read(cx).session().read(cx).metadata().id.clone();
                    added.borrow_mut().push(id);
                }
            })
        });

        let saved = SavedChats {
            chats: ids.clone(),
            active: 1,
        };
        setup.panel.update_in(cx, |panel, window, cx| {
            panel.restore(saved, setup.store.clone(), window, cx)
        });
        cx.run_until_parked();

        assert_eq!(added.borrow().first(), Some(&ids[1]));
        assert_eq!(added.borrow().len(), 3);
        let restored: Vec<_> = docked(&setup, cx)
            .iter()
            .map(|view| view.read_with(cx, |view, _| view.session().clone()))
            .collect();
        assert_eq!(restored, sessions.to_vec());
        let active_session =
            active(&setup, cx).map(|view| view.read_with(cx, |view, _| view.session().clone()));
        assert_eq!(active_session, Some(sessions[1].clone()));
        let saved = setup.panel.read_with(cx, |panel, cx| {
            assert!(!panel.restoring);
            panel.saved_chats(cx)
        });
        assert_eq!(
            saved,
            SavedChats {
                chats: ids,
                active: 1
            }
        );
    }

    #[gpui::test]
    async fn only_chat_tabs_can_be_dropped_into_the_panel(cx: &mut TestAppContext) {
        let (setup, cx) = setup(cx).await;
        let chat = open_tab(&setup, cx);
        let center = setup
            .workspace
            .read_with(cx, |workspace, _| workspace.active_pane().clone());
        let other = cx.new(workspace::item::test::TestItem::new);
        let dragged = |item: Box<dyn workspace::ItemHandle>| DraggedTab {
            pane: center.clone(),
            item,
            ix: 0,
            detail: 0,
            is_active: true,
        };
        let chat_tab = dragged(Box::new(chat));
        let other_tab = dragged(Box::new(other));
        cx.update(|window, cx| {
            assert!(can_drop_in_panel(&chat_tab, window, cx));
            assert!(!can_drop_in_panel(&other_tab, window, cx));
            assert!(can_drop_in_panel(&ExternalPaths::default(), window, cx));
            let entry = project::ProjectEntryId::from_usize(1);
            assert!(!can_drop_in_panel(&entry, window, cx));
        });
    }

    #[gpui::test]
    async fn anything_but_a_chat_landing_in_the_panel_moves_to_the_center(cx: &mut TestAppContext) {
        let (setup, cx) = setup(cx).await;
        let chat = open_tab(&setup, cx);
        dock(&setup, &chat, cx);
        let file = cx.new(workspace::item::test::TestItem::new);
        let panel_pane = setup.panel.read_with(cx, |panel, _| panel.pane.clone());
        panel_pane.update_in(cx, |pane, window, cx| {
            pane.add_item(Box::new(file.clone()), true, true, None, window, cx)
        });
        cx.run_until_parked();
        assert_eq!(docked(&setup, cx), vec![chat]);
        let in_center = setup.workspace.read_with(cx, |workspace, cx| {
            workspace
                .active_pane()
                .read(cx)
                .index_for_item(&file)
                .is_some()
        });
        assert!(in_center);
        assert!(panel_open(&setup, cx));
    }

    #[test]
    fn a_single_saved_chat_from_before_tabs_still_restores() {
        assert_eq!(
            SavedChats::parse("chat-1"),
            SavedChats {
                chats: vec!["chat-1".into()],
                active: 0,
            }
        );
    }
}
