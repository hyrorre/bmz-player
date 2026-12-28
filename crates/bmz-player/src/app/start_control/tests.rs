use super::*;

fn gate(now: Instant, phase: Phase) -> Gate {
    Gate { id: AttemptId(7), hash: [0xab; 32], generation: 1, deadline: now + HOLD_LIMIT, phase }
}

#[test]
fn attempt_ids_cannot_be_reused_even_after_cancel() {
    let mut state = Control::default();
    assert!(!state.claim(AttemptId(0)));
    assert!(state.claim(AttemptId(7)));
    assert!(!state.claim(AttemptId(7)));
    assert!(!state.claim(AttemptId(3)));
    assert!(state.claim(AttemptId(u64::MAX)));
    assert!(!state.claim(AttemptId(1)));
}

#[test]
fn release_only_accepts_one_matching_ready_attempt() {
    let now = Instant::now();
    for phase in [Phase::Loading, Phase::Checking] {
        let mut launch = gate(now, phase);
        assert_eq!(launch.release(launch.id, 0, now), Outcome::Stale);
        assert!(!launch.may_enter_ready(now, Duration::MAX));
    }
    let mut launch = gate(now, Phase::Holding);
    assert_eq!(launch.release(AttemptId(6), 0, now), Outcome::Stale);
    assert_eq!(launch.release(launch.id, MAX_DELAY_MS + 1, now), Outcome::Stale);
    assert!(!launch.may_enter_ready(now, Duration::MAX));
    assert_eq!(launch.release(launch.id, 0, now), Outcome::Released);
    assert_eq!(launch.release(launch.id, 100, now), Outcome::Stale);
    assert!(launch.may_enter_ready(now, Duration::ZERO));
}

#[test]
fn skin_countdown_is_subtracted_without_seeking() {
    let now = Instant::now();
    let mut launch = gate(now, Phase::Holding);
    let lead = Duration::from_millis(1200);
    assert_eq!(launch.release(launch.id, 4000, now), Outcome::Released);
    assert!(!launch.may_enter_ready(now + Duration::from_millis(2799), lead));
    assert!(launch.may_enter_ready(now + Duration::from_millis(2800), lead));
    assert!(launch.may_enter_ready(now + Duration::from_secs(5), lead));
    assert!(!launch.may_enter_ready(launch.deadline, lead));
    let mut launch = gate(now, Phase::Holding);
    assert_eq!(launch.release(launch.id, 100, now), Outcome::Released);
    assert!(launch.may_enter_ready(now, lead));
}

#[test]
fn lead_uses_the_clock_rate_only_for_non_animated_ready() {
    assert_eq!(countdown(2_000_000, false, 200), Duration::from_secs(1));
    assert_eq!(countdown(2_000_000, true, 200), Duration::from_secs(2));
    assert_eq!(countdown(1_500_000, false, 100), Duration::from_millis(1500));
    assert_eq!(countdown(-1, false, 100), Duration::ZERO);
}

#[test]
fn expiry_rejects_release_even_before_the_next_frame() {
    let now = Instant::now();
    let mut launch = gate(now, Phase::Holding);
    assert_eq!(launch.release(launch.id, 0, launch.deadline), Outcome::Stale);
    assert_eq!(launch.phase, Phase::Holding);
}
