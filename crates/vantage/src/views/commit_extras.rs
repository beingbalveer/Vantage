//! Commit-composer extras.
//!
//! The co-author list, the `Signed-off-by` and empty-commit options, the
//! per-repository auto-push switch and the author dialog that shows (and can
//! edit) the identity the next commit will use. They live in one module so the
//! inspector composer and the full-screen workbench render exactly the same
//! controls.

use gpui::{div, prelude::*, px, AnyElement, Context, IntoElement, MouseButton, Window};

use crate::app::{AuthorPrompt, FieldId, VantageApp};
use crate::model::Repository;
use crate::theme::{Theme, W_MEDIUM, W_SEMIBOLD};
use crate::ui::{icon, switch, FieldState, FieldVariant, IconSize};
use vantage_core::git::coauthors::validate_co_author;
use vantage_core::git::identity::{validate_email, validate_name};

impl VantageApp {
    // ---- co-authors and options -----------------------------------------

    /// Validate the typed entry and append it to the composer's co-authors.
    pub fn add_co_author(&mut self, cx: &mut Context<Self>) {
        let raw = self.composer().co_author_input.value.clone();
        let composer = self.composer_mut();
        match validate_co_author(&raw) {
            Ok(entry) => {
                let email = entry_email(&entry);
                let duplicate = match &email {
                    Some(email) => composer
                        .co_authors
                        .iter()
                        .any(|existing| entry_email(existing).as_ref() == Some(email)),
                    None => false,
                };
                if duplicate {
                    composer.co_author_error = Some(format!(
                        "{} is already a co-author.",
                        email.unwrap_or_default()
                    ));
                } else {
                    composer.co_authors.push(entry);
                    composer.co_author_input.clear();
                    composer.co_author_error = None;
                }
            }
            Err(error) => composer.co_author_error = Some(error.message),
        }
        cx.notify();
    }

    pub fn remove_co_author(&mut self, index: usize, cx: &mut Context<Self>) {
        let composer = self.composer_mut();
        if index < composer.co_authors.len() {
            composer.co_authors.remove(index);
        }
        cx.notify();
    }

    pub fn toggle_sign_off(&mut self, cx: &mut Context<Self>) {
        let composer = self.composer_mut();
        composer.sign_off = !composer.sign_off;
        cx.notify();
    }

    pub fn toggle_allow_empty(&mut self, cx: &mut Context<Self>) {
        let composer = self.composer_mut();
        composer.allow_empty = !composer.allow_empty;
        cx.notify();
    }

    /// Record whether one repository pushes after a commit. Returns whether
    /// the setting changed. Kept separate from the click handler so the
    /// preference can be exercised without a state file.
    pub fn set_auto_push(&mut self, repo_id: &str, on: bool) -> bool {
        if on {
            self.settings.auto_push_repos.insert(repo_id.to_string())
        } else {
            self.settings.auto_push_repos.remove(repo_id)
        }
    }

    /// Flip auto-push for one repository and persist the preference.
    pub fn toggle_auto_push(&mut self, repo_id: &str, cx: &mut Context<Self>) {
        let on = !self.settings.auto_push_repos.contains(repo_id);
        if self.set_auto_push(repo_id, on) {
            self.save_settings(cx);
        }
        cx.notify();
    }

    // ---- author dialog ---------------------------------------------------

