use agent_harness::custom::{
    CustomApiFormat, CustomModelConfig, CustomModelsConfig, load_custom_models,
    save_custom_models,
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

use crate::{
    agent_panel::store_for,
    chat_style::{hairline, ink, text_faint},
    session::AgentStore,
};

const MODAL_WIDTH: f32 = 560.;
const LIST_MAX_HEIGHT: f32 = 380.;

/// Adds, edits and removes the models behind the Custom Model agent.
pub(crate) struct CustomModelModal {
    store: WeakEntity<AgentStore>,
    models: Vec<CustomModelConfig>,
    /// `None` shows the list; `Some(None)` creates a model, `Some(Some(index))` edits one.
    editing: Option<Option<usize>>,
    /// The API format chosen in the form, applied on save.
    form_format: CustomApiFormat,
    base_url_editor: Entity<Editor>,
    model_id_editor: Entity<Editor>,
    display_name_editor: Entity<Editor>,
    api_key_editor: Entity<Editor>,
    context_window_editor: Entity<Editor>,
    temperature_editor: Entity<Editor>,
    max_tokens_editor: Entity<Editor>,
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
        CustomModelModal::new(store, window, cx)
    });
}

impl CustomModelModal {
    fn new(store: WeakEntity<AgentStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let base_url_editor = cx.new(|cx| Editor::single_line(window, cx));
        let model_id_editor = cx.new(|cx| Editor::single_line(window, cx));
        let display_name_editor = cx.new(|cx| Editor::single_line(window, cx));
        let api_key_editor = cx.new(|cx| Editor::single_line(window, cx));
        let context_window_editor = cx.new(|cx| Editor::single_line(window, cx));
        let temperature_editor = cx.new(|cx| Editor::single_line(window, cx));
        let max_tokens_editor = cx.new(|cx| Editor::single_line(window, cx));
        let mut modal = Self {
            store,
            models: Vec::new(),
            editing: None,
            form_format: CustomApiFormat::default(),
            base_url_editor,
            model_id_editor,
            display_name_editor,
            api_key_editor,
            context_window_editor,
            temperature_editor,
            max_tokens_editor,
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
        self.models = load_custom_models().models;
    }

    fn open_form(&mut self, index: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        self.error = None;
        self.pending_delete = None;
        let entry = index.and_then(|index| self.models.get(index));
        self.form_format = entry.map_or(CustomApiFormat::default(), |entry| entry.api_format);
        let fields = [
            (
                &self.base_url_editor,
                entry.map(|entry| entry.base_url.clone()),
            ),
            (
                &self.model_id_editor,
                entry.map(|entry| entry.model_id.clone()),
            ),
            (
                &self.display_name_editor,
                entry.and_then(|entry| {
                    (!entry.display_name.is_empty()).then_some(entry.display_name.clone())
                }),
            ),
            (
                &self.api_key_editor,
                entry.map(|entry| entry.api_key.clone()),
            ),
            (
                &self.context_window_editor,
                entry.and_then(|entry| entry.context_window.map(|value| value.to_string())),
            ),
            (
                &self.temperature_editor,
                entry.and_then(|entry| entry.temperature.map(|value| value.to_string())),
            ),
            (
                &self.max_tokens_editor,
                entry.and_then(|entry| entry.max_tokens.map(|value| value.to_string())),
            ),
        ];
        for (editor, text) in fields {
            editor.update(cx, |editor, cx| {
                editor.set_text(text.unwrap_or_default(), window, cx);
            });
        }
        self.editing = Some(index);
        self.model_id_editor.update(cx, |editor, cx| {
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
        let base_url = read(&self.base_url_editor);
        let model_id = read(&self.model_id_editor);
        let display_name = read(&self.display_name_editor);
        let api_key = read(&self.api_key_editor);
        let context_window = match self.optional_number(
            &self.context_window_editor,
            cx,
            t!("The context window must be a positive whole number"),
        ) {
            Ok(value) => value,
            Err(error) => {
                self.error = Some(error);
                cx.notify();
                return;
            }
        };
        let max_tokens = match self.optional_number(
            &self.max_tokens_editor,
            cx,
            t!("Max output tokens must be a positive whole number"),
        ) {
            Ok(value) => value,
            Err(error) => {
                self.error = Some(error);
                cx.notify();
                return;
            }
        };
        let temperature = match self.optional_fraction(
            &self.temperature_editor,
            cx,
            t!("Temperature must be a number between 0 and 2"),
        ) {
            Ok(value) => value,
            Err(error) => {
                self.error = Some(error);
                cx.notify();
                return;
            }
        };
        if let Some(error) = validate(&base_url, &model_id) {
            self.error = Some(error);
            cx.notify();
            return;
        }
        let mut entry = match index {
            Some(index) => self.models[index].clone(),
            None => CustomModelConfig::default(),
        };
        entry.api_format = self.form_format;
        entry.base_url = base_url;
        entry.model_id = model_id;
        entry.display_name = display_name;
        entry.api_key = api_key;
        entry.context_window = context_window;
        entry.temperature = temperature;
        entry.max_tokens = max_tokens;
        match index {
            Some(index) => self.models[index] = entry,
            None => self.models.push(entry),
        }
        if let Err(error) = save_custom_models(&CustomModelsConfig {
            models: self.models.clone(),
        }) {
            self.error = Some(error.into());
            cx.notify();
            return;
        }
        self.refresh_store(cx);
        self.close_form(window, cx);
    }

    fn delete(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.pending_delete.as_deref() == Some(id) {
            self.models.retain(|model| model.id != id);
            if save_custom_models(&CustomModelsConfig {
                models: self.models.clone(),
            })
            .is_err()
            {
                self.reload();
            } else {
                self.refresh_store(cx);
            }
            self.pending_delete = None;
            cx.notify();
        } else {
            self.pending_delete = Some(id.to_owned());
            cx.notify();
        }
    }

    fn refresh_store(&self, cx: &mut App) {
        if let Some(store) = self.store.upgrade() {
            store.update(cx, |store, cx| store.refresh_custom_models(cx));
        }
    }

    /// Reads an optional positive whole number; `Err` carries the message
    /// to show next to the form.
    fn optional_number(
        &self,
        editor: &Entity<Editor>,
        cx: &App,
        invalid: SharedString,
    ) -> Result<Option<u64>, SharedString> {
        let text = editor.read(cx).text(cx).trim().to_string();
        if text.is_empty() {
            return Ok(None);
        }
        match text.parse::<u64>() {
            Ok(value) if value > 0 => Ok(Some(value)),
            _ => Err(invalid),
        }
    }

    /// Reads an optional number in `0.0..=2.0` (the temperature range).
    fn optional_fraction(
        &self,
        editor: &Entity<Editor>,
        cx: &App,
        invalid: SharedString,
    ) -> Result<Option<f64>, SharedString> {
        let text = editor.read(cx).text(cx).trim().to_string();
        if text.is_empty() {
            return Ok(None);
        }
        match text.parse::<f64>() {
            Ok(value) if (0.0..=2.0).contains(&value) => Ok(Some(value)),
            _ => Err(invalid),
        }
    }

    fn render_list_row(&self, index: usize, cx: &Context<Self>) -> impl IntoElement {
        let entry = &self.models[index];
        let confirming = self.pending_delete.as_deref() == Some(entry.id.as_str());
        let id = entry.id.clone();
        div()
            .id(format!("custom-model-row-{index}"))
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
                            .child(entry.label()),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(text_faint(cx))
                            .truncate()
                            .child(format!("{} · {}", entry.model_id, entry.base_url)),
                    ),
            )
            .child(
                IconButton::new(format!("delete-custom-model-{index}"), IconName::Trash)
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
            Some(_) => t!("Edit Custom Model"),
            None => t!("Add Custom Model"),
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
            .child(field_label(t!("API format"), cx))
            .child(
                h_flex().gap_2().children(CustomApiFormat::ALL.map(|format| {
                    let selected = self.form_format == format;
                    let label = match format {
                        CustomApiFormat::OpenAi => t!("OpenAI Chat Completions"),
                        CustomApiFormat::Anthropic => t!("Anthropic Messages"),
                    };
                    ui::Button::new(
                        SharedString::from(format!("custom-api-format-{}", format.label())),
                        label,
                    )
                    .style(if selected {
                        ui::ButtonStyle::Filled
                    } else {
                        ui::ButtonStyle::Subtle
                    })
                    .size(ui::ButtonSize::Medium)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.form_format = format;
                        cx.notify();
                    }))
                })),
            )
            .child(field_label(t!("Request URL"), cx))
            .child(
                div()
                    .rounded_md()
                    .border_1()
                    .border_color(hairline(0.5, cx))
                    .child(self.base_url_editor.clone()),
            )
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(text_faint(cx))
                    .child(t!(
                        "The API address, e.g. https://api.example.com — the version prefix is detected automatically"
                    )),
            )
            .child(field_label(t!("Model ID"), cx))
            .child(
                div()
                    .rounded_md()
                    .border_1()
                    .border_color(hairline(0.5, cx))
                    .child(self.model_id_editor.clone()),
            )
            .child(field_label(t!("Display name"), cx))
            .child(
                div()
                    .rounded_md()
                    .border_1()
                    .border_color(hairline(0.5, cx))
                    .child(self.display_name_editor.clone()),
            )
            .child(field_label(t!("API key"), cx))
            .child(editor_box(&self.api_key_editor, cx))
            .child(field_label(t!("Context window"), cx))
            .child(editor_box(&self.context_window_editor, cx))
            .child(field_label(t!("Temperature"), cx))
            .child(editor_box(&self.temperature_editor, cx))
            .child(field_label(t!("Max output tokens"), cx))
            .child(editor_box(&self.max_tokens_editor, cx));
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
                    ui::Button::new("cancel-custom-model", t!("Cancel"))
                        .style(ui::ButtonStyle::Subtle)
                        .size(ui::ButtonSize::Medium)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.close_form(window, cx);
                        })),
                )
                .child(
                    ui::Button::new("save-custom-model", t!("Save"))
                        .style(ui::ButtonStyle::Filled)
                        .size(ui::ButtonSize::Medium)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.confirm(window, cx);
                        })),
                ),
        )
        .when_some(index, |form, index| {
            let id = self.models[index].id.clone();
            let confirming = self.pending_delete.as_deref() == Some(id.as_str());
            form.child(
                div()
                    .id(format!("remove-custom-model-{index}"))
                    .text_size(px(11.))
                    .text_color(text_faint(cx))
                    .cursor_pointer()
                    .hover(|style| style.text_color(cx.theme().status().error))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.delete(&id, cx);
                    }))
                    .child(if confirming {
                        t!("Click again to delete this model")
                    } else {
                        t!("Delete this model")
                    }),
            )
        })
    }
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

