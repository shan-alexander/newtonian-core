//! Hysteretic scores and per-entity latch state.
//!
//! rustbrain: [[docs/concepts/hysteretic-score]]
//! rustbrain: [[docs/adr/0019-gated-hysteretic-scores-are-not-harel-history]]
//! rustbrain: [[docs/concepts/enablement-dag]]

use crate::kernel::key::{Key, Pulse, ScoreId, SCORE_WIDTH};

/// Authored score: identity, own clock, sticky, enablement.
///
/// New *kinds* are new specs (Rust). Numbers (period, sticky) are data.
/// Enablement is score-on-score: `enable_mask` must be a subset of **earlier**
/// specs (strictly increasing [`ScoreId`]). Parent off → this score is forced
/// off this pulse (sticky discarded).
///
/// [`ScoreSpec::max_age`] caps total in-play own-ticks; an expired score stays off
/// until raw falls. [`ScoreSpec::disarm_mask`]:
/// any of those **already in-play** score bits force this score off.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScoreSpec {
    /// Bit this score occupies. Must be `< SCORE_WIDTH`.
    pub id: ScoreId,
    /// Own-clock divisor. `0` is treated as `1` (every pulse is an own tick).
    /// A 1 m sticky on a 5 s pulse uses `period` in host units, not Harel history.
    pub period: u64,
    /// Own-clock ticks the bit stays in-play after raw becomes false.
    /// `0` means combinatorial (raw false → off this pulse).
    ///
    /// Counted in whole own ticks from the last pulse with raw true, whether or
    /// not the host pulses on every tick.
    pub sticky: u16,
    /// Max own-ticks in-play (rising pulse counts as 1). `0` = no cap.
    ///
    /// Past the cap the score is off and sticky is dropped. If raw is still true it
    /// stays off: the cap re-arms when raw falls, or when enablement or a disarm
    /// forces the score off.
    ///
    /// Every value is a real cap, including `u16::MAX` (65535 own ticks). The
    /// in-play age is counted past `u16::MAX` internally, so a score capped at
    /// `u16::MAX` expires on its 65536th in-play own tick.
    pub max_age: u16,
    /// Parent bits that must already be in-play. [`Key::EMPTY`] = always enabled.
    pub enable_mask: Key,
    /// If any of these score bits are already in-play this pulse, force off.
    /// Same DAG as enablement: bits must have a lower [`ScoreId`].
    pub disarm_mask: Key,
}

impl ScoreSpec {
    /// Combinatorial score, period 1, no parent.
    pub const fn new(id: ScoreId) -> Self {
        Self {
            id,
            period: 1,
            sticky: 0,
            max_age: 0,
            enable_mask: Key::EMPTY,
            disarm_mask: Key::EMPTY,
        }
    }

    /// Own-clock divisor.
    pub const fn with_period(mut self, period: u64) -> Self {
        self.period = period;
        self
    }

    /// Extra own-ticks of hold after raw falls.
    ///
    /// ```
    /// use newtonian_core::{eval_scores, EntityState, Key, Pulse, ScoreId, ScoreSpec};
    ///
    /// let hot = ScoreId::new(0);
    /// let specs = [ScoreSpec::new(hot).with_period(10).with_sticky(1)];
    /// let mut state = EntityState::new();
    /// let mut on = |raw, tick| eval_scores(&specs, &mut state, raw, Pulse::new(tick)).has(hot);
    ///
    /// assert!(on(Key::bit(hot), 9)); // own tick 0
    /// assert!(on(Key::EMPTY, 10)); // own tick 1: held
    /// assert!(on(Key::EMPTY, 19)); // still own tick 1
    /// assert!(!on(Key::EMPTY, 20)); // own tick 2: off
    /// ```
    pub const fn with_sticky(mut self, sticky: u16) -> Self {
        self.sticky = sticky;
        self
    }

