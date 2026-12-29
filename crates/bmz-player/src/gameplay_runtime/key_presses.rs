//! Profile totals are independent of score eligibility and renderer cadence.
//! Gameplay counts its own new input edges; SQLite receives only finished deltas.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use bmz_core::input::{InputKind, InputSource};
use bmz_gameplay::session::{GameSession, PlayState, SessionFrame, SkinRuntimeEventKind};
use bmz_render::snapshot::{KeyPressCounts, KeyPressTotals};

use crate::datetime::local_date;
use crate::storage::score_db::ScoreDatabase;

fn unix_seconds() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64
}

struct DailyDelta {
    date: i64,
    presses: KeyPressCounts,
}

// A short-lived lock may outlast SQLite's busy timeout. Keep one unsaved
// delta per local date until the next submission, then try once more on exit.
fn save_deltas(
    rx: mpsc::Receiver<Box<DailyDelta>>,
    mut save: impl FnMut(i64, &KeyPressCounts) -> anyhow::Result<()>,
) {
    let mut pending = BTreeMap::<i64, KeyPressCounts>::new();
    while let Ok(first) = rx.recv() {
        for delta in std::iter::once(first).chain(rx.try_iter()) {
            let counts = pending.entry(delta.date).or_default();
            for (saved, new) in counts.iter_mut().flatten().zip(delta.presses.into_iter().flatten())
            {
                *saved += new;
            }
        }
        pending.retain(|&date, counts| {
            if let Err(error) = save(date, counts) {
                tracing::warn!(%error, date, "deferring key press save");
                return true;
            }
            false
        });
    }
    for (date, counts) in pending {
        if let Err(error) = save(date, &counts) {
            tracing::error!(%error, date, "failed to save key press totals on shutdown");
        }
    }
}

struct ProfileTotals {
    date: i64,
    counts: Arc<KeyPressTotals>,
    // A retiring worker can deliver yesterday's last input after the
    // next attempt has already started on the new day.
    other_days: BTreeMap<i64, KeyPressCounts>,
}

impl ProfileTotals {
    fn at(&mut self, date: i64) -> &mut Arc<KeyPressTotals> {
        if self.date != date {
            let today = &mut Arc::make_mut(&mut self.counts).today;
            let next = self.other_days.remove(&date).unwrap_or_default();
            self.other_days.insert(self.date, std::mem::replace(today, next));
            self.date = date;
        }
        &mut self.counts
    }
}

/// Created before the profile's first Play. A retry can start before the
/// preceding worker retires, so share live counts instead of reloading SQLite.
pub(crate) struct KeyPressProfile {
    totals: Arc<Mutex<ProfileTotals>>,
    imported_date: i64,
    imported: Box<KeyPressTotals>,
    tx: Option<mpsc::Sender<Box<DailyDelta>>>,
    writer: Option<JoinHandle<()>>,
}

