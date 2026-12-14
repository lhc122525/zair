use std::path::{Path, PathBuf};

use crate::{
    AgentKind, ConfirmSkillName,
    chat_style::{hairline, ink, text_faint, wash},
    session::{AgentStore, SkillCatalog},
};
use editor::Editor;
use gpui::{
    App, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, IntoElement,
    ParentElement, PathPromptOptions, Render, ScrollHandle, SharedString, Styled, WeakEntity,
    Window, div, px,
};
use i18n::t;
use project::Project;
use ui::{IconButton, IconButtonShape, prelude::*};
use util::ResultExt;
use workspace::{ModalView, OpenOptions, OpenVisible, Workspace};

const MODAL_WIDTH: f32 = 560.;
const LIST_MAX_HEIGHT: f32 = 380.;

/// A skill as shown in the management modal, with a resolvable file location.
struct SkillRow {
    name: String,
    description: String,
    enabled: bool,
    file: Option<PathBuf>,
    /// Directory to remove when deleting this skill; only set for skills
    /// that live inside the project.
    skill_dir: Option<PathBuf>,
    source: SkillSource,
    /// A user-level copy of this skill exists and can be imported into the project.
    user_copyable: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum SkillSource {
    Project,
    External,
    Unknown,
}

impl SkillSource {
    fn label(self) -> SharedString {
        match self {
            SkillSource::Project => t!("Project"),
            SkillSource::External => t!("External"),
            SkillSource::Unknown => t!("Agent"),
        }
    }
}

pub(crate) struct SkillsModal {
    kind: AgentKind,
    custom_agent_id: Option<String>,
    cwd: PathBuf,
    store: Entity<AgentStore>,
    workspace: WeakEntity<Workspace>,
    project: Entity<Project>,
    name_editor: Entity<Editor>,
    creating: bool,
    error: Option<SharedString>,
    /// Name of the skill awaiting delete confirmation.
    pending_delete: Option<String>,
    scroll_handle: ScrollHandle,
    focus_handle: FocusHandle,
}

impl SkillsModal {
    pub(crate) fn open(
        kind: AgentKind,
        custom_agent_id: Option<String>,
        cwd: PathBuf,
        store: Entity<AgentStore>,
        workspace: WeakEntity<Workspace>,
        project: Entity<Project>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let name_editor = cx.new(|cx| {
            let mut editor = Editor::single_line(window, cx);
            editor.set_placeholder_text(t!("lowercase-with-hyphens").as_ref(), window, cx);
            editor
        });
        let workspace_handle = workspace.clone();
        workspace
            .update(cx, |workspace, cx| {
                workspace.toggle_modal(window, cx, |window, cx| {
                    Self::new(
                        kind,
                        custom_agent_id,
                        cwd,
                        store.clone(),
                        workspace_handle.clone(),
                        project.clone(),
                        name_editor.clone(),
                        window,
                        cx,
                    )
                });
            })
            .log_err();
    }

    fn new(
        kind: AgentKind,
        custom_agent_id: Option<String>,
        cwd: PathBuf,
        store: Entity<AgentStore>,
        workspace: WeakEntity<Workspace>,
        project: Entity<Project>,
        name_editor: Entity<Editor>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        let mut modal = Self {
            kind,
            custom_agent_id,
            cwd,
            store,
            workspace,
            project,
            name_editor,
            creating: false,
            error: None,
            pending_delete: None,
            scroll_handle: ScrollHandle::new(),
            focus_handle: cx.focus_handle(),
        };
        modal.ensure_loaded(cx);
        cx.focus_self(window);
        modal
    }

    fn ensure_loaded(&mut self, cx: &mut Context<Self>) {
        let kind = self.kind;
        let custom = self.custom_agent_id.clone();
        let cwd = self.cwd.clone();
        let loaded = self.store.update(cx, |store, _| {
            if kind == AgentKind::Claude {
                store
                    .commands(kind, custom.as_deref(), &cwd)
                    .is_some_and(|catalog| catalog.loaded)
            } else {
                store
                    .skills(kind, custom.as_deref(), &cwd)
                    .is_some_and(|catalog: &SkillCatalog| catalog.loaded)
            }
        });
        if !loaded {
            self.refresh_catalog(cx);
        }
    }

