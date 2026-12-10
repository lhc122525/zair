use gpui::{
    Context, Entity, Focusable as _, IntoElement, ParentElement, Render, Styled, Subscription,
    WeakEntity, Window, div,
};
use i18n::t;
use settings::{DockSide, Settings as _};
use ui::{Tooltip, prelude::*};
use workspace::{HideStatusItem, ItemHandle, StatusItemView, Workspace, dock::{Dock, Panel}};

use crate::{
    AgentChatSettings, ToggleChatPanel, agent_panel::agent_chat_enabled, chat_panel::ChatPanel,
};

pub struct AiPanelButton {
    workspace: WeakEntity<Workspace>,
    _dock_subscriptions: [Subscription; 2],
}

impl AiPanelButton {
    // The docks are passed in rather than read from the workspace because this
    // constructor runs inside the Workspace entity's own update, where reading
    // the workspace would re-borrow it and panic.
    pub fn new(
        workspace: &Entity<Workspace>,
        left_dock: &Entity<Dock>,
        right_dock: &Entity<Dock>,
        cx: &mut Context<Self>,
    ) -> Self {
        let left_subscription = cx.observe(left_dock, |_, _, cx| cx.notify());
        let right_subscription = cx.observe(right_dock, |_, _, cx| cx.notify());
        Self {
            workspace: workspace.downgrade(),
            _dock_subscriptions: [left_subscription, right_subscription],
        }
    }
}

impl Render for AiPanelButton {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !agent_chat_enabled(cx) {
            return div().hidden();
        }
        let Some(workspace) = self.workspace.upgrade() else {
            return div().hidden();
        };
        let dock = match AgentChatSettings::get_global(cx).chat_panel_dock {
            DockSide::Left => workspace.read(cx).left_dock().clone(),
            DockSide::Right => workspace.read(cx).right_dock().clone(),
        };
        let is_active = dock
            .read(cx)
            .visible_panel()
            .is_some_and(|panel| panel.panel_key() == ChatPanel::panel_key());
        let focus_handle = dock.read(cx).focus_handle(cx);
        div().child(
            IconButton::new("ai-panel-button", IconName::Sparkle)
                .icon_size(IconSize::Small)
                .toggle_state(is_active)
                .aria_label(t!("Toggle AI Panel"))
                .tooltip(|_, cx| Tooltip::for_action(t!("Toggle AI Panel"), &ToggleChatPanel, cx))
                .on_click({
                    let focus_handle = focus_handle.clone();
                    move |_, window, cx| {
                        focus_handle.dispatch_action(&ToggleChatPanel, window, cx);
                    }
                }),
        )
    }
}

impl StatusItemView for AiPanelButton {
    fn set_active_pane_item(
        &mut self,
        _: Option<&dyn ItemHandle>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) {
    }

    fn hide_setting(&self, _: &App) -> Option<HideStatusItem> {
        // The button hides itself when agent chat is disabled via settings, so
        // there is no separate status-bar hide entry to persist.
        None
    }
}
