use std::collections::VecDeque;

use poise::ChoiceParameter;

use crate::source::Track;

#[derive(Clone, Copy, Debug, Default, PartialEq, ChoiceParameter)]
pub enum Repeat {
    #[default]
    #[name = "off"]
    Off,
    #[name = "one"]
    One,
    #[name = "all"]
    All,
}

/// How the current track stopped.
#[derive(Clone, Copy, Debug)]
pub enum End {
    Finished,
    Skipped,
    /// Never replayed or re-queued, so a broken track cannot loop forever.
    Failed,
}

#[derive(Debug, PartialEq)]
pub enum Next {
    Play(Track),
    /// The queue ran dry with autoplay on: look up a track related to this video id.
    FetchRelated(String),
    Idle,
}

#[derive(Debug, PartialEq)]
pub enum Enqueued {
    Playing,
    Queued(usize),
}

/// The queue as a pure state machine: no I/O, the actor carries out each `Next`.
#[derive(Default)]
pub struct Queue {
    current: Option<Track>,
    upcoming: VecDeque<Track>,
    pub repeat: Repeat,
    pub autoplay: bool,
}

impl Queue {
    pub fn current(&self) -> Option<&Track> {
        self.current.as_ref()
    }

    pub fn enqueue(&mut self, track: Track) -> Enqueued {
        if self.current.is_none() {
            self.current = Some(track);
            Enqueued::Playing
        } else {
            self.upcoming.push_back(track);
            Enqueued::Queued(self.upcoming.len())
        }
    }

    pub fn advance(&mut self, end: End) -> Next {
        let Some(done) = self.current.take() else { return Next::Idle };
        match (end, self.repeat) {
            (End::Failed, _) => {},
            (End::Finished, Repeat::One) => {
                self.current = Some(done.clone());
                return Next::Play(done);
            },
            (_, Repeat::All) => self.upcoming.push_back(done.clone()),
            (End::Finished | End::Skipped, Repeat::Off | Repeat::One) => {},
        }
        match self.upcoming.pop_front() {
            Some(next) => {
                self.current = Some(next.clone());
                Next::Play(next)
            },
            None if self.autoplay => Next::FetchRelated(done.id),
            None => Next::Idle,
        }
    }

    pub fn view(&self) -> String {
        let mut s = format!(
            "**Queue** (repeat: {}, autoplay: {})\n",
            self.repeat.name(),
            if self.autoplay { "on" } else { "off" }
        );
        s += &self.current.as_ref().map_or("(idle)".into(), |t| format!("Playing: {}", t.title));
        for (i, t) in self.upcoming.iter().take(10).enumerate() {
            s += &format!("\n{}. {}", i + 1, t.title);
        }
        if self.upcoming.len() > 10 {
            s += &format!("\n...and {} more", self.upcoming.len() - 10);
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(id: &str) -> Track {
        Track { title: id.to_uppercase(), url: format!("https://youtu.be/{id}"), id: id.into() }
    }

    fn queue(repeat: Repeat, autoplay: bool, ids: &[&str]) -> Queue {
        let mut q = Queue { repeat, autoplay, ..Queue::default() };
        for id in ids {
            q.enqueue(t(id));
        }
        q
    }

    #[test]
    fn first_track_plays_and_later_ones_get_queue_positions() {
        let mut q = Queue::default();
        assert_eq!(q.enqueue(t("a")), Enqueued::Playing);
        assert_eq!(q.enqueue(t("b")), Enqueued::Queued(1));
        assert_eq!(q.enqueue(t("c")), Enqueued::Queued(2));
        assert_eq!(q.current(), Some(&t("a")));
    }

    #[test]
    fn repeat_off_plays_in_order_then_idles() {
        let mut q = queue(Repeat::Off, false, &["a", "b", "c"]);
        assert_eq!(q.advance(End::Finished), Next::Play(t("b")));
        assert_eq!(q.advance(End::Skipped), Next::Play(t("c")));
        assert_eq!(q.advance(End::Finished), Next::Idle);
        assert_eq!(q.current(), None);
        assert_eq!(q.advance(End::Skipped), Next::Idle);
    }

    #[test]
    fn repeat_one_replays_until_skipped() {
        let mut q = queue(Repeat::One, false, &["a", "b"]);
        assert_eq!(q.advance(End::Finished), Next::Play(t("a")));
        assert_eq!(q.advance(End::Finished), Next::Play(t("a")));
        assert_eq!(q.advance(End::Skipped), Next::Play(t("b")));
        assert_eq!(q.advance(End::Finished), Next::Play(t("b")));
    }

    #[test]
    fn repeat_all_cycles_the_queue_and_skip_keeps_the_track() {
        let mut q = queue(Repeat::All, true, &["a", "b"]);
        assert_eq!(q.advance(End::Finished), Next::Play(t("b")));
        assert_eq!(q.advance(End::Skipped), Next::Play(t("a")));
        assert_eq!(q.advance(End::Finished), Next::Play(t("b")));
    }

    #[test]
    fn failed_track_is_dropped_even_under_repeat() {
        let mut q = queue(Repeat::One, false, &["a", "b"]);
        assert_eq!(q.advance(End::Failed), Next::Play(t("b")));
        let mut q = queue(Repeat::All, false, &["a"]);
        assert_eq!(q.advance(End::Failed), Next::Idle);
    }

    #[test]
    fn autoplay_asks_for_a_track_related_to_the_last_one() {
        let mut q = queue(Repeat::Off, true, &["a", "b"]);
        assert_eq!(q.advance(End::Finished), Next::Play(t("b")));
        assert_eq!(q.advance(End::Finished), Next::FetchRelated("b".into()));
        assert_eq!(q.current(), None);
        // The related track arrives through the normal enqueue path.
        assert_eq!(q.enqueue(t("r")), Enqueued::Playing);
        assert_eq!(q.current(), Some(&t("r")));
    }

    #[test]
    fn view_lists_current_and_upcoming_with_modes() {
        let q = queue(Repeat::All, true, &["a", "b"]);
        assert_eq!(q.view(), "**Queue** (repeat: all, autoplay: on)\nPlaying: A\n1. B");
        assert!(Queue::default().view().ends_with("(idle)"));
    }
}