    fn refresh_catalog(&mut self, cx: &mut Context<Self>) {
        let kind = self.kind;
        let custom = self.custom_agent_id.clone();
        let cwd = self.cwd.clone();
        self.store.update(cx, |store, cx| {
            if kind == AgentKind::Claude {
                store.refresh_commands(kind, custom.as_deref(), cwd, cx);
            } else {
                store.refresh_skills(kind, custom.as_deref(), cwd, cx);
            }
        });
    }

    fn is_loading(&self, cx: &App) -> bool {
        let store = self.store.read(cx);
        let custom = self.custom_agent_id.as_deref();
        if self.kind == AgentKind::Claude {
            store
                .commands(self.kind, custom, &self.cwd)
                .is_some_and(|catalog| catalog.is_loading())
        } else {
            store
                .skills(self.kind, custom, &self.cwd)
                .is_some_and(|catalog: &SkillCatalog| catalog.is_loading())
        }
    }

    fn skill_rows(&self, cx: &App) -> Vec<SkillRow> {
        let store = self.store.read(cx);
        let custom = self.custom_agent_id.as_deref();
        if self.kind == AgentKind::Claude {
            let Some(catalog) = store.commands(self.kind, custom, &self.cwd) else {
                return Vec::new();
            };
            catalog
                .commands
                .iter()
                .filter(|command| command.is_skill)
                .map(|command| {
                    let file = self
                        .cwd
                        .join(".claude")
                        .join("skills")
                        .join(&command.name)
                        .join("SKILL.md");
                    let exists = file.is_file();
                    let user_copyable = !exists
                        && util::paths::home_dir()
                            .join(".claude")
                            .join("skills")
                            .join(&command.name)
                            .join("SKILL.md")
                            .is_file();
                    let skill_dir = exists.then(|| file.parent().map(Path::to_path_buf)).flatten();
                    SkillRow {
                        name: command.name.clone(),
                        description: command.description.clone(),
                        enabled: true,
                        file: exists.then(|| file.clone()),
                        skill_dir: skill_dir.filter(|dir| {
                            dir.starts_with(&self.cwd) && dir != &self.cwd
                        }),
                        source: if exists {
                            SkillSource::Project
                        } else {
                            SkillSource::Unknown
                        },
                        user_copyable,
                    }
                })
                .collect()
        } else {
            let Some(catalog) = store.skills(self.kind, custom, &self.cwd) else {
                return Vec::new();
            };
            catalog
                .skills
                .iter()
                .map(|skill| {
                    let file = skill
                        .path
                        .as_deref()
                        .map(Path::new)
                        .filter(|path| path.is_absolute())
                        .map(Path::to_path_buf);
                    let source = match &file {
                        Some(file) if file.starts_with(&self.cwd) => SkillSource::Project,
                        Some(_) => SkillSource::External,
                        None => SkillSource::Unknown,
                    };
                    let skill_dir = file
                        .as_ref()
                        .and_then(|file| file.parent())
                        .filter(|dir| {
                            dir.join("SKILL.md").is_file()
                                && dir.starts_with(&self.cwd)
                                && dir != &self.cwd
                        })
                        .map(Path::to_path_buf);
                    SkillRow {
                        name: skill.name.clone(),
                        description: skill.description.clone(),
                        enabled: skill.enabled,
                        skill_dir,
                        file,
                        source,
                        user_copyable: false,
                    }
                })
                .collect()
        }
    }

    fn project_path_for(&self, file: &Path, cx: &App) -> Option<project::ProjectPath> {
        let (worktree, relative) = self.project.read(cx).find_worktree(file, cx)?;
        let worktree_id = worktree.read(cx).id();
        Some(project::ProjectPath {
            worktree_id,
            path: relative.as_ref().to_rel_path_buf().into(),
        })
    }

