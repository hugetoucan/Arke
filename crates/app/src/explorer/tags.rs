//! Tag editor and profile-wide lookup. No file access until a result is opened.
use super::Explorer;
use crate::{
    settings::SettingsStore,
    text_input::{InputEvent, TextInput},
    theme,
};
use gpui::{
    AnyElement, ClickEvent, Context, Entity, Focusable, Subscription, Window, div, prelude::*, rgb,
};
use rust_i18n::t;
use std::path::PathBuf;
use std::sync::Arc;

const COLORS: [u32; 7] = [
    0x387de4, 0x199761, 0xe59a17, 0xdf594f, 0xb04ac9, 0x148b9f, 0x82858b,
];

pub(super) struct Panel {
    paths: Vec<PathBuf>,
    editing: Option<String>,
    color: u32,
    input: Entity<TextInput>,
    _watch: Subscription,
}

fn button(id: impl Into<gpui::ElementId>, label: String) -> gpui::Stateful<gpui::Div> {
    crate::components::Button::new(id, label)
        .variant(crate::components::ButtonVariant::Subtle)
        .into_div()
}

impl Explorer {
    pub(super) fn open_selection_tags(
        &mut self,
        _: &super::OpenTags,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let paths = self
            .selected_targets()
            .into_iter()
            .map(|(path, _)| path)
            .collect();
        self.open_tags(paths, window, cx);
    }

