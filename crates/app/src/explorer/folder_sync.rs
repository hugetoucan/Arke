//! Preview, review and apply a one-way folder copy from the comparison bar.
use super::Explorer;
use gpui::{AnyElement, Context};

#[cfg(not(windows))]
impl Explorer {
    pub(super) fn render_folder_sync(&self, _cx: &mut Context<Self>) -> Option<AnyElement> {
        None
    }
}

#[cfg(windows)]
mod engine;
#[cfg(windows)]
pub(super) use panel::Panel;

#[cfg(windows)]
mod panel {
    use super::{
        engine::{Plan, Progress},
        *,
    };
    use crate::theme;
    use crate::{a11y::A11yExt as _, workspace::TooltipBelowExt as _};
    use arke_core::{format::format_size, site::off_disk};
    use gpui::{ClickEvent, div, prelude::*};
    use rust_i18n::t;
    use std::{
        path::PathBuf,
        sync::{Arc, atomic::Ordering::Relaxed},
        time::Duration,
    };

    const PAGE: usize = 40;
    enum State {
        Scanning,
        Ready(Plan),
        Copying(usize),
        Finished(String),
    }

    pub(in crate::explorer) struct Panel {
        from: PathBuf,
        to: PathBuf,
        state: State,
        progress: Arc<Progress>,
        page: usize,
    }

    impl Drop for Panel {
        fn drop(&mut self) {
            self.progress.cancel.store(true, Relaxed);
        }
    }

    fn button(id: &'static str, label: impl Into<String>) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id)
            .debug_selector(move || id.to_owned())
            .flex_none()
            .cursor_pointer()
            .px(theme::s_6())
            .py(theme::s_4())
            .rounded(theme::r_8())
            .hover(|d| d.bg(theme::wash_strong()))
            .child(label.into())
    }

    impl Explorer {
        pub(in crate::explorer) fn review_folder_sync(
            &mut self,
            _: &crate::explorer::ReviewFolderSync,
            _: &mut gpui::Window,
            cx: &mut Context<Self>,
        ) {
            if self.sync_panel.is_some() {
                return;
            }
            if let (Some(a), Some(b)) = (self.current_path(), self.pane.peer.as_deref())
                && !off_disk(a)
                && !off_disk(b)
            {
                if !self.pane.comparing {
                    cx.emit(crate::explorer::ExplorerEvent::ToggleCompare);
                }
                self.scan_sync(a.to_owned(), b.to_owned(), cx);
            } else {
                self.notice.text = Some(t!("sync.need_split").into_owned());
                cx.notify();
            }
        }

        pub(in crate::explorer) fn sync_button(
            &self,
            cx: &mut Context<Self>,
        ) -> Option<AnyElement> {
            let (a, b) = (self.current_path()?, self.pane.peer.as_deref()?);
            if !self.pane.comparing || off_disk(a) || off_disk(b) {
                return None;
            }
            Some(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(theme::s_6())
                    .px(theme::s_8())
                    .text_size(theme::fs_12())
                    .child(
                        button(
                            if self.pane.active {
                                "folder-sync"
                            } else {
                                "folder-sync-peer"
                            },
                            format!("⇄ {}", t!("sync.title")),
                        )
                        .bg(theme::surface())
                        .a11y_button(t!("sync.title"))
                        .tooltip_below(format!("{} → {}", a.display(), b.display()))
                        .on_click(cx.listener(
                            |this, _: &ClickEvent, _, cx| {
                                if let (Some(a), Some(b)) =
                                    (this.current_path(), this.pane.peer.as_ref())
                                {
                                    this.scan_sync(a.to_owned(), b.clone(), cx);
                                }
                            },
                        )),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_color(theme::text_muted())
                            .child(format!("→ {}", b.display())),
                    )
                    .into_any_element(),
            )
        }

        fn scan_sync(&mut self, from: PathBuf, to: PathBuf, cx: &mut Context<Self>) {
            let progress = Arc::new(Progress::default());
            self.sync_panel = Some(Panel {
                from: from.clone(),
                to: to.clone(),
                state: State::Scanning,
                progress: progress.clone(),
                page: 0,
            });
            let worker = progress.clone();
            let task = cx
                .background_executor()
                .spawn(async move { Plan::scan(&from, &to, &worker) });
            cx.spawn(async move |this, cx| {
                let result = task.await;
                let _ = this.update(cx, |this, cx| {
                    if let Some(panel) = &mut this.sync_panel
                        && Arc::ptr_eq(&panel.progress, &progress)
                    {
                        panel.state = match result {
                            Ok(plan) => State::Ready(plan),
                            Err(e) => State::Finished(e.to_string()),
                        };
                        cx.notify();
                    }
                });
            })
            .detach();
            cx.notify();
        }