    /// Cap in-play own-ticks (including the rising pulse). `0` = no cap.
    ///
    /// ```
    /// use newtonian_core::{eval_scores, EntityState, Key, Pulse, ScoreId, ScoreSpec};
    ///
    /// let hot = ScoreId::new(0);
    /// let specs = [ScoreSpec::new(hot).with_max_age(2)];
    /// let mut state = EntityState::new();
    /// let mut on = |raw, tick| eval_scores(&specs, &mut state, raw, Pulse::new(tick)).has(hot);
    ///
    /// assert!(on(Key::bit(hot), 0));
    /// assert!(on(Key::bit(hot), 1));
    /// assert!(!on(Key::bit(hot), 2)); // cap passed
    /// assert!(!on(Key::bit(hot), 3)); // raw is still true: stays off
    /// assert!(!on(Key::EMPTY, 4)); // raw falls: the cap re-arms
    /// assert!(on(Key::bit(hot), 5));
    /// ```
    pub const fn with_max_age(mut self, max_age: u16) -> Self {
        self.max_age = max_age;
        self
    }

    /// Force off when `peer` is already in-play this pulse.
    pub const fn disarmed_by(mut self, peer: ScoreId) -> Self {
        self.disarm_mask = Key::bit(peer);
        self
    }

    /// Force off when any bit of `mask` is already in-play this pulse.
    pub const fn with_disarm_mask(mut self, mask: Key) -> Self {
        self.disarm_mask = mask;
        self
    }

    /// Enabled only when `parent` is already in-play this pulse.
    pub const fn enabled_by(mut self, parent: ScoreId) -> Self {
        self.enable_mask = Key::bit(parent);
        self
    }

    /// Enabled only when every bit of `mask` is already in-play.
    pub const fn enabled_by_mask(mut self, mask: Key) -> Self {
        self.enable_mask = mask;
        self
    }
}

/// Per-entity score latches. Not a chart snapshot.
///
/// Persist this beside beliefs if you want replay-identical sticky. Do not
/// stuff it into Newton history.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EntityState {
    in_play: Key,
    last_key: Key,
    had_hit: bool,
    /// `0` = no hold. Otherwise own ticks of hold left, plus one, so that the last
    /// held own tick runs to its end.
    sticky_left: [u16; SCORE_WIDTH as usize],
    /// Scores whose remaining hold is `u16::MAX + 1` (65536), which does not fit
    /// in `sticky_left`. Only `sticky == u16::MAX` sets a bit here; any positive
    /// own-tick step brings the remaining hold back into `u16`.
    sticky_at_max: u64,
    live_ticks: [u16; SCORE_WIDTH as usize],
    /// Scores whose in-play age went past `u16::MAX` and so no longer fits in
    /// `live_ticks`. Only `max_age == u16::MAX` needs it: every smaller cap is
    /// already passed once `live_ticks` saturates.
    age_past_u16: Key,
    last_period: [u64; SCORE_WIDTH as usize],
}

impl Default for EntityState {
    fn default() -> Self {
        Self::new()
    }
}

impl EntityState {
    /// Cold entity: empty pool, never hit a sleeve.
    pub const fn new() -> Self {
        Self {
            in_play: Key::EMPTY,
            last_key: Key::EMPTY,
            had_hit: false,
            sticky_left: [0; SCORE_WIDTH as usize],
            sticky_at_max: 0,
            live_ticks: [0; SCORE_WIDTH as usize],
            age_past_u16: Key::EMPTY,
            last_period: [0; SCORE_WIDTH as usize],
        }
    }

    /// In-play **score** bits after the last eval (no extra / Newton bits).
    #[inline]
    pub const fn in_play(&self) -> Key {
        self.in_play
    }

    /// Composed key (scores ∪ extra) from the last [`step_entity`](crate::step_entity).
    #[inline]
    pub const fn last_key(&self) -> Key {
        self.last_key
    }

    /// Whether the last lookup hit a ROM row.
    #[inline]
    pub const fn had_hit(&self) -> bool {
        self.had_hit
    }

    pub(crate) fn record_step(&mut self, in_play: Key, key: Key, hit: bool) {
        self.in_play = in_play;
        self.last_key = key;
        self.had_hit = hit;
    }
}

