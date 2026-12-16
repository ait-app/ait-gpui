use super::*;

fn message(seq: u64) -> Entry {
    let (kind, body) = if seq.is_multiple_of(2) {
        ("user_message", format!("Check the result for run {seq}"))
    } else {
        (
            "assistant_message",
            format!(
                "**Run {seq}** finished.\n\n{}",
                "The build passed. ".repeat(1 + (seq as usize % 12))
            ),
        )
    };
    Entry::projected(&json!({"seqStart":seq,"seqEnd":seq,"item":{"type":kind,"text":body}}))
}

impl Harness {
    pub(super) fn verify_math(&mut self) -> Result<()> {
        use std::sync::atomic::Ordering;
        let count = math::RENDERED.load(Ordering::Relaxed);
        let (original,scroll)=self.update(|s,_,cx|{
            let original=std::mem::take(&mut s.timeline);
            let scroll=std::mem::replace(&mut s.chat_scroll,chat::transcript_state());
            let turn=|seq:u64,kind:&str,body:&str|Entry::projected(&json!({"seqStart":seq,"seqEnd":seq,"item":{"type":kind,"text":body}}));
            s.timeline.entries=vec![
                turn(71001,"user_message",r"Find the **mean** of the first $n$ integers, then show the result for \(n=10\)."),
                turn(71002,"assistant_message","Pair the outer terms. Each pair adds to $n+1$.\n\n\\[\\frac{1}{n}\\sum_{i=1}^{n} i = \\frac{n+1}{2}\\]\n\nFor $n=10$ the mean is **5.5**. The literal expression is \u{60}(n + 1) / 2\u{60}.\n\nA shell variable like $PATH or a price of $5 stays as written."),
            ];
            cx.notify();
            (original,scroll)
        })?;
        self.until(
            "inline and display equations rendered in the native transcript",
            |_| math::RENDERED.load(Ordering::Relaxed) >= count + 5,
        )?;
        self.snapshot("equations")?;
        self.update(|_, w, cx| apply_theme(Appearance::Dark, Some(w), cx))?;
        self.snapshot("equations-dark")?;
        self.update(|s, w, cx| {
            apply_theme(Appearance::Light, Some(w), cx);
            s.timeline = original;
            s.chat_scroll = scroll;
            cx.notify();
        })?;
        self.frame()
    }

    pub(super) fn verify_long_history(&mut self) -> Result<()> {
        let (timeline, list) = self.update(|s, _, cx| {
            let old = std::mem::take(&mut s.timeline);
            let list = std::mem::replace(&mut s.chat_scroll, chat::transcript_state());
            s.timeline.epoch = "test-epoch".into();
            s.timeline.older = true;
            s.timeline.entries = (101..=5100).map(message).collect();
            cx.notify();
            (old, list)
        })?;
        self.frame()?;
        let rendered =
            self.update(|s, _, _| s.timeline.entries.iter().filter(|e| e.rendered()).count())?;
        ensure!(
            rendered > 0 && rendered < 60,
            "Created {rendered} of 5000 messages on initial layout"
        );
        eprintln!("✓ Created {rendered} of 5000 messages for the first viewport");
        self.update(|s, _, cx| {
            let agent = s.agent_id().unwrap().to_owned();
            s.show_location(&agent, "test-epoch", 1611);
            cx.notify();
        })?;
        self.until(
            "jumped to an earlier message without rendering intervening pages",
            |s| {
                s.chat_scroll.logical_scroll_top().item_ix == 1511
                    && !s.following()
                    && s.timeline.entries[1510].rendered()
            },
        )?;
        self.snapshot("long-history")?;
        self.update(|s, _, cx| {
            s.timeline.entries.splice(..0, (1..=100).map(message));
            s.prepend_transcript(100);
            s.timeline.entries.push(message(5101));
            cx.notify();
        })?;
        self.frame()?;
        ensure!(
            self.update(|s, _, _| {
                s.chat_scroll.logical_scroll_top().item_ix == 1611
                    && s.timeline.entries.iter().filter(|e| e.rendered()).count() < 100
                    && !s.following()
            })?,
            "Appending a reply or loading older messages moved the reading position"
        );
        self.update(|s, _, cx| {
            let agent = s.agent_id().unwrap().to_owned();
            let hidden = s.chat_scroll.clone();
            s.timeline.loading = true;
            s.timeline.refresh_pending = true;
            s.expanded.insert("test-tool".into());
            s.activate_transcript(None);
            // A delayed event belonging to the old list must not move the
            // visible conversation after the user switches back.
            hidden.set_follow_mode(gpui::FollowMode::Tail);
            s.activate_transcript(Some(&agent));
            s.timeline.entries.push(message(5102));
            cx.notify();
        })?;
        self.until("returned to the same message after switching away", |s| {
            s.chat_scroll.logical_scroll_top().item_ix == 1611
                && !s.following()
                && s.expanded.contains("test-tool")
                && !s.timeline.loading
                && !s.timeline.refresh_pending
        })?;
        self.click("bottom")?;
        self.until("followed new replies at the bottom of long history", |s| {
            s.following() && s.timeline.entries.last().is_some_and(|e| e.rendered())
        })?;
        self.update(|s, _, cx| {
            s.expanded.remove("test-tool");
            s.timeline = timeline;
            s.chat_scroll = list;
            cx.notify();
        })?;
        let old = self.update(|s, w, cx| {
            let last = s.timeline.entries.last().unwrap().end;
            s.show_page(Page::Board, w, cx);
            last
        })?;
        self.click("back")?;
        self.until("revalidated cached messages with the host", |s| {
            s.connection.subscriptions.contains_key(&Stream::Timeline)
                && !s.timeline.loading
                && s.timeline.error.is_none()
                && s.timeline.entries.last().is_some_and(|e| e.end >= old)
        })?;
        Ok(())
    }
}