        fn apply_sync(&mut self, cx: &mut Context<Self>) {
            let Some(panel) = &mut self.sync_panel else {
                return;
            };
            let State::Ready(plan) = &panel.state else {
                return;
            };
            let total = plan.rows.iter().filter(|r| r.selected).count();
            if total == 0 {
                return;
            }
            let State::Ready(plan) = std::mem::replace(&mut panel.state, State::Copying(total))
            else {
                return;
            };
            let progress = panel.progress.clone();
            let worker = progress.clone();
            let task = cx
                .background_executor()
                .spawn(async move { plan.apply(&worker) });
            cx.spawn(async move |this, cx| {
                let result = task.await;
                let _ = this.update(cx, |this, cx| {
                    if let Some(panel) = &mut this.sync_panel
                        && Arc::ptr_eq(&panel.progress, &progress)
                    {
                        let done = progress.done.load(Relaxed);
                        let message = match result {
                            Ok(()) => t!("layout.done").into_owned(),
                            Err(_) if progress.cancel.load(Relaxed) => {
                                t!("ops.cancelled", op = t!("sync.title")).into_owned()
                            }
                            Err(e) => e.to_string(),
                        };
                        panel.state = State::Finished(format!("{done}/{total} · {message}"));
                        this.reload(cx);
                        cx.notify();
                    }
                });
            })
            .detach();
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(250))
                        .await;
                    if !this
                        .update(cx, |this, cx| {
                            let busy = this
                                .sync_panel
                                .as_ref()
                                .is_some_and(|p| matches!(p.state, State::Copying(_)));
                            if busy {
                                cx.notify();
                            }
                            busy
                        })
                        .unwrap_or(false)
                    {
                        break;
                    }
                }
            })
            .detach();
            cx.notify();
        }

        pub(in crate::explorer) fn dismiss_sync(&mut self) {
            if !self
                .sync_panel
                .as_ref()
                .is_some_and(|p| matches!(p.state, State::Copying(_) | State::Finished(_)))
            {
                self.sync_panel = None;
            }
        }

        pub(in crate::explorer) fn render_folder_sync(
            &self,
            cx: &mut Context<Self>,
        ) -> Option<AnyElement> {
            let Some(p) = self.sync_panel.as_ref() else {
                return self.sync_button(cx);
            };
            let line = || div().flex().items_center().gap(theme::s_4());
            let mut header = line().child(div().flex_1().min_w_0().child(format!(
                "{} → {}",
                p.from.display(),
                p.to.display()
            )));
            if matches!(p.state, State::Ready(_)) {
                header = header.child(button("sync-reverse", "⇄").on_click(cx.listener(
                    |this, _: &ClickEvent, _, cx| {
                        if let Some(p) = &this.sync_panel {
                            this.scan_sync(p.to.clone(), p.from.clone(), cx);
                        }
                    },
                )));
            }
            header = header.child(
                button(
                    "sync-cancel",
                    if matches!(p.state, State::Finished(_)) {
                        t!("props.close")
                    } else {
                        t!("props.cancel")
                    }
                    .into_owned(),
                )
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    if let Some(p) = &this.sync_panel
                        && matches!(p.state, State::Copying(_))
                    {
                        p.progress.cancel.store(true, Relaxed);
                    } else {
                        this.sync_panel = None;
                    }
                    cx.notify();
                })),
            );
            let mut body = div()
                .flex_none()
                .p(theme::s_8())
                .bg(theme::surface())
                .text_color(theme::text())
                .text_size(theme::fs_12())
                .child(header);
            match &p.state {
                State::Scanning => body = body.child(t!("compare.working").into_owned()),
                State::Finished(message) => {
                    body = body.child(
                        div()
                            .debug_selector(|| "sync-finished".into())
                            .child(message.clone()),
                    )
                }
                State::Copying(total) => {
                    body = body.child(format!(
                        "{} · {}/{total} · {}",
                        t!("menu.copy"),
                        p.progress.done.load(Relaxed),
                        format_size(p.progress.current_bytes.load(Relaxed))
                    ))
                }
                State::Ready(plan) => {
                    let mut list = div()
                        .id(("sync-list", p.page))
                        .max_h(theme::scaled_px(195.))
                        .overflow_y_scroll();
                    for (i, row) in plan.rows.iter().enumerate().skip(p.page * PAGE).take(PAGE) {
                        let label = if row.blocked() {
                            format!("⊘ {}", t!("compare.differs"))
                        } else if let Some((old, order)) = row.comparison() {
                            let age = match order {
                                std::cmp::Ordering::Less => t!("compare.older"),
                                std::cmp::Ordering::Greater => t!("compare.newer"),
                                _ => t!("compare.differs"),
                            };
                            format!(
                                "{} · {age} · {} → {}",
                                t!("conflict.replace"),
                                format_size(old),
                                format_size(row.size())
                            )
                        } else if row.folder() {
                            "+ /".to_owned()
                        } else {
                            format!("+ {}", format_size(row.size()))
                        };
                        let mut item = line()
                            .id(("sync-item", i))
                            .debug_selector(move || format!("sync-item-{i}"))
                            .py(theme::s_4())
                            .child(if row.blocked() {
                                "—"
                            } else if row.selected {
                                "☑"
                            } else {
                                "☐"
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(row.path.display().to_string()),
                            )
                            .child(
                                div()
                                    .text_color(if row.replace() || row.blocked() {
                                        theme::diff_changed()
                                    } else {
                                        theme::text_muted()
                                    })
                                    .child(label),
                            );
                        if !row.blocked() {
                            item = item
                                .cursor_pointer()
                                .hover(|d| d.bg(theme::wash_strong()))
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    if let Some(Panel {
                                        state: State::Ready(plan),
                                        ..
                                    }) = &mut this.sync_panel
                                        && let Some(row) = plan.rows.get_mut(i)
                                    {
                                        row.selected = !row.selected;
                                        cx.notify();
                                    }
                                }));
                        }
                        list = list.child(item);
                    }
                    if plan.rows.is_empty() {
                        list = list.child(t!("sync.no_changes").into_owned());
                    }
                    let mut count = 0;
                    let mut bytes = 0u64;
                    let mut replacements = 0;
                    for row in plan.rows.iter().filter(|r| r.selected) {
                        count += 1;
                        bytes = bytes.saturating_add(row.size());
                        replacements += usize::from(row.replace());
                    }
                    let mut footer = line();
                    if plan.rows.iter().any(|r| !r.blocked() && !r.replace()) {
                        let first_select = count == 0;
                        footer = footer.child(
                            button("sync-new", if first_select { "☐ +" } else { "☑" }).on_click(
                                cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    if let Some(Panel {
                                        state: State::Ready(plan),
                                        ..
                                    }) = &mut this.sync_panel
                                    {
                                        for row in &mut plan.rows {
                                            row.selected =
                                                first_select && !row.blocked() && !row.replace();
                                        }
                                        cx.notify();
                                    }
                                }),
                            ),
                        );
                    }
                    footer = footer.child(div().flex_1().child(format!(
                        "{count}/{} · {} · {}: {replacements}",
                        plan.rows.len(),
                        format_size(bytes),
                        t!("conflict.replace")
                    )));
                    if plan.rows.len() > PAGE {
                        footer = footer.child(format!(
                            "{}/{}",
                            p.page + 1,
                            plan.rows.len().div_ceil(PAGE)
                        ));
                        for (id, label, page) in [
                            ("sync-prev", "‹", p.page.saturating_sub(1)),
                            (
                                "sync-next",
                                "›",
                                (p.page + 1).min((plan.rows.len() - 1) / PAGE),
                            ),
                        ] {
                            footer = footer.child(button(id, label).on_click(cx.listener(
                                move |this, _: &ClickEvent, _, cx| {
                                    if let Some(p) = &mut this.sync_panel {
                                        p.page = page;
                                        cx.notify();
                                    }
                                },
                            )));
                        }
                    }
                    if count > 0 {
                        footer = footer.child(
                            button("sync-copy", t!("menu.copy").into_owned())
                                .bg(theme::wash_strong())
                                .on_click(
                                    cx.listener(|this, _: &ClickEvent, _, cx| this.apply_sync(cx)),
                                ),
                        );
                    }
                    body = body.child(list).child(footer);
                }
            }
            Some(body.into_any_element())
        }
    }
}
