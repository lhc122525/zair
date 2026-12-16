use std::collections::{HashMap, HashSet};

use agent_harness::{
    ACP_PRESETS, AcpHarness, AcpPreset, CustomAcpAgent, Harness as _, RegistryEntry, RegistryLaunch,
    ensure_icon, fetch_registry, install_registry_agent, launch_on_current_platform,
    launch_runner_installed, load_acp_agents, load_cached_registry, registry_cache_fresh,
    remove_installed_binary, save_acp_agents,
};
use editor::{Editor, EditorEvent};
use gpui::{
    AnyElement, App, AppContext as _, Context, DismissEvent, Entity, EventEmitter, FocusHandle,
    Focusable, FontWeight, IntoElement, ParentElement, Render, ScrollHandle, SharedString, Styled,
    Subscription, TextStyleRefinement, WeakEntity, Window, div, px,
};
use i18n::t;
use theme::ActiveTheme as _;
use ui::{IconButton, IconButtonShape, IconName, prelude::*};
use workspace::{ModalView, Workspace};

use crate::{agent_panel::store_for, chat_style::{hairline, ink, text_faint}, session::AgentStore};

const MODAL_WIDTH: f32 = 720.;
const LIST_MAX_HEIGHT: f32 = 460.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RegistryFilter {
    All,
    Installed,
    NotInstalled,
}

/// Adds, edits, installs and removes the ACP agents shown in the new chat menu.
pub(crate) struct AgentRegistryModal {
    store: WeakEntity<AgentStore>,
    agents: Vec<CustomAcpAgent>,
    /// The official registry entries; empty until the cache or network provides them.
    entries: Vec<RegistryEntry>,
    fetching: bool,
    fetch_failed: bool,
    icons: HashMap<String, SharedString>,
    installing: HashSet<String>,
    query: Entity<Editor>,
    filter: RegistryFilter,
    /// `None` shows the list; `Some(None)` adds an agent, `Some(Some(index))` edits one.
    editing: Option<Option<usize>>,
    name_editor: Entity<Editor>,
    command_editor: Entity<Editor>,
    args_editor: Entity<Editor>,
    error: Option<SharedString>,
    pending_delete: Option<String>,
    focus_handle: FocusHandle,
    scroll_handle: ScrollHandle,
    _subscriptions: Vec<Subscription>,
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
        let query = cx.new(|cx| {
            let mut editor = Editor::single_line(window, cx);
            editor.set_placeholder_text(&t!("Search agents…"), window, cx);
            editor.set_text_style_refinement(TextStyleRefinement {
                font_size: Some(px(13.).into()),
                ..Default::default()
            });
            editor
        });
        let name_editor = cx.new(|cx| Editor::single_line(window, cx));
        let command_editor = cx.new(|cx| Editor::single_line(window, cx));
        let args_editor = cx.new(|cx| Editor::single_line(window, cx));
        let mut modal = Self {
            store,
            agents: Vec::new(),
            entries: load_cached_registry().unwrap_or_default(),
            fetching: false,
            fetch_failed: false,
            icons: HashMap::new(),
            installing: HashSet::new(),
            query,
            filter: RegistryFilter::All,
            editing: None,
            name_editor,
            command_editor,
            args_editor,
            error: None,
            pending_delete: None,
            focus_handle: cx.focus_handle(),
            scroll_handle: ScrollHandle::new(),
            _subscriptions: Vec::new(),
        };
        modal._subscriptions = vec![cx.subscribe(&modal.query, |this, _, event: &EditorEvent, cx| {
            if matches!(event, EditorEvent::BufferEdited) {
                this.scroll_handle = ScrollHandle::new();
                cx.notify();
            }
        })];
        modal.reload();
        if !registry_cache_fresh() {
            modal.start_fetch(cx);
        } else {
            modal.start_icon_load(cx);
        }
        modal
            .query
            .update(cx, |editor, cx| editor.focus_handle(cx).focus(window, cx));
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

