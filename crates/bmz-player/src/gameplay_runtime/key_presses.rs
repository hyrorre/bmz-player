//! Profile totals are independent of score eligibility and renderer cadence.
//! Gameplay counts its own new input edges; SQLite receives only finished deltas.

use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use bmz_core::input::{InputKind, InputSource};
use bmz_gameplay::session::{GameSession, PlayState, SessionFrame, SkinRuntimeEventKind};
use bmz_render::snapshot::{KeyPressCounts, KeyPressTotals};

use crate::storage::score_db::ScoreDatabase;

fn unix_seconds() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64
}

// A calendar key keeps DST changes out of the day-boundary calculation.
fn local_date(seconds: i64) -> i64 {
    let date = crate::datetime::local_datetime(seconds);
    date.year * 10_000 + i64::from(date.month * 100 + date.day)
}

struct DailyDelta {
    date: i64,
    presses: KeyPressCounts,
}

struct ProfileTotals {
    date: i64,
    counts: Arc<KeyPressTotals>,
}

impl ProfileTotals {
    fn at(&mut self, date: i64) -> &mut Arc<KeyPressTotals> {
        if self.date != date {
            self.date = date;
            Arc::make_mut(&mut self.counts).today = KeyPressCounts::default();
        }
        &mut self.counts
    }
}

/// Created before the profile's first Play. A retry can start before the
/// preceding worker retires, so share live counts instead of reloading SQLite.
pub(crate) struct KeyPressProfile {
    totals: Arc<Mutex<ProfileTotals>>,
    tx: Option<mpsc::Sender<Box<DailyDelta>>>,
    writer: Option<JoinHandle<()>>,
}

impl KeyPressProfile {
    pub(crate) fn load(db: &ScoreDatabase) -> Self {
        let date = local_date(unix_seconds());
        let counts = db.key_press_totals(date).unwrap_or_else(|error| {
            tracing::warn!(%error, "failed to load key press totals");
            KeyPressTotals::default()
        });
        let writer = db.file_path().and_then(|path| {
            let (tx, rx) = mpsc::channel::<Box<DailyDelta>>();
            let worker = thread::Builder::new().name("key-press-save".into()).spawn(move || {
                for delta in rx {
                    if let Err(error) = ScoreDatabase::open(&path)
                        .and_then(|mut db| db.add_key_presses(delta.date, &delta.presses))
                    {
                        tracing::warn!(%error, date = delta.date, "failed to save key press totals");
                    }
                }
            });
            match worker {
                Ok(worker) => Some((tx, worker)),
                Err(error) => {
                    tracing::warn!(%error, "key press totals will be session-only");
                    None
                }
            }
        });
        let (tx, writer) = writer.unzip();
        Self {
            totals: Arc::new(Mutex::new(ProfileTotals { date, counts: Arc::new(counts) })),
            tx,
            writer,
        }
    }

    pub(super) fn begin(&self) -> PlayKeyPressCounter {
        let now = unix_seconds();
        let date = local_date(now);
        let snapshot = self.totals.lock().unwrap().at(date).clone();
        PlayKeyPressCounter {
            totals: self.totals.clone(),
            snapshot,
            tx: self.tx.clone(),
            pending: None,
            date,
            last_second: now,
            next_check: Instant::now(),
        }
    }

    /// Release the profile's sender without waiting on a retiring gameplay worker.
    pub(crate) fn poll_finish(&mut self) -> bool {
        self.tx = None;
        self.writer.as_ref().is_none_or(JoinHandle::is_finished)
    }

    /// Only on profile change or process exit, after retiring the active client.
    /// A detached gameplay worker retains a sender until it submits its last delta.
    pub(crate) fn finish(self) {
        drop(self.tx);
        if let Some(worker) = self.writer
            && worker.join().is_err()
        {
            tracing::error!("key press save worker panicked");
        }
    }
}

