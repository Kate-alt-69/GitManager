use gpui_kit::component::button::Button;
use gpui_kit::component::*;
use gpui_kit::*;

pub struct MiniSurface {
    title: String,
    message: String,
    primary_action: String,
}

impl MiniSurface {
    pub fn new(
        title: impl Into<String>,
        message: impl Into<String>,
        primary_action: impl Into<String>,
    ) -> Self {
        Self {
            title: title.into(),
            message: message.into(),
            primary_action: primary_action.into(),
        }
    }
}

impl Render for MiniSurface {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .w(px(360.))
            .gap_3()
            .p_4()
            .bg(cx.theme().background)
            .child(div().font_semibold().child(self.title.clone()))
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(self.message.clone()),
            )
            .child(
                h_flex()
                    .justify_end()
                    .child(Button::new("mini-primary").primary().label(self.primary_action.clone()))
                    .child(Button::new("mini-dismiss").label("Dismiss")),
            )
    }
}
