//! Water-intake reminder: countdown fires, a glass advances the day, and the
//! day rolls over (with its persisted count discarded) when it passes.
use super::*;

#[test]
fn fires_at_zero_then_rearms() {
    let mut w = Water::new();
    let t0 = std::time::Instant::now();
    w.set_interval(2.0);
    w.start(t0);
    assert!(!w.tick(t0 + std::time::Duration::from_millis(1900)));
    // Hits zero: one firing, and the timer re-arms for the next interval.
    assert!(w.tick(t0 + std::time::Duration::from_secs(2)));
    assert_eq!(w.state().remaining, w.state().interval_secs);
    // The same instant does not fire twice.
    assert!(!w.tick(t0 + std::time::Duration::from_secs(2)));
    assert!(w.tick(t0 + std::time::Duration::from_secs(4)));
}

#[test]
fn does_not_fire_while_stopped() {
    let mut w = Water::new();
    let t0 = std::time::Instant::now();
    w.set_interval(1.0);
    // Never started (or stopped): the countdown still displays, but no
    // reminder can fire.
    assert!(!w.tick(t0 + std::time::Duration::from_secs(3)));
    w.start(t0);
    w.stop(t0);
    assert!(!w.tick(t0 + std::time::Duration::from_secs(3)));
}

#[test]
fn a_glass_adds_one_and_persists() {
    let mut w = Water::new();
    let t0 = std::time::Instant::now();
    w.apply(&WaterCmd::Drink, t0);
    assert_eq!(w.state().glasses, 1);
    assert_eq!(w.state().log.len(), 1);
    assert_eq!(count().unwrap(), 1);
    // Undo must not go below zero, and drops the glass from the hourly log.
    w.apply(&WaterCmd::Undo, t0);
    assert!(w.state().log.is_empty());
    w.apply(&WaterCmd::Undo, t0);
    assert_eq!(w.state().glasses, 0);
    assert_eq!(count().unwrap(), 0);
}

#[test]
fn day_rollover_resets_count() {
    let mut w = Water::new();
    let t0 = std::time::Instant::now();
    w.apply(&WaterCmd::Drink, t0);
    // The state's day token is yesterday: the next tick adopts today's date
    // and the stale count is not carried over.
    w.state.day = yesterday();
    w.tick(t0 + std::time::Duration::from_secs(1));
    assert_eq!(w.state.day, today());
    assert_eq!(w.state().glasses, 0);
    assert_eq!(count().unwrap(), 0);
}

#[test]
fn measured_intake_undo_and_settings() {
    let mut w = Water::new();
    let t0 = std::time::Instant::now();
    w.apply(&WaterCmd::Drink, t0);
    w.apply(&WaterCmd::Drink, t0);
    assert_eq!((w.state().ml, w.state().glasses), (500, 2));
    w.apply(&WaterCmd::SetBottle(50), t0);
    assert_eq!(w.state().bottle_ml, 300);
    w.apply(&WaterCmd::Drink, t0);
    assert_eq!(w.state().ml, 800);
    w.apply(&WaterCmd::Undo, t0);
    assert_eq!(w.state().ml, 500);
    w.apply(&WaterCmd::SetGoal(250), t0);
    assert_eq!(w.state().goal_ml, 2250);
    w.apply(&WaterCmd::SetInterval(-5), t0);
    assert_eq!(w.state().interval_secs, 55.0 * 60.0);
}