pub(super) struct PlayKeyPressCounter {
    totals: Arc<Mutex<ProfileTotals>>,
    pub(super) snapshot: Arc<KeyPressTotals>,
    tx: Option<mpsc::Sender<Box<DailyDelta>>>,
    pending: Option<Box<DailyDelta>>,
    date: i64,
    last_second: i64,
    next_check: Instant,
}

impl PlayKeyPressCounter {
    pub(super) fn advance(&mut self, session: &GameSession, frame: &SessionFrame, now: Instant) {
        let mode = session.chart.metadata.key_mode;
        let mut presses = frame
            .skin_events
            .iter()
            .filter_map(|event| {
                let SkinRuntimeEventKind::Input(input) = &event.kind else { return None };
                if input.kind != InputKind::Press
                    || input.source != InputSource::Human
                    || session.replay_player.is_some()
                    || session.display_only_lane_mask[input.lane.index()]
                    || session
                        .autoplay
                        .as_ref()
                        .is_some_and(|auto| auto.is_lane_enabled(input.lane))
                    || !mode.active_lanes().contains(&input.lane)
                {
                    return None;
                }
                Some((usize::from(mode.is_second_player(input.lane)), mode.side_key(input.lane)))
            })
            .peekable();
        // Check every accepted batch at the local day boundary. When idle (or
        // replaying) update "today" without doing a civil-time lookup per frame.
        if presses.peek().is_some() || now >= self.next_check {
            let second = unix_seconds();
            let date = if second != self.last_second {
                self.last_second = second;
                local_date(second)
            } else {
                self.date
            };
            self.next_check = now + Duration::from_secs(1);
            self.record(date, presses);
        }
        if matches!(frame.state, PlayState::Finished | PlayState::Failed) {
            self.flush();
        }
    }

    fn record(&mut self, date: i64, presses: impl Iterator<Item = (usize, usize)>) {
        if date != self.date {
            self.flush();
            self.date = date;
        }
        // Only consecutive attempts share this short in-memory update. No
        // rendering, file access or message sends take place under the lock.
        let mut totals = self.totals.lock().unwrap();
        let counts = totals.at(self.date);
        for (side, offset) in presses {
            let delta = self.pending.get_or_insert_with(|| {
                Box::new(DailyDelta { date: self.date, presses: KeyPressCounts::default() })
            });
            delta.presses[side][offset] += 1;
            let view = Arc::make_mut(counts);
            view.total[side][offset] += 1;
            view.today[side][offset] += 1;
        }
        self.snapshot.clone_from(counts);
    }

    fn flush(&mut self) {
        if let Some(delta) = self.pending.take()
            && let Some(tx) = &self.tx
            && tx.send(delta).is_err()
        {
            tracing::error!("key press save worker unavailable");
        }
    }
}

impl Drop for PlayKeyPressCounter {
    fn drop(&mut self) {
        // Quick retry, renderer loss and immediate exit can bypass Result.
        self.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn midnight_rotates_a_live_attempt_without_recounting_the_previous_day() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("score.db");
        crate::storage::migration::migrate_score_db(&path).unwrap();
        let db = ScoreDatabase::open(&path).unwrap();
        let profile = KeyPressProfile::load(&db);
        let mut play = profile.begin();
        play.record(20261231, [(0, 0), (0, 0), (1, 7)].into_iter());
        let before = play.snapshot.clone();
        play.record(20270101, std::iter::empty());
        assert_eq!(play.snapshot.today, KeyPressCounts::default());
        assert_eq!(play.snapshot.total, before.total);
        play.record(20270101, [(1, 7), (0, 1)].into_iter());
        assert_eq!(before.today[1][7], 1);
        assert_eq!(before.today[0][0], 2);
        assert_eq!(play.snapshot.today[0][0], 0);
        assert_eq!(play.snapshot.today[1][7], 1);
        assert_eq!(play.snapshot.total[1][7], 2);
        let latest = play.snapshot.clone();
        play.flush();
        play.flush();
        drop(play);
        profile.finish();
        assert_eq!(db.key_press_totals(20270101).unwrap(), *latest);
        assert_eq!(db.key_press_totals(20261231).unwrap().today, before.today);
    }
}