impl KeyPressProfile {
    pub(crate) fn load(db: &ScoreDatabase) -> Self {
        let date = local_date(unix_seconds());
        let (counts, imported) = db.key_press_breakdown(date).unwrap_or_else(|error| {
            tracing::warn!(%error, "failed to load key press totals");
            Default::default()
        });
        let writer = db.file_path().and_then(|path| {
            let (tx, rx) = mpsc::channel::<Box<DailyDelta>>();
            let worker = thread::Builder::new().name("key-press-save".into()).spawn(move || {
                save_deltas(rx, |date, counts| {
                    ScoreDatabase::open(&path)?.add_key_presses(date, counts)
                });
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
            imported_date: date,
            imported: Box::new(imported),
            totals: Arc::new(Mutex::new(ProfileTotals {
                date,
                counts: Arc::new(counts),
                other_days: BTreeMap::new(),
            })),
            tx,
            writer,
        }
    }

    /// A retiring worker may still have unsaved local presses. Replace just
    /// the external contribution without restarting or waiting for the writer.
    pub(crate) fn refresh_imported(&mut self, db: &ScoreDatabase) -> anyhow::Result<()> {
        let date = local_date(unix_seconds());
        let (_, imported) = db.key_press_breakdown(date)?;
        let mut totals = self.totals.lock().unwrap();
        let old = Arc::make_mut(totals.at(self.imported_date));
        for (n, previous) in
            old.today.iter_mut().flatten().zip(self.imported.today.iter().flatten())
        {
            *n -= previous;
        }
        let current = Arc::make_mut(totals.at(date));
        for (side, lanes) in current.total.iter_mut().enumerate() {
            for (offset, count) in lanes.iter_mut().enumerate() {
                *count = *count - self.imported.total[side][offset] + imported.total[side][offset];
                current.today[side][offset] += imported.today[side][offset];
            }
        }
        *self.imported = imported;
        self.imported_date = date;
        Ok(())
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
        // This counter belongs to the host. A local battle's merged skin events also
        // contain 2P lanes, which are outside the host's native SP chart.
        let mode = session.chart.layout_key_mode().raw();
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
    fn key_press_writer_keeps_only_failed_deltas_and_drains_on_shutdown() {
        let (tx, rx) = mpsc::channel();
        let delta = |day, count| {
            let mut presses = KeyPressCounts::default();
            presses[1][26] = count;
            Box::new(DailyDelta { date: day, presses })
        };
        tx.send(delta(1, 1)).unwrap();
        tx.send(delta(1, 2)).unwrap();
        tx.send(delta(2, 7)).unwrap();
        let mut calls = Vec::new();
        // Move the sender into the test writer so the second batch cannot be
        // coalesced with the first one until after the simulated lock.
        let mut channel = Some(tx);
        save_deltas(rx, |day, counts| {
            calls.push((day, counts[1][26]));
            if day == 1 {
                if let Some(tx) = channel.take() {
                    tx.send(delta(1, 5)).unwrap();
                }
                if calls.len() < 4 {
                    anyhow::bail!("database busy");
                }
            }
            Ok(())
        });
        assert_eq!(calls, [(1, 3), (2, 7), (1, 8), (1, 8)]);
    }

    #[test]
    fn refreshing_imported_presses_preserves_live_deltas() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("score.db");
        crate::storage::migration::migrate_score_db(&path).unwrap();
        let db = ScoreDatabase::open(&path).unwrap();
        let day = local_date(unix_seconds());
        db.conn()
            .execute("INSERT INTO imported_key_press_counts VALUES (?1,0,1,8)", [day])
            .unwrap();
        let mut profile = KeyPressProfile::load(&db);
        let mut retiring = profile.begin();
        retiring.record(day, [(0, 1)].into_iter());
        assert_eq!(retiring.snapshot.total[0][1], 9);
        db.conn().execute("UPDATE imported_key_press_counts SET presses=2", []).unwrap();
        profile.refresh_imported(&db).unwrap();
        profile.refresh_imported(&db).unwrap();
        let current = profile.begin();
        assert_eq!(current.snapshot.total[0][1], 3);
        assert_eq!(current.snapshot.today[0][1], if current.date == day { 3 } else { 0 });
        drop((retiring, current));
        profile.finish();
        assert_eq!(db.key_press_totals(day).unwrap().today[0][1], 3);
    }

    #[test]
    fn key_press_retiring_worker_preserves_the_next_attempt_across_midnight() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("score.db");
        crate::storage::migration::migrate_score_db(&path).unwrap();
        let db = ScoreDatabase::open(&path).unwrap();
        let profile = KeyPressProfile::load(&db);
        let mut retiring = profile.begin();
        let mut current = profile.begin();
        retiring.record(20261231, [(0, 1)].into_iter());
        current.record(20270101, [(0, 1), (0, 2)].into_iter());
        retiring.record(20261231, [(0, 1)].into_iter());
        assert_eq!(retiring.snapshot.today[0][1], 2);
        current.record(20270101, [(0, 2)].into_iter());
        assert_eq!(&current.snapshot.today[0][1..=2], &[1, 2]);
        assert_eq!(&current.snapshot.total[0][1..=2], &[3, 2]);
        let expected = current.snapshot.clone();
        drop((retiring, current));
        profile.finish();
        assert_eq!(db.key_press_totals(20270101).unwrap(), *expected);
        assert_eq!(db.key_press_totals(20261231).unwrap().today[0][1], 2);
    }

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
