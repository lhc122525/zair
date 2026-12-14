use agent_harness::{
    ACP_PRESETS, AcpHarness, AcpPreset, CustomAcpAgent, Harness as _, load_acp_agents,
    save_acp_agents,
};
use editor::Editor;
use gpui::{
    App, AppContext as _, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable,
    FontWeight, IntoElement, ParentElement, Render, ScrollHandle, SharedString, Styled, WeakEntity,
    Window, div, px,
};
use i18n::t;
use theme::ActiveTheme as _;
use ui::{IconButton, IconButtonShape, prelude::*};
use workspace::{ModalView, Workspace};

use crate::{agent_panel::store_for, chat_style::{hairline, ink, text_faint}, session::AgentStore};

const MODAL_WIDTH: f32 = 560.;
const LIST_MAX_HEIGHT: f32 = 380.;

/// Adds, edits and removes the ACP agents shown in the new chat menu.
pub(crate) struct AgentRegistryModal {
    store: WeakEntity<AgentStore>,
    agents: Vec<CustomAcpAgent>,
    /// `None` shows the list; `Some(None)` adds an agent, `Some(Some(index))` edits one.
    editing: Option<Option<usize>>,
    name_editor: Entity<Editor>,
    command_editor: Entity<Editor>,
    args_editor: Entity<Editor>,
    error: Option<SharedString>,
    pending_delete: Option<String>,
    focus_handle: FocusHandle,
    scroll_handle: ScrollHandle,
}

pub(crate) fn toggle(
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let store = store_for(workspace, cx).downgrade();
    workspace.toggle_modal(window, cx, |window, cx| {
        AgentRegistryModal::new(store, window, cx)
    });
}

impl AgentRegistryModal {
    fn new(store: WeakEntity<AgentStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name_editor = cx.new(|cx| Editor::single_line(window, cx));
        let command_editor = cx.new(|cx| Editor::single_line(window, cx));
        let args_editor = cx.new(|cx| Editor::single_line(window, cx));
        let mut modal = Self {
            store,
            agents: Vec::new(),
            editing: None,
            name_editor,
            command_editor,
            args_editor,
            error: None,
            pending_delete: None,
            focus_handle: cx.focus_handle(),
            scroll_handle: ScrollHandle::new(),
        };
        modal.reload();
        cx.focus_self(window);
        modal
    }

    fn reload(&mut self) {
        self.agents = load_acp_agents().agents;
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if let Err(error) = save_acp_agents(&agent_harness::AcpAgentsConfig {
            agents: self.agents.clone(),
        }) {
            self.error = Some(error.into());
            cx.notify();
            return;
        }
        if let Some(store) = self.store.upgrade() {
            store.update(cx, |store, cx| store.refresh_custom_agents(cx));
        }
    }

    fn open_form(&mut self, index: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        self.error = None;
        self.pending_delete = None;
        let entry = index.and_then(|index| self.agents.get(index));
        let fields = [
            (&self.name_editor, entry.map(|entry| entry.name.clone())),
            (&self.command_editor, entry.map(|entry| entry.command.clone())),
            (
                &self.args_editor,
                entry.map(|entry| entry.args.join(" ")),
            ),
        ];
        for (editor, text) in fields {
            editor.update(cx, |editor, cx| {
                editor.set_text(text.unwrap_or_default(), window, cx);
            });
        }
        self.editing = Some(index);
        self.command_editor.update(cx, |editor, cx| {
            editor.focus_handle(cx).focus(window, cx);
        });
        cx.notify();
    }

