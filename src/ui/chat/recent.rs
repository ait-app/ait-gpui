//! Keep a small window of recently visited conversations without keeping
//! any background subscriptions. The anchor is a message sequence number,
//! not a pixel offset from the top of a potentially different host page.
use super::*;
use std::collections::VecDeque;

const RECENT_LIMIT: usize = 6;
const BUDGET: usize = 24 * 1024 * 1024;

pub(super) struct Anchor {
    seq: u64,
    offset: gpui::Pixels,
}

struct Saved {
    agent: String,
    timeline: Timeline,
    expanded: BTreeSet<String>,
    anchor: Option<Anchor>,
    weight: usize,
}

#[derive(Default)]
pub(in crate::ui) struct Recent {
    // Explicit ownership survives a workspace change that updates its selected
    // tab before the old transcript is detached.
    active: Option<String>,
    saved: VecDeque<Saved>,
}

impl Recent {
    pub(in crate::ui) fn forget(&mut self, agent: &str) {
        if self.active.as_deref() == Some(agent) {
            self.active = None;
        }
        self.saved.retain(|s| s.agent != agent);
    }

    fn insert(&mut self, saved: Saved) {
        if saved.weight > BUDGET {
            return;
        }
        self.saved.push_front(saved);
        self.saved.truncate(RECENT_LIMIT);
        while self.saved.iter().map(|s| s.weight).sum::<usize>() > BUDGET {
            self.saved.pop_back();
        }
    }

    fn take(&mut self, id: &str) -> Option<Saved> {
        let i = self.saved.iter().position(|s| s.agent == id)?;
        self.saved.remove(i)
    }
}

impl Desktop {
    pub(super) fn reading_anchor(&self) -> Option<Anchor> {
        if self.following() {
            return None;
        }
        let top = self.chat_scroll.logical_scroll_top();
        let row = self.timeline.entries.get(top.item_ix.saturating_sub(1))?;
        Some(Anchor {
            seq: row.start,
            offset: if top.item_ix == 0 {
                px(0.)
            } else {
                top.offset_in_item
            },
        })
    }

    pub(super) fn restore_anchor(&self, anchor: Anchor) {
        let Some(index) = self
            .timeline
            .entries
            .iter()
            .position(|e| e.contains(anchor.seq))
        else {
            // A rewind or a gap invalidated this particular reading position.
            self.chat_scroll.set_follow_mode(gpui::FollowMode::Tail);
            return;
        };
        self.sync_transcript_count();
        self.chat_scroll.scroll_to(gpui::ListOffset {
            item_ix: index + 1,
            offset_in_item: anchor.offset,
        });
    }

    pub(in crate::ui) fn activate_transcript(&mut self, next: Option<&str>) {
        let anchor = self.reading_anchor();
        let mut timeline = std::mem::take(&mut self.timeline);
        let expanded = std::mem::take(&mut self.expanded);
        self.chat_scroll = transcript_state();
        if let Some(agent) = self.recent.active.take()
            && self.dir.agents.rows.contains_key(&agent)
            && !timeline.entries.is_empty()
            && !timeline.epoch.is_empty()
        {
            let weight = timeline.suspend()
                + expanded
                    .iter()
                    .map(|s| s.len() + size_of::<String>())
                    .sum::<usize>();
            self.recent.insert(Saved {
                agent,
                timeline,
                expanded,
                anchor,
                weight,
            });
        }
        let Some(id) = next else {
            return;
        };
        self.recent.active = Some(id.to_owned());
        if let Some(saved) = self.recent.take(id) {
            self.timeline = saved.timeline;
            self.expanded = saved.expanded;
            if let Some(anchor) = saved.anchor {
                self.restore_anchor(anchor);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn saved(id: usize, weight: usize) -> Saved {
        Saved {
            agent: id.to_string(),
            timeline: Timeline::default(),
            expanded: BTreeSet::new(),
            anchor: None,
            weight,
        }
    }

    #[test]
    fn recent_chats_evict_oldest_by_count_and_size() {
        let mut recent = Recent::default();
        for i in 0..=RECENT_LIMIT {
            recent.insert(saved(i, 1));
        }
        assert!(recent.take("0").is_none());
        recent.insert(saved(8, BUDGET - 1));
        assert_eq!(recent.saved.len(), 2);
        recent.insert(saved(9, BUDGET + 1));
        assert_eq!(recent.saved.len(), 2);
        recent.forget("8");
        assert!(recent.take("8").is_none());
        assert!(recent.take(&RECENT_LIMIT.to_string()).is_some());
        assert!(recent.saved.is_empty());
    }
}