    fn open_skill(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.error = None;
        let Some(file) = self
            .skill_rows(cx)
            .into_iter()
            .find(|row| row.name == name)
            .and_then(|row| row.file)
        else {
            self.error = Some(t!("Skill file not found on disk"));
            cx.notify();
            return;
        };
        // Skills may live outside the workspace (user-level or another agent's
        // directory); those are opened by absolute path instead of via the project.
        let opened = if let Some(project_path) = self.project_path_for(&file, cx) {
            self.workspace.update(cx, |workspace, cx| {
                workspace
                    .open_path_preview(project_path, None, false, false, true, window, cx)
                    .detach_and_log_err(cx);
            })
        } else {
            self.workspace.update(cx, |workspace, cx| {
                workspace
                    .open_abs_path(
                        file.clone(),
                        OpenOptions {
                            visible: Some(OpenVisible::All),
                            ..Default::default()
                        },
                        window,
                        cx,
                    )
                    .detach_and_log_err(cx);
            })
        };
        if opened.is_ok() {
            cx.emit(DismissEvent);
        } else {
            self.error = Some(t!("No workspace available to open the skill"));
        }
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
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    fn confirm_skill_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.creating {
            return;
        }
        self.error = None;
        let raw = self.name_editor.read(cx).text(cx);
        let name = raw.trim().to_string();
        if let Some(error) = validate_skill_name(&name) {
            self.error = Some(error);
            cx.notify();
            return;
        }
        let skills_dir = self.cwd.join(".claude").join("skills").join(&name);
        let file = skills_dir.join("SKILL.md");
        if file.exists() {
            self.error = Some(t!("A skill with this name already exists"));
            cx.notify();
            return;
        }
        let template = skill_template(&name);
        if let Err(error) = std::fs::create_dir_all(&skills_dir).and_then(|()| {
            std::fs::write(&file, template)
        }) {
            self.error = Some(SharedString::from(format!("{error}")));
            cx.notify();
            return;
        }
        self.refresh_catalog(cx);
        self.clear_creating(window, cx);
        let Some(project_path) = self.project_path_for(&file, cx) else {
            self.error = Some(t!("Created, but the file is outside this workspace"));
            cx.notify();
            return;
        };
        let opened = self.workspace.update(cx, |workspace, cx| {
            workspace
                .open_path_preview(project_path, None, false, false, true, window, cx)
                .detach_and_log_err(cx);
        });
        if opened.is_err() {
            self.error = Some(t!("Created, but no workspace is available to open it"));
        }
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
        let Some(dir) = self
            .skill_rows(cx)
            .into_iter()
            .find(|row| row.name == name)
            .and_then(|row| row.skill_dir)
        else {
            self.error = Some(t!("This skill cannot be deleted from the project"));
            cx.notify();
            return;
        };
        // Guards: only ever remove `<cwd>/.claude/skills/<name>`-like
        // directories that live inside the project and match the skill name.
        if dir == self.cwd
            || !dir.starts_with(&self.cwd)
            || dir.file_name().is_none_or(|file_name| file_name != std::ffi::OsStr::new(&name))
        {
            self.error = Some(t!("Refusing to delete an unexpected directory"));
            cx.notify();
            return;
        }
        if let Err(error) = std::fs::remove_dir_all(&dir) {
            self.error = Some(SharedString::from(format!("{error}")));
            cx.notify();
            return;
        }
        self.refresh_catalog(cx);
        cx.notify();
    }

    fn copy_user_skill_to_project(&mut self, name: &str, cx: &mut Context<Self>) {
        self.error = None;
        let source = util::paths::home_dir()
            .join(".claude")
            .join("skills")
            .join(name);
        if !source.join("SKILL.md").is_file() {
            self.error = Some(t!("User-level skill not found"));
            cx.notify();
            return;
        }
        let target = self.cwd.join(".claude").join("skills").join(name);
        if target.exists() {
            self.error = Some(t!("A skill with this name already exists"));
            cx.notify();
            return;
        }
        if let Err(error) = copy_dir(&source, &target) {
            self.error = Some(SharedString::from(format!("{error}")));
            cx.notify();
            return;
        }
        self.refresh_catalog(cx);
        cx.notify();
    }