/// Specs are a DAG in list order: strictly increasing ids, enable bits already seen.
pub fn specs_valid(specs: &[ScoreSpec]) -> bool {
    let mut seen = Key::EMPTY;
    let mut prev: Option<ScoreId> = None;
    for spec in specs {
        if spec.id.bit() >= SCORE_WIDTH {
            return false;
        }
        if let Some(p) = prev {
            if spec.id <= p {
                return false;
            }
        }
        prev = Some(spec.id);
        if !seen.contains(spec.enable_mask) {
            return false;
        }
        if !seen.contains(spec.disarm_mask) {
            return false;
        }
        seen.set(spec.id);
    }
    true
}

/// Rebuild the in-play score pool for one entity.
///
/// `raw` is the host classifier this pulse (beliefs, not the ROM). Extra /
/// Newton bits are **not** applied here.
pub fn eval_scores(specs: &[ScoreSpec], state: &mut EntityState, raw: Key, pulse: Pulse) -> Key {
    debug_assert!(
        specs_valid(specs),
        "ScoreSpec slice must be a DAG: increasing ScoreId, enable_mask ⊆ earlier ids"
    );

    let mut in_play = Key::EMPTY;
    for spec in specs {
        let i = spec.id.index();
        let period = spec.period.max(1);
        let own = pulse.tick / period;
        let delta = own.saturating_sub(state.last_period[i]);
        state.last_period[i] = own;

        let sticky_bit = 1u64 << i;
        let enabled = spec.enable_mask.is_empty() || in_play.contains(spec.enable_mask);
        if !enabled {
            state.sticky_left[i] = 0;
            state.sticky_at_max &= !sticky_bit;
            state.live_ticks[i] = 0;
            state.age_past_u16 = state.age_past_u16.difference(Key::bit(spec.id));
            continue;
        }

        if !spec.disarm_mask.is_empty() && in_play.intersects(spec.disarm_mask) {
            state.sticky_left[i] = 0;
            state.sticky_at_max &= !sticky_bit;
            state.live_ticks[i] = 0;
            state.age_past_u16 = state.age_past_u16.difference(Key::bit(spec.id));
            continue;
        }

        // `live_ticks` saturates at `u16::MAX`, so an age past it is kept in
        // `age_past_u16`. The flag is sticky until the age resets to 0.
        let mut bumped_past_u16 = false;
        let bump = |live: u16, past: &mut bool| -> u16 {
            if live == 0 {
                1
            } else if delta > 0 {
                let step = core::cmp::min(delta, u64::from(u16::MAX)) as u16;
                *past = u32::from(live) + u32::from(step) > u32::from(u16::MAX);
                live.saturating_add(step)
            } else {
                live
            }
        };
        let clear_age = |state: &mut EntityState| {
            state.live_ticks[i] = 0;
            state.age_past_u16 = state.age_past_u16.difference(Key::bit(spec.id));
        };

        let sticky_remaining = if (state.sticky_at_max & sticky_bit) != 0 {
            u64::from(u16::MAX) + 1
        } else {
            u64::from(state.sticky_left[i])
        };

        let mut on = false;
        if raw.has(spec.id) {
            state.live_ticks[i] = bump(state.live_ticks[i], &mut bumped_past_u16);
            match spec.sticky {
                0 => {
                    state.sticky_left[i] = 0;
                    state.sticky_at_max &= !sticky_bit;
                }
                u16::MAX => {
                    state.sticky_left[i] = u16::MAX;
                    state.sticky_at_max |= sticky_bit;
                }
                n => {
                    state.sticky_left[i] = n + 1;
                    state.sticky_at_max &= !sticky_bit;
                }
            }
            on = true;
        } else if sticky_remaining > delta {
            state.live_ticks[i] = bump(state.live_ticks[i], &mut bumped_past_u16);
            let next = sticky_remaining - delta;
            if next > u64::from(u16::MAX) {
                state.sticky_left[i] = u16::MAX;
                state.sticky_at_max |= sticky_bit;
            } else {
                state.sticky_left[i] = next as u16;
                state.sticky_at_max &= !sticky_bit;
            }
            on = true;
        } else {
            state.sticky_left[i] = 0;
            state.sticky_at_max &= !sticky_bit;
            clear_age(state);
        }
        if bumped_past_u16 {
            state.age_past_u16.set(spec.id);
        }

        if on {
            let past_u16_cap = spec.max_age == u16::MAX && state.age_past_u16.has(spec.id);
            if spec.max_age > 0 && (state.live_ticks[i] > spec.max_age || past_u16_cap) {
                state.sticky_left[i] = 0;
                state.sticky_at_max &= !sticky_bit;
                // While raw holds, keep the expired age: a reset would read as a
                // fresh rise next pulse and put the score straight back in play.
                if !raw.has(spec.id) {
                    clear_age(state);
                }
            } else {
                in_play.set(spec.id);
            }
        }
    }
    in_play
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: ScoreId = ScoreId::new(0);
    const B: ScoreId = ScoreId::new(1);

    #[test]
    fn parent_off_forces_child_off_and_drops_sticky() {
        let specs = [
            ScoreSpec::new(A),
            ScoreSpec::new(B).enabled_by(A).with_sticky(4),
        ];
        let mut state = EntityState::new();
        let both = Key::from_ids([A, B]);
        let in_play = eval_scores(&specs, &mut state, both, Pulse::new(0));
        assert_eq!(in_play, both);

        let only_b = Key::bit(B);
        let in_play = eval_scores(&specs, &mut state, only_b, Pulse::new(1));
        assert!(in_play.is_empty(), "A off → B forced off, sticky discarded");
    }

    #[test]
    fn specs_reject_parent_after_child() {
        let bad = [ScoreSpec::new(B).enabled_by(A), ScoreSpec::new(A)];
        assert!(!specs_valid(&bad));
    }

    #[test]
    fn max_age_caps_in_play_own_ticks() {
        let specs = [ScoreSpec::new(A).with_max_age(2)];
        let mut state = EntityState::new();
        let raw = Key::bit(A);
        assert_eq!(eval_scores(&specs, &mut state, raw, Pulse::new(0)), raw);
        assert_eq!(eval_scores(&specs, &mut state, raw, Pulse::new(1)), raw);
        assert!(
            eval_scores(&specs, &mut state, raw, Pulse::new(2)).is_empty(),
            "live_ticks 3 > max_age 2"
        );
    }

    #[test]
    fn max_age_u16_max_expires_after_u16_max_own_ticks() {
        let specs = [ScoreSpec::new(A).with_max_age(u16::MAX)];
        let mut state = EntityState::new();
        let raw = Key::bit(A);
        // Own ticks 1..=65535 are pulses 0..=65534: all within the cap.
        for tick in 0..u64::from(u16::MAX) {
            assert_eq!(
                eval_scores(&specs, &mut state, raw, Pulse::new(tick)),
                raw,
                "tick {tick} is within the cap"
            );
        }
        // Own tick 65536 is past the cap.
        assert!(
            eval_scores(&specs, &mut state, raw, Pulse::new(u64::from(u16::MAX))).is_empty(),
            "live age 65536 > max_age 65535"
        );
        for tick in 65536..65600 {
            assert!(
                eval_scores(&specs, &mut state, raw, Pulse::new(tick)).is_empty(),
                "tick {tick}: raw never fell"
            );
        }
        // Raw falls: the cap re-arms.
        assert!(eval_scores(&specs, &mut state, Key::EMPTY, Pulse::new(65600)).is_empty());
        assert_eq!(eval_scores(&specs, &mut state, raw, Pulse::new(65601)), raw);
    }

    #[test]
    fn max_age_u16_max_stays_expired_between_own_ticks_and_rearms() {
        // period 4: four pulses per own tick, so most pulses have delta 0.
        let specs = [ScoreSpec::new(A).with_period(4).with_max_age(u16::MAX)];
        let mut state = EntityState::new();
        let raw = Key::bit(A);
        let last_in_cap = 4 * (u64::from(u16::MAX) - 1) + 3; // own tick 65535
        for tick in 0..=last_in_cap {
            assert_eq!(
                eval_scores(&specs, &mut state, raw, Pulse::new(tick)),
                raw,
                "tick {tick} is within the cap"
            );
        }
        // Own tick 65536 and the pulses inside it: past the cap, raw still true.
        for tick in last_in_cap + 1..last_in_cap + 40 {
            assert!(
                eval_scores(&specs, &mut state, raw, Pulse::new(tick)).is_empty(),
                "tick {tick}: raw never fell"
            );
        }
        // Enablement drop re-arms, as for any other cap.
        let gated = [
            ScoreSpec::new(A),
            ScoreSpec::new(B)
                .enabled_by(A)
                .with_period(4)
                .with_max_age(u16::MAX),
        ];
        let mut state = EntityState::new();
        let both = Key::from_ids([A, B]);
        for tick in 0..=last_in_cap + 40 {
            let _ = eval_scores(&gated, &mut state, both, Pulse::new(tick));
        }
        assert!(!eval_scores(&gated, &mut state, both, Pulse::new(last_in_cap + 41)).has(B));
        let t = last_in_cap + 42;
        assert!(eval_scores(&gated, &mut state, Key::bit(B), Pulse::new(t)).is_empty());
        assert!(eval_scores(&gated, &mut state, both, Pulse::new(t + 1)).has(B));
    }

    #[test]
    fn max_age_u16_max_expires_on_a_long_gap_and_u16_max_minus_one_is_unchanged() {
        let raw = Key::bit(A);
        // One pulse jumps far past the cap.
        let specs = [ScoreSpec::new(A).with_max_age(u16::MAX)];
        let mut state = EntityState::new();
        assert_eq!(eval_scores(&specs, &mut state, raw, Pulse::new(0)), raw);
        assert!(eval_scores(&specs, &mut state, raw, Pulse::new(1_000_000)).is_empty());
        assert!(eval_scores(&specs, &mut state, raw, Pulse::new(1_000_001)).is_empty());

        // max_age 65534: on through own tick 65534, off from own tick 65535.
        let specs = [ScoreSpec::new(A).with_max_age(u16::MAX - 1)];
        let mut state = EntityState::new();
        for tick in 0..u64::from(u16::MAX) - 1 {
            assert_eq!(eval_scores(&specs, &mut state, raw, Pulse::new(tick)), raw);
        }
        assert!(
            eval_scores(&specs, &mut state, raw, Pulse::new(u64::from(u16::MAX) - 1)).is_empty()
        );
    }

    #[test]
    fn expired_score_stays_off_until_raw_falls() {
        // The own clock is slower than the pulse: ticks 0..20 are own ticks 0 and 1.
        let specs = [ScoreSpec::new(A)
            .with_period(10)
            .with_max_age(2)
            .with_sticky(3)];
        let mut state = EntityState::new();
        let raw = Key::bit(A);
        for tick in 0..20 {
            let in_play = eval_scores(&specs, &mut state, raw, Pulse::new(tick));
            assert_eq!(in_play, raw, "tick {tick} is within the cap");
        }
        for tick in 20..100 {
            let in_play = eval_scores(&specs, &mut state, raw, Pulse::new(tick));
            assert!(in_play.is_empty(), "tick {tick}: raw never fell");
        }

        // Raw falls: no sticky is left to hold the score, and the cap re-arms.
        assert!(eval_scores(&specs, &mut state, Key::EMPTY, Pulse::new(100)).is_empty());
        assert_eq!(eval_scores(&specs, &mut state, raw, Pulse::new(101)), raw);
    }

    #[test]
    fn score_that_expires_on_sticky_restarts_on_the_next_raw() {
        let specs = [ScoreSpec::new(A).with_max_age(2).with_sticky(8)];
        let mut state = EntityState::new();
        let raw = Key::bit(A);
        assert_eq!(eval_scores(&specs, &mut state, raw, Pulse::new(0)), raw);
        assert_eq!(
            eval_scores(&specs, &mut state, Key::EMPTY, Pulse::new(1)),
            raw
        );
        assert!(eval_scores(&specs, &mut state, Key::EMPTY, Pulse::new(2)).is_empty());
        assert_eq!(eval_scores(&specs, &mut state, raw, Pulse::new(3)), raw);
    }

    #[test]
    fn disarm_mask_forces_off_when_peer_in_play() {
        let specs = [
            ScoreSpec::new(A),
            ScoreSpec::new(B).disarmed_by(A).with_sticky(8),
        ];
        let mut state = EntityState::new();
        let only_b = Key::bit(B);
        assert_eq!(
            eval_scores(&specs, &mut state, only_b, Pulse::new(0)),
            only_b
        );
        let both = Key::from_ids([A, B]);
        let in_play = eval_scores(&specs, &mut state, both, Pulse::new(1));
        assert_eq!(in_play, Key::bit(A), "A in-play disarms B even with sticky");
    }

    /// Raw holds through tick `last`, then falls; is the score in play at `tick`?
    fn held(spec: ScoreSpec, last: u64, pulses: impl Iterator<Item = u64>, tick: u64) -> bool {
        let mut state = EntityState::new();
        let raw = Key::bit(spec.id);
        let _ = eval_scores(&[spec], &mut state, raw, Pulse::new(last));
        for t in pulses {
            let _ = eval_scores(&[spec], &mut state, Key::EMPTY, Pulse::new(t));
        }
        eval_scores(&[spec], &mut state, Key::EMPTY, Pulse::new(tick)).has(spec.id)
    }

    #[test]
    fn sticky_lasts_whole_own_ticks() {
        let spec = ScoreSpec::new(A).with_period(10).with_sticky(1);
        for last in 0..10 {
            for tick in last + 1..20 {
                assert!(
                    held(spec, last, last + 1..tick, tick),
                    "raw last held at {last}: tick {tick} is within one own tick"
                );
            }
            assert!(
                !held(spec, last, last + 1..20, 20),
                "raw last held at {last}"
            );
        }
    }

    #[test]
    fn sticky_does_not_depend_on_how_often_the_host_pulses() {
        for (period, sticky) in [(1, 0), (1, 1), (1, 3), (4, 0), (4, 1), (4, 2)] {
            let spec = ScoreSpec::new(A).with_period(period).with_sticky(sticky);
            for last in 0..period {
                for tick in last + 1..period * 5 {
                    assert_eq!(
                        held(spec, last, core::iter::empty(), tick),
                        held(spec, last, last + 1..tick, tick),
                        "period {period}, sticky {sticky}, raw last held at {last}, tick {tick}"
                    );
                }
            }
        }
    }

    #[test]
    fn sticky_u16_max_holds_for_full_65535_own_ticks() {
        let spec = ScoreSpec::new(A).with_sticky(u16::MAX);
        let max = u64::from(u16::MAX);

        // Single jump: still held at own tick 65535, off at 65536.
        assert!(held(spec, 0, core::iter::empty(), max));
        assert!(!held(spec, 0, core::iter::empty(), max + 1));

        // Same-tick pulse (delta == 0) keeps the full 65535-tick hold intact.
        assert!(held(spec, 0, core::iter::once(0), max));
        assert!(!held(spec, 0, core::iter::once(0), max + 1));

        // Two-step jump (delta == 1, then delta == 65534) matches single jump.
        assert!(held(spec, 0, core::iter::once(1), max));
        assert!(!held(spec, 0, core::iter::once(1), max + 1));
    }

    #[test]
    fn sticky_u16_max_clears_on_disarm_and_disable() {
        let parent = ScoreId::new(0);
        let child = ScoreId::new(1);
        let specs = [
            ScoreSpec::new(parent),
            ScoreSpec::new(child)
                .enabled_by(parent)
                .with_sticky(u16::MAX),
        ];
        let mut state = EntityState::new();
        let both = Key::from_ids([parent, child]);
        assert_eq!(eval_scores(&specs, &mut state, both, Pulse::new(0)), both);
        // Dropping parent forces child off and clears its max sticky hold.
        assert!(eval_scores(&specs, &mut state, Key::EMPTY, Pulse::new(1)).is_empty());
        // Re-enabling parent without child raw must not resurrect child's sticky.
        assert_eq!(
            eval_scores(&specs, &mut state, Key::bit(parent), Pulse::new(2)),
            Key::bit(parent)
        );
    }
}
