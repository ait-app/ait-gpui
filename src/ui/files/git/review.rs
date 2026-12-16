use super::*;

impl Desktop {
    pub(super) fn comment_on_line(&mut self, index: usize, w: &mut Window, cx: &mut Cx) {
        let Tab::Changes(path) = self.tab() else {
            return;
        };
        let Some(view) = self.view() else { return };
        let Some(file) = view.diff.iter().find(|f| &f.path == path) else {
            return;
        };
        let Some(row) = file.lines.get(index) else {
            return;
        };
        let number = view
            .reviews
            .iter()
            .position(|comment| comment.matches(path, row, &view.diff_options));
        if let Some(number) = number {
            self.comment_details(number, w, cx);
        } else if let Some(comment) = ReviewComment::capture(file, index, &view.diff_options) {
            self.edit_comment(comment, None, w, cx);
        }
    }

    fn edit_comment(
        &mut self,
        comment: ReviewComment,
        index: Option<usize>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let workspace = self.workspace.clone();
        self.form(
            comment.location(),
            format!(
                "{}   {}",
                comment.mode.title(),
                label(comment.source(), 165)
            ),
            if index.is_some() {
                "Save comment"
            } else {
                "Add comment"
            },
            vec![
                Field::new(tr("Review comment"), "What should the agent look at?")
                    .value(&comment.body)
                    .multiline(),
            ],
            w,
            cx,
            move |s, fields, _, _| {
                let body = fields[0].trim();
                if body.is_empty() {
                    return Err("Enter a comment.".into());
                }
                let Some(view) = s.views.get_mut(&workspace) else {
                    return Err("The workspace has closed.".into());
                };
                let mut edited = comment.clone();
                edited.body = body.into();
                if let Some(index) = index {
                    let previous = view
                        .reviews
                        .get_mut(index)
                        .ok_or("This comment has been removed.")?;
                    *previous = edited;
                } else {
                    view.reviews.push(edited);
                }
                Ok(())
            },
        );
    }

    fn comment_details(&mut self, number: usize, w: &mut Window, cx: &mut Cx) {
        let Some(comment) = self.view().and_then(|v| v.reviews.get(number)).cloned() else {
            return;
        };
        let workspace = self.workspace.clone();
        self.reader(
            comment.location(),
            format!(
                "{}\n{}\n\n{}",
                comment.mode.title(),
                comment.source(),
                comment.body
            ),
            vec![
                Choice::new("pencil", tr("Edit"), "", move |s, w, cx| {
                    s.edit_comment(comment.clone(), Some(number), w, cx);
                }),
                Choice::new("trash", tr("Remove"), "", move |s, _, _| {
                    if let Some(view) = s.views.get_mut(&workspace)
                        && number < view.reviews.len()
                    {
                        view.reviews.remove(number);
                    }
                })
                .danger(),
            ],
            w,
            cx,
        );
    }

    pub(super) fn review_menu(&mut self, w: &mut Window, cx: &mut Cx) {
        let Some(view) = self.view() else { return };
        let mut choices = vec![
            Choice::new(
                "message-square-plus",
                "Attach to a new agent draft",
                "Edit before sending",
                |s, w, cx| s.attach_review(s.fresh_draft(), w, cx),
            ),
            Choice::new(
                "messages-square",
                "Attach to an existing agent…",
                "Choose a conversation",
                |s, w, cx| {
                    let options = s
                        .dir
                        .for_workspace(&s.workspace)
                        .into_iter()
                        .filter(|agent| agent.writable())
                        .map(|agent| {
                            let id = agent.id.clone();
                            Choice::new(
                                "message-square",
                                agent.name(),
                                agent.model(),
                                move |s, w, cx| s.attach_review(Tab::Agent(id.clone()), w, cx),
                            )
                        })
                        .collect::<Vec<_>>();
                    if options.is_empty() {
                        s.fail("There are no writable conversations in this workspace.");
                    } else {
                        s.picker("Attach review to…", options, w, cx);
                    }
                },
            ),
        ];
        choices.extend(view.reviews.iter().enumerate().map(|(i, comment)| {
            Choice::new(
                "message-square",
                comment.location(),
                label(&comment.body, 100),
                move |s, w, cx| {
                    s.comment_details(i, w, cx);
                },
            )
        }));
        self.picker("Review comments", choices, w, cx);
    }

    fn attach_review(&mut self, tab: Tab, w: &mut Window, cx: &mut Cx) {
        if let Tab::Agent(id) = &tab
            && !self
                .dir
                .for_workspace(&self.workspace)
                .iter()
                .any(|a| &a.id == id && a.writable())
        {
            self.fail("This conversation is no longer available.");
            return;
        }
        let Some(view) = self.view() else { return };
        if !self.feature("checkout-diff-all-v1")
            && view.reviews.iter().any(|c| c.mode == Comparison::All)
        {
            self.fail("The current host cannot accept reviews of All changes.");
            return;
        }
        let attachments = reviews(self.cwd(), &view.reviews);
        self.open_tab(tab, w, cx);
        let draft = self.drafts.entry(self.draft_key.clone()).or_default();
        if draft.sending {
            self.fail("Wait for the previous message to finish sending.");
            return;
        }
        draft.attachments.extend(attachments);
        draft.changed();
        self.view_mut().reviews.clear();
        self.focus_composer(w, cx);
    }
}