    fn import_skill(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.error = None;
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: true,
            multiple: false,
            prompt: Some(t!("Pick a skill folder or its SKILL.md")),
        });
        cx.spawn_in(window, async move |this, cx| {
            let path = picked
                .await
                .ok()
                .and_then(|result| result.log_err())
                .flatten()
                .and_then(|mut paths| paths.pop());
            let Some(path) = path else {
                return;
            };
            this.update_in(cx, |this, window, cx| {
                this.finish_import(path, window, cx);
            })
            .log_err();
        })
        .detach();
    }

    fn finish_import(&mut self, picked: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.error = None;
        let source_dir = if picked.is_dir() {
            Some(picked)
        } else {
            picked.parent().map(Path::to_path_buf)
        };
        let Some(source_dir) = source_dir.filter(|dir| dir.join("SKILL.md").is_file()) else {
            self.error = Some(t!("Selected folder does not contain a SKILL.md"));
            cx.notify();
            return;
        };
        let name = std::fs::read_to_string(source_dir.join("SKILL.md"))
            .ok()
            .and_then(|content| frontmatter_name(&content))
            .or_else(|| {
                source_dir
                    .file_name()
                    .map(|file_name| file_name.to_string_lossy().into_owned())
            });
        let Some(name) = name else {
            self.error = Some(t!("Could not determine the skill name"));
            cx.notify();
            return;
        };
        if let Some(error) = validate_skill_name(&name) {
            self.error = Some(error);
            cx.notify();
            return;
        }
        let target = self.cwd.join(".claude").join("skills").join(&name);
        if target.exists() {
            self.error = Some(t!("A skill with this name already exists"));
            cx.notify();
            return;
        }
        if let Err(error) = copy_dir(&source_dir, &target) {
            self.error = Some(SharedString::from(format!("{error}")));
            cx.notify();
            return;
        }
        self.refresh_catalog(cx);
        if let Some(project_path) = self.project_path_for(&target.join("SKILL.md"), cx) {
            let workspace = self.workspace.clone();
            workspace
                .update(cx, |workspace, cx| {
                    workspace
                        .open_path_preview(project_path, None, false, false, true, window, cx)
                        .detach_and_log_err(cx);
                })
                .log_err();
        }
        cx.notify();
    }

    fn render_row(&self, row: &SkillRow, cx: &Context<Self>) -> impl IntoElement {
        let open_enabled = row.file.is_some();
        let name = row.name.clone();
        let muted = text_faint(cx);
        let ink_color = ink(0.85, cx);
        let source = row.source.label();
        let source_alpha = if row.source == SkillSource::Project {
            0.12
        } else {
            0.08
        };
        let open_tooltip = if open_enabled {
            t!("Open SKILL.md")
        } else {
            t!("SKILL.md not found on disk")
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
                            .bg(ink(source_alpha, cx))
                            .text_size(px(10.5))
                            .text_color(muted)
                            .child(source),
                    )
                    .when(!row.enabled, |row| {
                        row.child(
                            div()
                                .px_1p5()
                                .py_0p5()
                                .rounded_sm()
                                .bg(ink(0.08, cx))
                                .text_size(px(10.5))
                                .text_color(muted)
                                .child(t!("Disabled")),
                        )
                    })
                    .child(
                        h_flex()
                            .flex_1()
                            .justify_end()
                            .gap_0p5()
                            .children(row.user_copyable.then(|| {
                                IconButton::new(
                                    SharedString::from(format!("copy-skill-{name}")),
                                    IconName::Copy,
                                )
                                .shape(IconButtonShape::Square)
                                .tooltip(ui::Tooltip::text(t!("Copy to project")))
                                .on_click({
                                    let name = name.clone();
                                    cx.listener(move |this, _, _, cx| {
                                        this.copy_user_skill_to_project(&name, cx);
                                    })
                                })
                            }))
                            .child({
                                let confirming = self.pending_delete.as_deref() == Some(name.as_str());
                                if confirming {
                                    h_flex()
                                        .gap_0p5()
                                        .items_center()
                                        .child(
                                            div()
                                                .text_size(px(11.))
                                                .text_color(cx.theme().status().error)
                                                .child(t!("Delete this skill?")),
                                        )
                                        .child(
                                            IconButton::new(
                                                SharedString::from(format!("confirm-delete-{name}")),
                                                IconName::Trash,
                                            )
                                            .shape(IconButtonShape::Square)
                                            .icon_color(ui::Color::Error)
                                            .tooltip(ui::Tooltip::text(t!("Delete permanently")))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.confirm_delete(cx);
                                            })),
                                        )
                                        .child(
                                            IconButton::new(
                                                SharedString::from(format!("cancel-delete-{name}")),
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
                                        SharedString::from(format!("delete-skill-{name}")),
                                        IconName::Trash,
                                    )
                                    .shape(IconButtonShape::Square)
                                    .disabled(row.skill_dir.is_none())
                                    .tooltip(ui::Tooltip::text(if row.skill_dir.is_some() {
                                        t!("Delete this skill")
                                    } else {
                                        t!("Only project skills can be deleted here")
                                    }))
                                    .on_click({
                                        let name = name.clone();
                                        cx.listener(move |this, _, _, cx| {
                                            this.request_delete(&name, cx);
                                        })
                                    })
                                    .into_any_element()
                                }
                            })
                            .child(
                                IconButton::new(
                                    SharedString::from(format!("open-skill-{name}")),
                                    IconName::ArrowUpRight,
                                )
                                .shape(IconButtonShape::Square)
                                .disabled(!open_enabled)
                                .tooltip(ui::Tooltip::text(open_tooltip))
                                .on_click({
                                    cx.listener(move |this, _, window, cx| {
                                        this.open_skill(&name, window, cx);
                                    })
                                }),
                            ),
                    ),
            )
            .when(!row.description.is_empty(), |element| {
                element.child(
                    div()
                        .text_size(px(11.5))
                        .text_color(muted)
                        .max_w_full()
                        .truncate()
                        .child(row.description.clone()),
                )
            })
    }
}

