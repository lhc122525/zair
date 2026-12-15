use crate::{Divider, DividerColor, KeyBinding, Tooltip, prelude::*};
use gpui::{ClickEvent, FocusHandle};
use i18n::t;

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

pub struct RecentProject {
    label: SharedString,
    tooltip: SharedString,
    icon: IconName,
    on_click: ClickHandler,
}

impl RecentProject {
    pub fn new(
        label: impl Into<SharedString>,
        tooltip: impl Into<SharedString>,
        icon: IconName,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            label: label.into(),
            tooltip: tooltip.into(),
            icon,
            on_click: Box::new(on_click),
        }
    }
}

#[derive(IntoElement)]
pub struct ProjectEmptyState {
    label: SharedString,
    focus_handle: FocusHandle,
    open_project_key_binding: KeyBinding,
    on_open_project: Option<ClickHandler>,
    on_clone_repo: Option<ClickHandler>,
    recent_projects: Vec<RecentProject>,
}

impl ProjectEmptyState {
    pub fn new(
        label: impl Into<SharedString>,
        focus_handle: FocusHandle,
        open_project_key_binding: KeyBinding,
    ) -> Self {
        Self {
            label: label.into(),
            focus_handle,
            open_project_key_binding,
            on_open_project: None,
            on_clone_repo: None,
            recent_projects: Vec::new(),
        }
    }

    pub fn on_open_project(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_open_project = Some(Box::new(handler));
        self
    }

    pub fn on_clone_repo(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_clone_repo = Some(Box::new(handler));
        self
    }

    pub fn recent_projects(mut self, projects: Vec<RecentProject>) -> Self {
        self.recent_projects = projects;
        self
    }
}

impl RenderOnce for ProjectEmptyState {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let id = format!("empty-state-{}", self.label);
        let label = t!(
            "Choose one of the options below to use the {panel}",
            panel = self.label
        );

        v_flex()
            .id(id)
            .p_4()
            .size_full()
            .items_center()
            .justify_center()
            .track_focus(&self.focus_handle)
            .child(
                v_flex()
                    .w_48()
                    .max_w_full()
                    .gap_1()
                    .child(
                        div()
                            .text_center()
                            .mb_2()
                            .child(Label::new(label).size(LabelSize::Small).color(Color::Muted)),
                    )
                    .child(
                        Button::new("open_project", t!("Open Project"))
                            .full_width()
                            .key_binding(self.open_project_key_binding)
                            .wrap_key_binding(true)
                            .when_some(self.on_open_project, |button, handler| {
                                button.on_click(handler)
                            }),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(Divider::horizontal().color(DividerColor::Border))
                            .child(
                                Label::new(t!("or"))
                                    .size(LabelSize::XSmall)
                                    .color(Color::Muted),
                            )
                            .child(Divider::horizontal().color(DividerColor::Border)),
                    )
                    .child(
                        Button::new("clone_repo", t!("Clone Repository"))
                            .full_width()
                            .when_some(self.on_clone_repo, |button, handler| {
                                button.on_click(handler)
                            }),
                    )
                    .when(!self.recent_projects.is_empty(), |column| {
                        column
                            .child(
                                h_flex()
                                    .mt_3()
                                    .gap_2()
                                    .child(Divider::horizontal().color(DividerColor::Border))
                                    .child(
                                        Label::new(t!("Recent Projects"))
                                            .size(LabelSize::XSmall)
                                            .color(Color::Muted),
                                    )
                                    .child(Divider::horizontal().color(DividerColor::Border)),
                            )
                            .children(
                                self.recent_projects
                                    .into_iter()
                                    .enumerate()
                                    .map(|(index, project)| {
                                        Button::new(("recent-project", index), project.label)
                                            .full_width()
                                            .start_icon(
                                                Icon::new(project.icon).color(Color::Muted),
                                            )
                                            .truncate(true)
                                            .tooltip(Tooltip::text(project.tooltip))
                                            .on_click(project.on_click)
                                    }),
                            )
                    }),
            )
    }
}