    fn close_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editing = None;
        self.error = None;
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.editing else {
            return;
        };
        self.error = None;
        let read = |editor: &Entity<Editor>| editor.read(cx).text(cx).trim().to_string();
        let name = read(&self.name_editor);
        let command = read(&self.command_editor);
        let args: Vec<String> = read(&self.args_editor)
            .split_whitespace()
            .map(str::to_owned)
            .collect();
        if command.is_empty() {
            self.error = Some(t!("Enter the agent's command"));
            cx.notify();
            return;
        }
        let mut entry = match index {
            Some(index) => self.agents[index].clone(),
            None => CustomAcpAgent::default(),
        };
        entry.name = name;
        entry.command = command;
        entry.args = args;
        match index {
            Some(index) => self.agents[index] = entry,
            None => self.agents.push(entry),
        }
        self.save(cx);
        self.close_form(window, cx);
    }

    fn add_preset(&mut self, preset: &AcpPreset, cx: &mut Context<Self>) {
        if self
            .agents
            .iter()
            .any(|agent| agent.is_preset(preset) || agent.name == preset.name)
        {
            return;
        }
        self.agents.push(CustomAcpAgent::from_preset(preset));
        self.save(cx);
    }

    fn delete(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.pending_delete.as_deref() == Some(id) {
            self.agents.retain(|agent| agent.id != id);
            self.save(cx);
            if self.error.is_some() {
                self.reload();
            }
            self.pending_delete = None;
            cx.notify();
        } else {
            self.pending_delete = Some(id.to_owned());
            cx.notify();
        }
    }

    fn preset_row(&self, preset_index: usize, cx: &Context<Self>) -> impl IntoElement {
        let preset = &ACP_PRESETS[preset_index];
        let added = self
            .agents
            .iter()
            .any(|agent| agent.is_preset(preset) || agent.name == preset.name);
        let installed = AcpHarness::from_spec(CustomAcpAgent::from_preset(preset).spec())
            .installed();
        let format_args = preset
            .args
            .iter()
            .map(|arg| format!(" {arg}"))
            .collect::<String>();
        div()
            .id(format!("acp-preset-{preset_index}"))
            .px_2()
            .py_1p5()
            .rounded_md()
            .hover(|style| style.bg(ink(0.08, cx)))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.add_preset(preset, cx);
            }))
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(ink(0.9, cx))
                            .truncate()
                            .child(preset.name),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(text_faint(cx))
                            .truncate()
                            .child(if installed {
                                i18n::translate(preset.note)
                            } else {
                                i18n::translate(preset.install_hint)
                            }),
                    ),
            )
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(text_faint(cx))
                    .truncate()
                    .max_w(px(160.))
                    .child(format!("{}{format_args}", preset.program)),
            )
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(if added {
                        text_faint(cx)
                    } else if installed {
                        cx.theme().status().success
                    } else {
                        text_faint(cx)
                    })
                    .child(if added {
                        t!("Added")
                    } else if installed {
                        t!("Detected")
                    } else {
                        t!("Add")
                    }),
            )
    }

    fn render_list_row(&self, index: usize, cx: &Context<Self>) -> impl IntoElement {
        let entry = &self.agents[index];
        let confirming = self.pending_delete.as_deref() == Some(entry.id.as_str());
        let id = entry.id.clone();
        div()
            .id(format!("acp-agent-row-{index}"))
            .px_2()
            .py_1p5()
            .rounded_md()
            .hover(|style| style.bg(ink(0.08, cx)))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_form(Some(index), window, cx);
            }))
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(ink(0.9, cx))
                            .truncate()
                            .child(entry_label(entry)),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(text_faint(cx))
                            .truncate()
                            .child(command_summary(entry)),
                    ),
            )
            .child(
                IconButton::new(format!("delete-acp-agent-{index}"), IconName::Trash)
                    .shape(IconButtonShape::Square)
                    .tooltip(ui::Tooltip::text(if confirming {
                        t!("Click again to delete")
                    } else {
                        t!("Delete")
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.delete(&id, cx);
                    })),
            )
    }

    fn render_form(&self, index: Option<usize>, cx: &mut Context<Self>) -> Div {
        let title = match index {
            Some(_) => t!("Edit Agent"),
            None => t!("Add Agent"),
        };
        let mut form = v_flex()
            .px_3()
            .pb_3()
            .gap_2()
            .child(
                div()
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(ink(0.92, cx))
                    .child(title),
            )
            .child(field_label(t!("Display name"), cx))
            .child(editor_box(&self.name_editor, cx))
            .child(field_label(t!("Command"), cx))
            .child(editor_box(&self.command_editor, cx))
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(text_faint(cx))
                    .child(t!(
                        "The program to spawn, e.g. gemini — a full path also works"
                    )),
            )
            .child(field_label(t!("Arguments"), cx))
            .child(editor_box(&self.args_editor, cx))
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(text_faint(cx))
                    .child(t!("Arguments are split on spaces, e.g. --acp --model flash")),
            );
        if let Some(error) = &self.error {
            form = form.child(
                div()
                    .text_size(px(12.))
                    .text_color(cx.theme().status().error)
                    .child(error.clone()),
            );
        }
        form.child(
            h_flex()
                .justify_end()
                .gap_2()
                .child(
                    ui::Button::new("cancel-acp-agent", t!("Cancel"))
                        .style(ui::ButtonStyle::Subtle)
                        .size(ui::ButtonSize::Medium)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.close_form(window, cx);
                        })),
                )
                .child(
                    ui::Button::new("save-acp-agent", t!("Save"))
                        .style(ui::ButtonStyle::Filled)
                        .size(ui::ButtonSize::Medium)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.confirm(window, cx);
                        })),
                ),
        )
        .when_some(index, |form, index| {
            let id = self.agents[index].id.clone();
            let confirming = self.pending_delete.as_deref() == Some(id.as_str());
            form.child(
                div()
                    .id(format!("remove-acp-agent-{index}"))
                    .text_size(px(11.))
                    .text_color(text_faint(cx))
                    .cursor_pointer()
                    .hover(|style| style.text_color(cx.theme().status().error))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.delete(&id, cx);
                    }))
                    .child(if confirming {
                        t!("Click again to delete this agent")
                    } else {
                        t!("Delete this agent")
                    }),
            )
        })
    }
}