fn validate_skill_name(name: &str) -> Option<SharedString> {
    if name.is_empty() {
        return Some(t!("Enter a skill name"));
    }
    if name.len() > 64 {
        return Some(t!("Skill name must be 64 characters or fewer"));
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

fn skill_template(name: &str) -> String {
    format!(
        "---\nname: {name}\ndescription: TODO: describe when the agent should use this skill\n---\n\n# {name}\n\nDescribe how the agent should carry out this skill.\n"
    )
}

/// Recursively copies a skill directory; symlinked files are copied by content.
fn copy_dir(source: &Path, target: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(target)?;
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        let entry_type = entry.file_type()?;
        let destination = target.join(entry.file_name());
        if entry_type.is_dir() {
            copy_dir(&entry.path(), &destination)?;
        } else {
            std::fs::copy(entry.path(), &destination)?;
        }
    }
    Ok(())
}

/// Reads `name:` out of a SKILL.md frontmatter block, if present.
fn frontmatter_name(content: &str) -> Option<String> {
    let mut lines = content.lines();
    if lines.next()?.trim() != "---" {
        return None;
    }
    lines
        .by_ref()
        .take_while(|line| line.trim() != "---")
        .find_map(|line| {
            let line = line.trim();
            let value = line.strip_prefix("name:")?.trim().trim_matches('"');
            (!value.is_empty()).then(|| value.to_string())
        })
}

impl Render for SkillsModal {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = self.skill_rows(cx);
        let loading = self.is_loading(cx);
        let empty = rows.is_empty();
        let can_create = self.cwd.is_dir();
        let error_color = cx.theme().status().error;

        v_flex()
            .key_context("SkillsModal")
            .on_action(cx.listener(|this, _: &ConfirmSkillName, window, cx| {
                this.confirm_skill_name(window, cx);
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
                        v_flex().gap_0p5().child(
                            div()
                                .text_size(px(14.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(ink(0.92, cx))
                                .child(t!("Skills")),
                        ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(11.))
                            .text_color(text_faint(cx))
                            .truncate()
                            .child(format!("{} · {}", self.kind.label(), self.cwd.display())),
                    )
                    .child(
                        IconButton::new("refresh-skills", IconName::RotateCw)
                            .shape(IconButtonShape::Square)
                            .tooltip(ui::Tooltip::text(t!("Refresh skill list")))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.error = None;
                                this.refresh_catalog(cx);
                                cx.notify();
                            })),
                    ),
            )
            .child(div().h(px(1.)).bg(hairline(0.5, cx)))
            .child(
                div()
                    .id("skills-list")
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll_handle)
                    .max_h(px(LIST_MAX_HEIGHT))
                    .px_2()
                    .py_1()
                    .gap_1()
                    .when(loading, |list| {
                        list.child(
                            div()
                                .p_4()
                                .text_size(px(12.))
                                .text_color(text_faint(cx))
                                .child(t!("Loading skills…")),
                        )
                    })
                    .when(!loading && empty, |list| {
                        list.child(
                            div()
                                .p_4()
                                .text_size(px(12.))
                                .text_color(text_faint(cx))
                                .child(t!("No skills discovered for this agent yet")),
                        )
                    })
                    .children(rows.iter().map(|row| self.render_row(row, cx))),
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
                                ui::Button::new("new-skill", t!("New skill…"))
                                    .style(ui::ButtonStyle::Subtle)
                                    .size(ui::ButtonSize::Medium)
                                    .disabled(!can_create)
                                    .when(!can_create, |button| {
                                        button
                                            .tooltip(ui::Tooltip::text(t!("Agent directory is unavailable")))
                                    })
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.toggle_creating(window, cx);
                                    })),
                            )
                            .child(
                                ui::Button::new("import-skill", t!("Import skill…"))
                                    .style(ui::ButtonStyle::Subtle)
                                    .size(ui::ButtonSize::Medium)
                                    .disabled(!can_create)
                                    .when(!can_create, |button| {
                                        button
                                            .tooltip(ui::Tooltip::text(t!("Agent directory is unavailable")))
                                    })
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.import_skill(window, cx);
                                    })),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .text_size(px(11.))
                                    .text_color(text_faint(cx))
                                    .truncate()
                                    .child(t!("Skills live in .claude/skills/<name>/SKILL.md"))
                            )
                    })
                    .when(self.creating, |footer| {
                        footer
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_24()
                                    .child(self.name_editor.clone()),
                            )
                            .child(
                                ui::Button::new("create-skill", t!("Create"))
                                    .style(ui::ButtonStyle::Filled)
                                    .size(ui::ButtonSize::Medium)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.confirm_skill_name(window, cx);
                                    })),
                            )
                            .child(
                                IconButton::new("cancel-create", IconName::Close)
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

impl EventEmitter<DismissEvent> for SkillsModal {}

impl Focusable for SkillsModal {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl ModalView for SkillsModal {}

#[cfg(test)]
mod tests {
    use super::validate_skill_name;

    #[test]
    fn skill_name_validation_rejects_invalid_names() {
        assert!(validate_skill_name("").is_some());
        assert!(validate_skill_name("Deploy").is_some());
        assert!(validate_skill_name("-lead").is_some());
        assert!(validate_skill_name("lead-").is_some());
        assert!(validate_skill_name("double--hyphen").is_some());
        assert!(validate_skill_name("has space").is_some());
        assert!(validate_skill_name(&"a".repeat(65)).is_some());
        assert_eq!(validate_skill_name("deploy"), None);
        assert_eq!(validate_skill_name("review-pr"), None);
        assert_eq!(validate_skill_name("v2"), None);
    }
}
