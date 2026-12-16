use super::*;
use uuid::Uuid;

struct SummaryJob {
    dialog: Uuid,
    workspace: String,
    selection: Selection,
    context: Rc<Fork>,
    summaries: ContextSummaries,
}

impl Desktop {
    pub(super) fn fork(&mut self, id: &str, boundary: Option<&Value>) {
        let workspace = self.workspace.clone();
        let mut params = json!({"agentId":id});
        if let Some(cursor) = boundary {
            params["boundaryCursor"] = cursor.clone();
        }
        self.rpc("agent.fork_context", params, move |s, mut data, w, cx| {
            if s.workspace != workspace || s.page != Page::Workspace || s.modal.is_some() {
                return;
            }
            let Some(context) = Fork::from_payload(data["attachment"].take()) else {
                s.fail("No context is available for this conversation.");
                return;
            };
            s.choose_context(Rc::new(context), None, w, cx);
        });
    }

    fn attach_context(&mut self, attachment: Option<Attachment>, w: &mut Window, cx: &mut Cx) {
        let Some(attachment) = attachment else {
            self.fail("The conversation is too large to attach.");
            return;
        };
        self.new_agent(w, cx);
        self.add_attachment(attachment);
    }

    pub(in crate::ui) fn choose_context(
        &mut self,
        context: Rc<Fork>,
        error: Option<String>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let full = context.full();
        let size = context.size().div_ceil(1024);
        if error.is_none() && size <= 48 && full.is_some() {
            self.attach_context(full, w, cx);
            return;
        }
        let mut choices = Vec::new();
        if let Some(full) = full {
            choices.push(Choice::new(
                "copy",
                "Keep full context",
                format!("{size} KiB from the conversation"),
                move |s, w, cx| s.attach_context(Some(full.clone()), w, cx),
            ));
        }
        let recent = context.clone();
        choices.push(Choice::new(
            "clock",
            "Keep only recent messages",
            "Attach up to 32 KiB without contacting a model",
            move |s, w, cx| s.attach_context(recent.short(None), w, cx),
        ));
        let model = self.selection.clone();
        if self.supports("agent.context.compact")
            && !model.provider.is_empty()
            && context.summaries().requests() > 0
        {
            let name = provider_label(&model.provider);
            let detail = if model.model.is_empty() {
                name.to_owned()
            } else {
                format!("{name} · {}", model.model)
            };
            choices.push(Choice::new("sparkles", "Summarize earlier messages", format!("{detail} · Keep recent messages unchanged"), move |s, w, cx| {
                let context = context.clone();
                let model = model.clone();
                let count = context.summaries().requests();
                let description = format!("Send the earlier messages to {detail} for a summary. This uses up to {count} model requests and may incur charges. You can review the attachment before sending your draft.");
                s.form("Summarize conversation?", description, "Summarize", vec![], w, cx, move |s, _, w, cx| {
                    let dialog = s.progress("Summarizing conversation".into(), "Close to stop after the current request.", w, cx);
                    s.summarize_context(
                        SummaryJob {
                            dialog,
                            workspace: s.workspace.clone(),
                            selection: model.clone(),
                            summaries: context.summaries(),
                            context: context.clone(),
                        },
                        w,
                        cx,
                    );
                    Ok(())
                });
            }));
        }
        self.picker(format!("Conversation context · {size} KiB"), choices, w, cx);
        if let Some(error) = error {
            self.fail(error);
        }
    }

    fn summarize_context(&mut self, mut job: SummaryJob, w: &mut Window, cx: &mut Cx) {
        let dialog = job.dialog;
        let Some(params) = job.summaries.next(self.cwd(), &job.selection) else {
            self.dismiss(w, cx);
            self.attach_context(job.context.full(), w, cx);
            return;
        };
        if !self.request("agent.context.compact", params, move |s, reply, w, cx| {
            if !s.in_progress(dialog) || s.workspace != job.workspace {
                return;
            }
            match checked(reply).and_then(|data| job.summaries.accept(&data)) {
                Ok(None) => s.summarize_context(job, w, cx),
                Ok(Some(summary)) => {
                    s.dismiss(w, cx);
                    if let Some(attachment) = job.context.short(Some(&summary)) {
                        s.attach_context(Some(attachment), w, cx)
                    } else {
                        s.choose_context(
                            job.context,
                            Some("Summary exceeds the attachment limit.".into()),
                            w,
                            cx,
                        );
                    }
                }
                Err(error) => {
                    s.dismiss(w, cx);
                    s.choose_context(
                        job.context,
                        Some(format!("Couldn’t summarize · {error}")),
                        w,
                        cx,
                    );
                }
            }
        }) {
            self.dismiss(w, cx);
        }
    }
}