    /// Open the author dialog for the selected repository and load the
    /// identity layers (repository, global, system) it displays.
    pub fn open_author_prompt(&mut self, cx: &mut Context<Self>) {
        let Some(repo) = self.selected_repo().cloned() else {
            return;
        };
        let mut name = FieldState::new();
        let mut email = FieldState::new();
        if let Some(author) = repo.author.as_ref() {
            name.set(author.name.clone());
            email.set(author.email.clone());
        }
        self.author_prompt = Some(AuthorPrompt {
            repo_id: repo.id.clone(),
            name,
            email,
            error: None,
            identity: None,
        });
        cx.notify();

        let Some(backend) = self.backend.clone() else {
            return;
        };
        let repo_id = repo.id;
        cx.spawn(async move |this, cx| {
            let load_id = repo_id.clone();
            let result = cx
                .background_executor()
                .spawn(async move { backend.identity(&load_id) })
                .await;
            this.update(cx, |app, cx| {
                if let Some(prompt) = app.author_prompt.as_mut() {
                    if prompt.repo_id == repo_id {
                        prompt.identity = result.ok();
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn cancel_author_prompt(&mut self, cx: &mut Context<Self>) {
        self.author_prompt = None;
        self.restore_focus = true;
        cx.notify();
    }

    /// Validate the fields and write them as the repository-local identity.
    /// The global identity is never touched.
    pub fn submit_author_prompt(&mut self, cx: &mut Context<Self>) {
        let Some(prompt) = self.author_prompt.clone() else {
            return;
        };
        let name = match validate_name(&prompt.name.value) {
            Ok(name) => name,
            Err(error) => {
                self.set_author_error(error, cx);
                return;
            }
        };
        let email = match validate_email(&prompt.email.value) {
            Ok(email) => email,
            Err(error) => {
                self.set_author_error(error, cx);
                return;
            }
        };
        let Some(backend) = self.backend.clone() else {
            self.set_author_error("The Git engine is unavailable.".to_string(), cx);
            return;
        };
        match backend.set_repo_identity(&prompt.repo_id, Some(&name), Some(&email)) {
            Ok(()) => {
                if let Some(repo) = self.repos.iter_mut().find(|repo| repo.id == prompt.repo_id) {
                    repo.author = Some(crate::model::CommitIdentity {
                        name: name.clone(),
                        email: email.clone(),
                    });
                }
                self.author_prompt = None;
                self.restore_focus = true;
                self.invalidate_details(&prompt.repo_id);
                self.refresh_selected_details(cx);
                self.show_toast(
                    format!("Commit author set to {name} <{email}> for this repository"),
                    cx,
                );
            }
            Err(error) => {
                self.set_author_error(format!("Could not save the identity: {error}"), cx)
            }
        }
    }

    fn set_author_error(&mut self, error: String, cx: &mut Context<Self>) {
        if let Some(prompt) = self.author_prompt.as_mut() {
            prompt.error = Some(error);
        }
        cx.notify();
    }

    // ---- rendering -------------------------------------------------------

    /// The commit options under the message and body fields.
    pub fn render_commit_extras(
        &self,
        repo: &Repository,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = self.theme;
        let t = theme.repoglance;
        let composer = self.composer();
        let amending = composer.amending;

        let mut column = div().flex().flex_col().gap(px(6.0)).w_full();

        if !amending {
            if !composer.co_authors.is_empty() {
                let mut chips = div().flex().flex_wrap().items_center().gap(px(6.0));
                for (index, entry) in composer.co_authors.iter().enumerate() {
                    let chip = div()
                        .id(("co-author-chip", index))
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .h(px(22.0))
                        .pl(px(8.0))
                        .pr(px(4.0))
                        .rounded(px(11.0))
                        .border_1()
                        .border_color(t.border_default)
                        .bg(t.surface_subtle)
                        .text_size(px(11.5))
                        .text_color(t.text_secondary)
                        .child(entry.clone())
                        .child(
                            div()
                                .id(("co-author-remove", index))
                                .flex()
                                .items_center()
                                .justify_center()
                                .w(px(18.0))
                                .h(px(18.0))
                                .rounded(px(9.0))
                                .cursor_pointer()
                                .hover(move |s| s.bg(t.hover))
                                .on_click(cx.listener(move |this, _event, _window, cx| {
                                    this.remove_co_author(index, cx);
                                }))
                                .child(icon("x", IconSize::Xxs, t.text_muted)),
                        );
                    chips = chips.child(chip);
                }
                column = column.child(chips);
            }

            let add = div()
                .id("co-author-add")
                .flex()
                .items_center()
                .justify_center()
                .h(px(28.0))
                .px(px(10.0))
                .rounded(px(6.0))
                .border_1()
                .border_color(t.border_default)
                .text_size(px(12.0))
                .font_weight(W_MEDIUM)
                .text_color(t.text_secondary)
                .cursor_pointer()
                .hover(move |s| s.bg(t.hover).text_color(t.text))
                .on_click(cx.listener(|this, _event, _window, cx| this.add_co_author(cx)))
                .child("Add");

            column = column.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .w_full()
                    .child(div().flex_1().min_w(px(0.0)).child(self.text_field(
                        FieldId::CoAuthor,
                        "Co-author: Name <email>",
                        FieldVariant::Row,
                        window,
                        cx,
                    )))
                    .child(add),
            );

            if let Some(error) = composer.co_author_error.clone() {
                column = column.child(
                    div()
                        .text_size(px(11.5))
                        .text_color(t.diverged.fg)
                        .child(error),
                );
            }
        }

        let sign_off = composer.sign_off;
        let allow_empty = composer.allow_empty;
        let auto_push = self.settings.auto_push_repos.contains(&repo.id);
        let repo_id = repo.id.clone();
        let author = repo
            .author
            .as_ref()
            .map(|author| format!("{} <{}>", author.name, author.email))
            .unwrap_or_else(|| "Set commit author".to_string());

        let mut controls = div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap(px(14.0))
            .w_full();

        if !amending {
            controls = controls
                .child(
                    option_toggle(&theme, "Sign-off", sign_off)
                        .id("toggle-sign-off")
                        .on_click(
                            cx.listener(|this, _event, _window, cx| this.toggle_sign_off(cx)),
                        ),
                )
                .child(
                    option_toggle(&theme, "Allow empty", allow_empty)
                        .id("toggle-allow-empty")
                        .on_click(
                            cx.listener(|this, _event, _window, cx| this.toggle_allow_empty(cx)),
                        ),
                );
        }

        controls = controls
            .child(
                option_toggle(&theme, "Auto-push", auto_push)
                    .id("toggle-auto-push")
                    .on_click(cx.listener(move |this, _event, _window, cx| {
                        this.toggle_auto_push(&repo_id, cx)
                    })),
            )
            .child(
                div()
                    .id("commit-author-chip")
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .min_w(px(0.0))
                    .h(px(24.0))
                    .px(px(8.0))
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(t.border_default)
                    .cursor_pointer()
                    .hover(move |s| s.bg(t.hover))
                    .on_click(cx.listener(|this, _event, _window, cx| this.open_author_prompt(cx)))
                    .child(icon("user-round", IconSize::Xs, t.text_muted))
                    .child(
                        div()
                            .min_w(px(0.0))
                            .truncate()
                            .text_size(px(11.5))
                            .text_color(t.text_muted)
                            .child(author),
                    ),
            );

        column = column.child(controls);
        column.into_any_element()
    }

    /// The author dialog: effective identity, where each value comes from, and
    /// the repository-local override being edited.
    pub fn render_author_modal(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme;
        let t = theme.repoglance;
        let Some(prompt) = self.author_prompt.clone() else {
            return div().into_any_element();
        };
        let repo_name = self
            .repos
            .iter()
            .find(|repo| repo.id == prompt.repo_id)
            .map(|repo| repo.name.clone())
            .unwrap_or_else(|| prompt.repo_id.clone());

        if !self.author_name_focus.is_focused(window) && !self.author_email_focus.is_focused(window)
        {
            window.focus(&self.author_name_focus, cx);
        }

        let source = match &prompt.identity {
            Some(identity) => {
                let name = identity.effective_name.clone().unwrap_or_default();
                let email = identity.effective_email.clone().unwrap_or_default();
                format!(
                    "Effective: {name} <{email}> · name from {}, email from {}",
                    source_label(&identity.name_source),
                    source_label(&identity.email_source)
                )
            }
            None => "Reading the Git identity…".to_string(),
        };

        div()
            .id("author-backdrop")
            .absolute()
            .top(px(0.0))
            .left(px(0.0))
            .w_full()
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(t.scrim)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _event, _window, cx| this.cancel_author_prompt(cx)),
            )
            .child(
                div()
                    .id("author-card")
                    .occlude()
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .w(px(440.0))
                    .p(px(20.0))
                    .rounded(px(12.0))
                    .border_1()
                    .border_color(t.line)
                    .bg(t.win)
                    .text_color(t.text)
                    .track_focus(&self.modal_focus)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_this, _event, _window, cx| cx.stop_propagation()),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(16.0))
                                    .font_weight(W_SEMIBOLD)
                                    .child("Commit author"),
                            )
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(t.muted)
                                    .child(repo_name),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(t.text_muted)
                            .child(source),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(field_label(&theme, "Name"))
                            .child(self.text_field(
                                FieldId::AuthorName,
                                "Ada Lovelace",
                                FieldVariant::Row,
                                window,
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(field_label(&theme, "Email"))
                            .child(self.text_field(
                                FieldId::AuthorEmail,
                                "ada@example.com",
                                FieldVariant::Row,
                                window,
                                cx,
                            )),
                    )
                    .when_some(prompt.error.clone(), |card, error| {
                        card.child(
                            div()
                                .text_size(px(11.5))
                                .text_color(t.diverged.fg)
                                .child(error),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap(px(8.0))
                            .child(
                                crate::ui::secondary_button(&theme, "Cancel", None)
                                    .id("author-cancel")
                                    .on_click(cx.listener(|this, _event, _window, cx| {
                                        this.cancel_author_prompt(cx)
                                    })),
                            )
                            .child(
                                crate::ui::accent_button(&theme, "Save")
                                    .id("author-save")
                                    .on_click(cx.listener(|this, _event, _window, cx| {
                                        this.submit_author_prompt(cx)
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }
}

/// Lowercased email of a validated `Name <email>` entry.
fn entry_email(entry: &str) -> Option<String> {
    let open = entry.rfind('<')?;
    let close = entry.rfind('>')?;
    (close > open).then(|| entry[open + 1..close].trim().to_ascii_lowercase())
}

/// A labelled switch; the caller adds the id and click handler.
fn option_toggle(theme: &Theme, label: &str, on: bool) -> gpui::Div {
    let t = theme.repoglance;
    div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .cursor_pointer()
        .child(switch(theme, on))
        .child(
            div()
                .text_size(px(12.0))
                .text_color(t.text_secondary)
                .child(label.to_string()),
        )
}

fn field_label(theme: &Theme, text: &str) -> gpui::Div {
    div()
        .text_size(px(11.5))
        .text_color(theme.repoglance.text_muted)
        .child(text.to_string())
}

/// Human-readable config layer for an identity source.
fn source_label(source: &str) -> &'static str {
    match source {
        "repo" => "this repository",
        "global" => "global config",
        "system" => "system config",
        _ => "unset",
    }
}
