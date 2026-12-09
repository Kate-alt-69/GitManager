use gpui_kit::component::button::Button;
use gpui_kit::component::*;
use gpui_kit::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Repositories,
    Activity,
    Accounts,
    Settings,
    About,
}

impl Page {
    fn title(self) -> &'static str {
        match self {
            Self::Repositories => "Repositories",
            Self::Activity => "Activity",
            Self::Accounts => "Accounts",
            Self::Settings => "Settings",
            Self::About => "About GitManager",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Repositories => "Your local repositories and their current state.",
            Self::Activity => "Recent GitManager operations and background work.",
            Self::Accounts => "Provider identities and authentication status.",
            Self::Settings => "Application behavior, storage, and notifications.",
            Self::About => "Version information, licenses, and project links.",
        }
    }
}

struct GitManagerApp {
    page: Page,
}

impl GitManagerApp {
    fn nav_button(
        &self,
        id: &'static str,
        label: &'static str,
        page: Page,
        cx: &mut Context<Self>,
    ) -> Button {
        Button::new(id)
            .label(label)
            .selected(self.page == page)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.page = page;
                cx.notify();
            }))
    }

    fn page_content(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let heading = div()
            .v_flex()
            .gap_1()
            .child(div().text_xl().font_bold().child(self.page.title()))
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(self.page.description()),
            );

        match self.page {
            Page::Repositories => div()
                .v_flex()
                .size_full()
                .gap_6()
                .child(heading)
                .child(
                    div()
                        .v_flex()
                        .gap_2()
                        .p_5()
                        .border_1()
                        .border_color(cx.theme().border)
                        .rounded(cx.theme().radius)
                        .child(div().font_medium().child("No repositories loaded"))
                        .child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child("The repository service will populate this workspace when the native host is connected."),
                        )
                        .child(Button::new("add-repository").primary().label("Add repository")),
                ),
            Page::Activity => div()
                .v_flex()
                .size_full()
                .gap_6()
                .child(heading)
                .child(
                    div()
                        .p_5()
                        .border_1()
                        .border_color(cx.theme().border)
                        .rounded(cx.theme().radius)
                        .child("No recent activity"),
                ),
            Page::Accounts => div()
                .v_flex()
                .size_full()
                .gap_6()
                .child(heading)
                .child(
                    div()
                        .p_5()
                        .border_1()
                        .border_color(cx.theme().border)
                        .rounded(cx.theme().radius)
                        .child("No provider accounts connected"),
                ),
            Page::Settings => div()
                .v_flex()
                .size_full()
                .gap_5()
                .child(heading)
                .child(
                    div()
                        .v_flex()
                        .gap_3()
                        .child(setting_row("General", "Startup behavior, appearance, and application defaults"))
                        .child(setting_row("Repositories", "Scanning roots, indexing depth, and dependency repositories"))
                        .child(setting_row("Notifications", "In-app alerts, system notifications, and quiet behavior"))
                        .child(setting_row("Storage", "Repository metadata, archives, and cache locations"))
                        .child(setting_row("Background service", "Service status, recovery, and diagnostics")),
                ),
            Page::About => div()
                .v_flex()
                .size_full()
                .gap_5()
                .child(heading)
                .child(
                    div()
                        .v_flex()
                        .gap_2()
                        .p_5()
                        .border_1()
                        .border_color(cx.theme().border)
                        .rounded(cx.theme().radius)
                        .child(div().text_lg().font_semibold().child("GitManager"))
                        .child("A focused workspace for managing local and remote Git repositories.")
                        .child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child("Version details will be read from the application build metadata."),
                        ),
                )
                .child(
                    div()
                        .v_flex()
                        .gap_2()
                        .child(setting_row("Open source", "Apache-2.0"))
                        .child(setting_row("Project", "Kastrick / GitManager"))
                        .child(setting_row("UI framework", "GPUI + GPUI Kit")),
                ),
        }
    }
}

fn setting_row(title: &'static str, description: &'static str) -> Div {
    div()
        .v_flex()
        .gap_1()
        .p_3()
        .border_1()
        .border_color(gpui_kit::component::theme::ThemeColor::default().border)
        .rounded(px(6.))
        .child(div().font_medium().child(title))
        .child(div().text_sm().child(description))
}

impl Render for GitManagerApp {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .size_full()
            .bg(cx.theme().background)
            .child(
                v_flex()
                    .w(px(224.))
                    .h_full()
                    .gap_3()
                    .p_3()
                    .border_r_1()
                    .border_color(cx.theme().border)
                    .child(
                        div()
                            .v_flex()
                            .gap_1()
                            .p_2()
                            .child(div().font_bold().child("GitManager"))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("Repository workspace"),
                            ),
                    )
                    .child(self.nav_button("nav-repositories", "Repositories", Page::Repositories, cx))
                    .child(self.nav_button("nav-activity", "Activity", Page::Activity, cx))
                    .child(self.nav_button("nav-accounts", "Accounts", Page::Accounts, cx))
                    .child(div().flex_1())
                    .child(self.nav_button("nav-settings", "Settings", Page::Settings, cx))
                    .child(self.nav_button("nav-about", "About", Page::About, cx)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .p_6()
                    .child(self.page_content(cx)),
            )
    }
}

fn main() {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| {
                cx.new(|_| GitManagerApp {
                    page: Page::Repositories,
                })
            })
            .detach_and_log_err(cx);
        });
}