fn validate(base_url: &str, model_id: &str) -> Option<SharedString> {
    if model_id.is_empty() {
        return Some(t!("Enter a model ID"));
    }
    if !base_url.starts_with("http://") && !base_url.starts_with("https://") {
        return Some(t!("The request URL must start with http:// or https://"));
    }
    None
}

impl Render for CustomModelModal {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let editing = self.editing;
        let empty = self.models.is_empty();
        v_flex()
            .key_context("CustomModelModal")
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
                            .child(t!("Custom Models")),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(11.))
                            .text_color(text_faint(cx))
                            .truncate()
                            .child(t!("Chat with any OpenAI-compatible API")),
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
                        .when(empty, |list| {
                            list.child(
                                div()
                                    .px_2()
                                    .py_3()
                                    .text_size(px(12.5))
                                    .text_color(text_faint(cx))
                                    .child(t!(
                                        "No custom models yet. Add one to chat with your own API."
                                    )),
                            )
                        })
                        .child(
                            div()
                                .id("custom-model-list")
                                .overflow_y_scroll()
                                .track_scroll(&self.scroll_handle)
                                .max_h(px(LIST_MAX_HEIGHT))
                                .gap_1()
                                .children((0..self.models.len()).map(|index| {
                                    self.render_list_row(index, cx)
                                })),
                        )
                        .child(
                            h_flex()
                                .px_2()
                                .pb_3()
                                .pt_2()
                                .child(
                                    ui::Button::new("add-custom-model", t!("Add Model"))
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

impl EventEmitter<DismissEvent> for CustomModelModal {}

impl Focusable for CustomModelModal {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl ModalView for CustomModelModal {}