    pub(super) fn open_tags(
        &mut self,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| {
            let mut field = TextInput::new(t!("tags.prompt").into_owned(), cx);
            field.set_max_len(60);
            field
        });
        let watch = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
            match event {
                InputEvent::Confirm => this.save_tag(cx),
                InputEvent::Cancel => {
                    this.tag_panel = None;
                    window.focus(&this.list_focus, cx);
                }
                InputEvent::Changed => {}
            }
            cx.notify();
        });
        window.focus(&input.read(cx).focus_handle(cx), cx);
        self.tag_panel = Some(Panel {
            paths,
            editing: None,
            color: COLORS[0],
            input,
            _watch: watch,
        });
        cx.notify();
    }

    fn save_tag(&mut self, cx: &mut Context<Self>) {
        let Some(panel) = &mut self.tag_panel else {
            return;
        };
        let name = panel.input.read(cx).text().trim().to_owned();
        if name.is_empty() || name.contains(char::is_control) {
            return;
        }
        let store = SettingsStore::global(cx);
        let exists = store.read(cx).settings.tags.colors.contains_key(&name);
        if exists && panel.editing.as_deref() != Some(&name) {
            return;
        }
        store.update(cx, |store, cx| {
            store.update(
                |s| {
                    s.tags.save(panel.editing.as_deref(), &name, panel.color);
                    if panel.editing.is_none() {
                        s.tags.toggle(&panel.paths, &name);
                    }
                },
                cx,
            )
        });
        panel.editing = None;
        panel.input.update(cx, |field, cx| field.set_text("", cx));
        cx.notify();
    }

    pub(super) fn tag_badges(&self, ix: usize, cx: &mut Context<Self>) -> Option<AnyElement> {
        let tags = &SettingsStore::global(cx).read(cx).settings.tags;
        if tags.colors.is_empty() {
            return None;
        }
        let (path, _) = self.path_at(ix)?;
        let mut badges = tags
            .labels(&path)
            .filter_map(|name| {
                tags.colors.get(name).map(|color| {
                    div()
                        .size(theme::s_8())
                        .rounded(theme::r_12())
                        .bg(rgb(*color))
                        .into_any_element()
                })
            })
            .peekable();
        badges.peek()?;
        Some(
            div()
                .flex()
                .gap(theme::s_4())
                .children(badges.take(5))
                .into_any_element(),
        )
    }

    pub(super) fn render_tags(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let panel = self.tag_panel.as_ref()?;
        let tags = SettingsStore::global(cx).read(cx).settings.tags.clone();
        let text = panel.input.read(cx).text().trim().to_owned();
        let needle = text.to_lowercase();
        let mut header = div()
            .flex()
            .items_center()
            .gap(theme::s_4())
            .child(format!("{} ({})", t!("tags.title"), panel.paths.len()))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h(theme::h_row_side())
                    .bg(theme::paper())
                    .rounded(theme::r_8())
                    .child(panel.input.clone()),
            );
        for (ix, color) in COLORS.into_iter().enumerate() {
            header = header.child(
                div()
                    .id(("tag-color", ix))
                    .size(theme::icon())
                    .rounded(theme::r_12())
                    .bg(rgb(color))
                    .cursor_pointer()
                    .when(panel.color == color, |d| {
                        d.border_2().border_color(theme::text())
                    })
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if let Some(panel) = &mut this.tag_panel {
                            panel.color = color;
                        }
                        cx.notify();
                    })),
            );
        }
        let duplicate = tags.colors.contains_key(&text) && panel.editing.as_ref() != Some(&text);
        header = header
            .when(!duplicate && !text.is_empty(), |d| {
                d.child(
                    button(
                        "tag-save",
                        if panel.editing.is_some() {
                            t!("workspaces.save").into_owned()
                        } else {
                            format!("+ {}", t!("tags.title"))
                        },
                    )
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.save_tag(cx))),
                )
            })
            .child(button("tag-close", "×".into()).on_click(cx.listener(
                |this, _: &ClickEvent, window, cx| {
                    window.focus(&this.list_focus, cx);
                    this.tag_panel = None;
                    cx.notify();
                },
            )));
        let mut body = div()
            .id("tag-list")
            .max_h(theme::scaled_px(210.))
            .overflow_y_scroll();
        for (ix, (name, color)) in tags.colors.iter().enumerate() {
            if panel.editing.is_none() && !name.to_lowercase().contains(&needle) {
                continue;
            }
            let selected = !panel.paths.is_empty()
                && panel
                    .paths
                    .iter()
                    .all(|p| tags.labels(p).any(|s| s == name));
            let tag = name.clone();
            let edit = name.clone();
            let filter = name.clone();
            let remove = name.clone();
            let color = *color;
            let row = div()
                .flex()
                .items_center()
                .gap(theme::s_4())
                .child(
                    div()
                        .size(theme::s_12())
                        .rounded(theme::r_12())
                        .bg(rgb(color)),
                )
                .child(div().flex_1().min_w_0().truncate().child(name.clone()))
                .when(!panel.paths.is_empty(), |d| {
                    d.child(
                        button(
                            ("tag-toggle", ix),
                            if selected { "✓".into() } else { "+".into() },
                        )
                        .on_click(cx.listener(
                            move |this, _: &ClickEvent, _, cx| {
                                if let Some(panel) = &this.tag_panel {
                                    SettingsStore::global(cx).update(cx, |store, cx| {
                                        store.update(|s| s.tags.toggle(&panel.paths, &tag), cx)
                                    });
                                }
                            },
                        )),
                    )
                })
                .child(
                    button(("tag-filter", ix), t!("tags.filter").into_owned())
                        .debug_selector(move || format!("tag-filter-{ix}"))
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            window.focus(&this.list_focus, cx);
                            this.tag_panel = None;
                            this.reset_filter(cx);
                            this.query = format!("tag:{filter}");
                            this.filter_input
                                .update(cx, |input, cx| input.set_text(this.query.clone(), cx));
                            this.on_query_changed(cx);
                        })),
                )
                .child(
                    button(("tag-edit", ix), t!("menu.rename").into_owned()).on_click(cx.listener(
                        move |this, _: &ClickEvent, window, cx| {
                            if let Some(panel) = &mut this.tag_panel {
                                panel.editing = Some(edit.clone());
                                panel.color = color;
                                panel
                                    .input
                                    .update(cx, |field, cx| field.set_text(edit.clone(), cx));
                                window.focus(&panel.input.read(cx).focus_handle(cx), cx);
                                cx.notify();
                            }
                        },
                    )),
                )
                .when(panel.editing.as_ref() == Some(name), |d| {
                    d.child(
                        button(("tag-delete", ix), t!("tags.remove").into_owned()).on_click(
                            cx.listener(move |this, _: &ClickEvent, window, cx| {
                                window.focus(&this.list_focus, cx);
                                SettingsStore::global(cx).update(cx, |store, cx| {
                                    store.update(|s| s.tags.remove(&remove), cx)
                                });
                                this.tag_panel = None;
                                cx.notify();
                            }),
                        ),
                    )
                });
            body = body.child(row);
        }
        if panel.editing.is_none() {
            for (ix, path) in tags.results(&needle).take(100).enumerate() {
                let path = path.clone();
                body = body.child(
                    button(("tag-result", ix), path.display().to_string())
                        .truncate()
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            window.focus(&this.list_focus, cx);
                            if let (Some(parent), Some(name)) = (path.parent(), path.file_name()) {
                                this.tag_panel = None;
                                this.reset_filter(cx);
                                this.navigate_selecting(
                                    parent.to_owned(),
                                    arke_core::NavKind::New,
                                    Some(Arc::from(name.to_string_lossy().as_ref())),
                                    cx,
                                );
                            }
                        })),
                );
            }
        }
        Some(
            div()
                .debug_selector(|| "tag-panel".to_owned())
                .flex_none()
                .p(theme::s_8())
                .bg(theme::surface())
                .text_size(theme::fs_12())
                .text_color(theme::text())
                .child(header)
                .child(body)
                .into_any_element(),
        )
    }
}