pub(crate) fn entry_label(entry: &CustomAcpAgent) -> String {
    let name = entry.name.trim();
    if name.is_empty() {
        entry.command.trim().to_owned()
    } else {
        name.to_owned()
    }
}

fn command_summary(entry: &CustomAcpAgent) -> String {
    if entry.args.is_empty() {
        return entry.command.trim().to_owned();
    }
    format!("{} {}", entry.command.trim(), entry.args.join(" "))
}

fn editor_box(editor: &Entity<Editor>, cx: &App) -> Div {
    div()
        .rounded_md()
        .border_1()
        .border_color(hairline(0.5, cx))
        .child(editor.clone())
}

fn field_label(label: SharedString, cx: &App) -> Div {
    div()
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(ink(0.75, cx))
        .child(label)
}

impl Render for AgentRegistryModal {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let editing = self.editing;
        let empty = self.agents.is_empty();
        v_flex()
            .key_context("AgentRegistryModal")
            .on_action(cx.listener(|this, _: &menu::Cancel, window, cx| {
                if this.editing.is_some() {
                    this.close_form(window, cx);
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
                            .child(t!("Agent Registry")),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(11.))
                            .text_color(text_faint(cx))
                            .truncate()
                            .child(t!("Run any Agent Client Protocol CLI as an agent")),
                    ),
            )
            .child(div().h(px(1.)).bg(hairline(0.5, cx)))
            .map(|this| match editing {
                Some(index) => this.child(self.render_form(index, cx)),
                None => this.child(
                    v_flex()
                        .px_2()
                        .py_1()
                        .gap_1()
                        .child(
                            div()
                                .px_2()
                                .pt_2()
                                .text_size(px(12.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(ink(0.75, cx))
                                .child(t!("Presets")),
                        )
                        .child(
                            div()
                                .id("acp-preset-list")
                                .overflow_y_scroll()
                                .track_scroll(&self.scroll_handle)
                                .max_h(px(LIST_MAX_HEIGHT))
                                .gap_1()
                                .children((0..ACP_PRESETS.len()).map(|index| {
                                    self.preset_row(index, cx)
                                })),
                        )
                        .child(
                            div()
                                .px_2()
                                .pt_3()
                                .text_size(px(12.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(ink(0.75, cx))
                                .child(t!("Your agents")),
                        )
                        .when(empty, |list| {
                            list.child(
                                div()
                                    .px_2()
                                    .py_2()
                                    .text_size(px(12.5))
                                    .text_color(text_faint(cx))
                                    .child(t!(
                                        "No agents yet. Add a preset above or any ACP CLI you use."
                                    )),
                            )
                        })
                        .children((0..self.agents.len()).map(|index| {
                            self.render_list_row(index, cx)
                        }))
                        .child(
                            h_flex()
                                .px_2()
                                .pb_3()
                                .pt_2()
                                .child(
                                    ui::Button::new("add-acp-agent", t!("Add Agent"))
                                        .style(ui::ButtonStyle::Filled)
                                        .size(ui::ButtonSize::Medium)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.open_form(None, window, cx);
                                        })),
                                ),
                        ),
                ),
            })
    }
}

impl EventEmitter<DismissEvent> for AgentRegistryModal {}

impl Focusable for AgentRegistryModal {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl ModalView for AgentRegistryModal {}