    fn start_fetch(&mut self, cx: &mut Context<Self>) {
        if self.fetching {
            return;
        }
        self.fetching = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = gpui_tokio::Tokio::spawn(cx, fetch_registry())
                .await
                .map_err(|error| error.to_string())
                .and_then(|inner| inner);
            if this
                .update(cx, |this, cx| {
                    this.fetching = false;
                    match result {
                        Ok(entries) => {
                            this.fetch_failed = false;
                            this.entries = entries;
                            this.entries
                                .sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
                            this.start_icon_load(cx);
                        }
                        Err(error) => {
                            if this.entries.is_empty() {
                                this.fetch_failed = true;
                            }
                            log::info!("refreshing the ACP registry failed: {error}");
                        }
                    }
                    cx.notify();
                })
                .is_err()
            {
                log::debug!("the agent registry modal closed during its first fetch");
            }
        })
        .detach();
    }

    fn start_icon_load(&mut self, cx: &mut Context<Self>) {
        let wanted: Vec<(String, String)> = self
            .entries
            .iter()
            .filter_map(|entry| {
                entry
                    .icon
                    .clone()
                    .map(|url| (entry.id.clone(), url))
            })
            .filter(|(id, _)| !self.icons.contains_key(id))
            .collect();
        if wanted.is_empty() {
            return;
        }
        cx.spawn(async move |this, cx| {
            for (id, url) in wanted {
                let key = id.clone();
                let svg = gpui_tokio::Tokio::spawn(cx, async move {
                    ensure_icon(&id, &url).await.and_then(|path| {
                        std::fs::read_to_string(path)
                            .map(|svg| svg.into())
                            .map_err(|error| error.to_string())
                    })
                })
                .await
                .map_err(|error| error.to_string())
                .and_then(|inner| inner);
                if let Ok(svg) = svg
                    && this
                        .update(cx, |this, cx| {
                            this.icons.insert(key, svg);
                            cx.notify();
                        })
                        .is_err()
                {
                    return;
                }
            }
        })
        .detach();
    }

    fn added_agent_index(&self, entry: &RegistryEntry) -> Option<usize> {
        self.agents.iter().position(|agent| {
            agent.registry_id.as_deref() == Some(entry.id.as_str()) || agent.name == entry.name
        })
    }

    fn install(&mut self, entry: RegistryEntry, cx: &mut Context<Self>) {
        let launch = launch_on_current_platform(&entry);
        if matches!(launch, RegistryLaunch::Unsupported)
            || self.added_agent_index(&entry).is_some()
        {
            return;
        }
        let registry_id = entry.id.clone();
        if !self.installing.insert(registry_id.clone()) {
            return;
        }
        self.error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = gpui_tokio::Tokio::spawn(
                cx,
                async move { install_registry_agent(&entry, &launch).await },
            )
            .await
            .map_err(|error| error.to_string())
            .and_then(|inner| inner);
            if this
                .update(cx, |this, cx| {
                    this.installing.remove(&registry_id);
                    match result {
                        Ok(agent) => {
                            this.agents.push(agent);
                            this.save(cx);
                        }
                        Err(error) => this.error = Some(error.into()),
                    }
                    cx.notify();
                })
                .is_err()
            {
                log::debug!("the agent registry modal closed during an install");
            }
        })
        .detach();
    }

    fn delete(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.pending_delete.as_deref() == Some(id) {
            let removed = self.agents.iter().find(|agent| agent.id == id).cloned();
            self.agents.retain(|agent| agent.id != id);
            self.save(cx);
            if self.error.is_some() {
                self.reload();
            }
            self.pending_delete = None;
            if let Some(removed) = removed.filter(|removed| removed.registry_id.is_some()) {
                cx.background_spawn(async move {
                    remove_installed_binary(&removed);
                })
                .detach();
            }
            cx.notify();
        } else {
            self.pending_delete = Some(id.to_owned());
            cx.notify();
        }
    }

    fn filtered_indices(&self, cx: &App) -> Vec<usize> {
        let query = self.query.read(cx).text(cx).trim().to_lowercase();
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| {
                let query_matches = query.is_empty()
                    || entry.name.to_lowercase().contains(&query)
                    || entry.id.contains(&query)
                    || entry.description.to_lowercase().contains(&query);
                let added = self.added_agent_index(entry).is_some();
                query_matches
                    && match self.filter {
                        RegistryFilter::All => true,
                        RegistryFilter::Installed => added,
                        RegistryFilter::NotInstalled => !added,
                    }
            })
            .map(|(index, _)| index)
            .collect()
    }

    fn preset_row(&self, preset_index: usize, cx: &Context<Self>) -> impl IntoElement {
        let preset = &ACP_PRESETS[preset_index];
        let added = self
            .agents
            .iter()
            .any(|agent| agent.is_preset(preset) || agent.name == preset.name);
        let installed = AcpHarness::from_spec(CustomAcpAgent::from_preset(preset).spec())
            .installed();
        div()
            .id(format!("acp-preset-{preset_index}"))
            .px_2()
            .py_1p5()
            .rounded_md()
            .hover(|style| style.bg(ink(0.08, cx)))
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(preset) = ACP_PRESETS.get(preset_index) {
                    this.add_preset(preset, cx);
                }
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

    fn render_search_row(&self, cx: &Context<Self>) -> Div {
        h_flex()
            .px_2()
            .pt_2()
            .gap_2()
            .items_center()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .rounded_md()
                    .border_1()
                    .border_color(hairline(0.5, cx))
                    .child(self.query.clone()),
            )
            .child(self.filter_button(RegistryFilter::All, t!("All"), cx))
            .child(self.filter_button(RegistryFilter::Installed, t!("Installed"), cx))
            .child(self.filter_button(RegistryFilter::NotInstalled, t!("Not Installed"), cx))
    }

    fn filter_button(
        &self,
        target: RegistryFilter,
        label: SharedString,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let active = self.filter == target;
        div()
            .id(format!("registry-filter-{:?}", target))
            .px_2()
            .py_1()
            .rounded_md()
            .text_size(px(12.))
            .cursor_pointer()
            .when(active, |style| {
                style.bg(ink(0.14, cx)).text_color(ink(0.95, cx))
            })
            .when(!active, |style| {
                style
                    .text_color(text_faint(cx))
                    .hover(|hovered| hovered.bg(ink(0.08, cx)))
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.filter != target {
                    this.filter = target;
                    this.scroll_handle = ScrollHandle::new();
                    cx.notify();
                }
            }))
            .child(label)
    }

    fn registry_row(&self, index: usize, cx: &Context<Self>) -> impl IntoElement {
        let entry = &self.entries[index];
        let launch = launch_on_current_platform(entry);
        let added = self.added_agent_index(entry);
        let installing = self.installing.contains(&entry.id);
        let unsupported = matches!(launch, RegistryLaunch::Unsupported);
        let runner_missing = !unsupported && !launch_runner_installed(&launch);
        let icon = match self.icons.get(&entry.id) {
            Some(svg) => Icon::from_external_svg(svg.clone())
                .size(IconSize::Medium)
                .into_any_element(),
            None => Icon::new(IconName::Sparkle)
                .size(IconSize::Medium)
                .into_any_element(),
        };
        div()
            .id(format!("registry-agent-{}", entry.id))
            .px_2()
            .py_1p5()
            .rounded_md()
            .flex()
            .items_start()
            .gap_2()
            .hover(|style| style.bg(ink(0.08, cx)))
            .child(
                div()
                    .w(px(18.))
                    .flex_none()
                    .pt(px(1.))
                    .flex()
                    .justify_center()
                    .child(icon),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .gap_1p5()
                            .items_center()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(ink(0.9, cx))
                                    .truncate()
                                    .child(entry.name.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(text_faint(cx))
                                    .child(format!("v{}", entry.version)),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(text_faint(cx))
                            .truncate()
                            .child(entry.description.clone()),
                    )
                    .child(
                        h_flex()
                            .gap_1()
                            .items_center()
                            .mt_0p5()
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(text_faint(cx))
                                    .child(format!("ID: {}", entry.id)),
                            )
                            .children(self.render_links(entry, cx)),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .items_end()
                    .gap_1()
                    .pt(px(1.))
                    .children(self.render_action(entry, added, installing, unsupported, cx))
                    .when(runner_missing, |row| {
                        row.child(
                            div()
                                .text_size(px(10.5))
                                .text_color(text_faint(cx))
                                .child(match launch {
                                    RegistryLaunch::Npx { .. } => {
                                        t!("requires npx (install Node.js first)")
                                    }
                                    RegistryLaunch::Uvx { .. } => {
                                        t!("requires uvx (install uv first)")
                                    }
                                    _ => t!("No build for this platform"),
                                }),
                        )
                    }),
            )
    }

    fn render_links(&self, entry: &RegistryEntry, cx: &Context<Self>) -> Vec<AnyElement> {
        let mut links = Vec::new();
        for (icon, key, url) in [
            (IconName::Github, t!("Repository"), entry.repository.clone()),
            (IconName::Link, t!("Website"), entry.website.clone()),
            (IconName::Book, t!("License"), entry.license_url.clone()),
        ] {
            let Some(url) = url else { continue };
            links.push(
                IconButton::new(format!("registry-{}-{}", entry.id, key), icon)
                    .shape(IconButtonShape::Square)
                    .icon_size(IconSize::XSmall)
                    .tooltip(ui::Tooltip::text(key))
                    .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&url)))
                    .into_any_element(),
            );
        }
        links
    }

    fn render_action(
        &self,
        entry: &RegistryEntry,
        added: Option<usize>,
        installing: bool,
        unsupported: bool,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        if unsupported {
            return vec![div()
                .text_size(px(11.5))
                .text_color(text_faint(cx))
                .child(t!("Unavailable"))
                .into_any_element()];
        }
        if installing {
            return vec![div()
                .text_size(px(11.5))
                .text_color(text_faint(cx))
                .child(t!("Installing…"))
                .into_any_element()];
        }
        let registry_id = entry.id.clone();
        if let Some(agent_index) = added {
            let confirming = self
                .agents
                .get(agent_index)
                .is_some_and(|agent| self.pending_delete.as_deref() == Some(agent.id.as_str()));
            return vec![ui::Button::new(format!("remove-{}", entry.id), if confirming {
                t!("Click again to remove")
            } else {
                t!("Remove")
            })
            .style(ui::ButtonStyle::Subtle)
            .size(ui::ButtonSize::Compact)
            .on_click(cx.listener(move |this, _, _, cx| {
                let id = this.agents.get(agent_index).map(|agent| agent.id.clone());
                if let Some(id) = id {
                    this.delete(&id, cx);
                }
            }))
            .into_any_element()];
        }
        vec![ui::Button::new(format!("install-{}", entry.id), t!("Install"))
            .style(ui::ButtonStyle::Filled)
            .size(ui::ButtonSize::Compact)
            .on_click(cx.listener(move |this, _, _, cx| {
                let entry = this.entries.iter().find(|candidate| candidate.id == registry_id);
                if let Some(entry) = entry {
                    this.install(entry.clone(), cx);
                }
            }))
            .into_any_element()]
    }

    fn render_registry_page(&self, cx: &Context<Self>) -> Div {
        let indices = self.filtered_indices(cx);
        let empty = self.agents.is_empty();
        v_flex()
            .px_2()
            .py_1()
            .gap_1()
            .child(self.render_search_row(cx))
            .when_some(self.error.clone(), |page, error| {
                page.child(
                    div()
                        .px_2()
                        .text_size(px(11.5))
                        .text_color(cx.theme().status().error)
                        .child(error),
                )
            })
            .when(self.entries.is_empty(), |page| {
                page.children(self.render_fallback(cx))
            })
            .when(!self.entries.is_empty(), |page| {
                page.child(
                    div()
                        .id("registry-list")
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll_handle)
                        .max_h(px(LIST_MAX_HEIGHT))
                        .gap_0p5()
                        .children(indices.iter().map(|&index| self.registry_row(index, cx)))
                        .when(indices.is_empty(), |list| {
                            list.child(
                                div()
                                    .px_2()
                                    .py_3()
                                    .text_size(px(12.5))
                                    .text_color(text_faint(cx))
                                    .child(t!("No agents match your search.")),
                            )
                        }),
                )
            })
            .child(
                div()
                    .px_2()
                    .pt_3()
                    .text_size(px(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(ink(0.75, cx))
                    .child(t!("Your agents")),
            )
            .when(empty, |page| {
                page.child(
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
            .children((0..self.agents.len()).map(|index| self.render_list_row(index, cx)))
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
            )
    }

    /// Shown while the official registry hasn't loaded: the bundled presets,
    /// plus a loading hint or the fetch failure with a retry.
    fn render_fallback(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let mut elements = Vec::new();
        if let Some(status) = self.render_fetch_status(cx) {
            elements.push(status);
        }
        elements.push(
            div()
                .px_2()
                .pt_2()
                .text_size(px(12.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(ink(0.75, cx))
                .child(t!("Presets"))
                .into_any_element(),
        );
        elements.push(
            div()
                .id("acp-preset-list")
                .overflow_y_scroll()
                .track_scroll(&self.scroll_handle)
                .max_h(px(LIST_MAX_HEIGHT))
                .gap_1()
                .children((0..ACP_PRESETS.len()).map(|index| self.preset_row(index, cx)))
                .into_any_element(),
        );
        elements
    }

    fn render_fetch_status(&self, cx: &Context<Self>) -> Option<AnyElement> {
        if self.fetching {
            return Some(
                div()
                    .px_2()
                    .pt_2()
                    .text_size(px(11.5))
                    .text_color(text_faint(cx))
                    .child(t!("Loading the agent registry…"))
                    .into_any_element(),
            );
        }
        if self.fetch_failed {
            return Some(
                h_flex()
                    .px_2()
                    .pt_2()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(cx.theme().status().error)
                            .child(t!("Failed to load the agent registry. Check your connection and try again.")),
                    )
                    .child(
                        ui::Button::new("retry-registry", t!("Retry"))
                            .style(ui::ButtonStyle::Subtle)
                            .size(ui::ButtonSize::Compact)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.start_fetch(cx);
                            })),
                    )
                    .into_any_element(),
            );
        }
        None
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
        cx.notify();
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
                None => this.child(self.render_registry_page(cx)),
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
