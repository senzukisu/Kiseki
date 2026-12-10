//! SOCD resolution for a single pair of opposing keys.
//!
//! This module knows nothing about Windows. It receives "physical key went
//! down / up" events and answers two questions:
//!
//! * should the original event reach the game (`Verdict`)?
//! * which synthetic events do we need to send to keep the game consistent?
//!
//! Keeping it pure makes it easy to test, and the tests at the bottom of the
//! file are the best description of how the snap tap behaves.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum SocdMode {
    /// The key pressed last wins, the older one is released for the game.
    #[default]
    LastWins,
    /// Holding both keys cancels them out (nothing is sent to the game).
    Neutral,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Pass,
    Block,
}

/// A synthetic key event the caller has to inject.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Synth {
    pub side: usize,
    pub down: bool,
}

/// What the game currently sees for one side of the pair.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SideState {
    /// The key is physically held.
    pub held: bool,
    /// The key is held, but we told the game it was released.
    pub muted: bool,
    /// We re-pressed this key ourselves after the opposite one was let go.
    pub restored: bool,
}

impl SideState {
    /// Is the key "down" from the game's point of view?
    pub fn sent(&self) -> bool {
        self.held && !self.muted
    }
}

#[derive(Debug, Clone, Default)]
pub struct PairState {
    pub sides: [SideState; 2],
}

impl PairState {
    /// Handle a physical event.
    ///
    /// `can_block` is false when we only observe input (raw input mode) and the
    /// original event will reach the game no matter what we answer. In that
    /// case neutral mode falls back to "last wins", because cancelling the new
    /// key would require swallowing it.
    pub fn on_event(
        &mut self,
        side: usize,
        down: bool,
        mode: SocdMode,
        can_block: bool,
        out: &mut Vec<Synth>,
    ) -> Verdict {
        debug_assert!(side < 2);
        let other = 1 - side;
        let mode = if can_block { mode } else { SocdMode::LastWins };

        if down {
            let me = self.sides[side];
            if me.held {
                // Auto-repeat. Keep it away from the game while the key is muted,
                // otherwise the game would see the old direction come back.
                return if me.muted {
                    Verdict::Block
                } else {
                    Verdict::Pass
                };
            }

            self.sides[side] = SideState {
                held: true,
                muted: false,
                restored: false,
            };

            let opp = self.sides[other];
            if opp.held && !opp.muted {
                out.push(Synth {
                    side: other,
                    down: false,
                });
                self.sides[other].muted = true;
                self.sides[other].restored = false;
            }

            if mode == SocdMode::Neutral && opp.held {
                self.sides[side].muted = true;
                return Verdict::Block;
            }
            return Verdict::Pass;
        }

        // Key up.
        let me = self.sides[side];
        if !me.held {
            // We never saw it go down (hook was installed mid-press, etc).
            return Verdict::Pass;
        }
        self.sides[side] = SideState::default();

        let verdict = if me.muted {
            // The game already thinks this key is up.
            Verdict::Block
        } else {
            if me.restored && !can_block {
                // In observe-only mode the real "up" may arrive after another
                // hook delayed it. An extra synthetic release is harmless and
                // makes sure the key we pressed ourselves never gets stuck.
                out.push(Synth { side, down: false });
            }
            Verdict::Pass
        };

        let opp = self.sides[other];
        if opp.held && opp.muted {
            out.push(Synth {
                side: other,
                down: true,
            });
            self.sides[other].muted = false;
            self.sides[other].restored = true;
        }

        verdict
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: usize = 0;
    const D: usize = 1;

    fn ev(p: &mut PairState, side: usize, down: bool, mode: SocdMode) -> (Verdict, Vec<Synth>) {
        let mut out = Vec::new();
        let v = p.on_event(side, down, mode, true, &mut out);
        (v, out)
    }

    fn up(side: usize) -> Synth {
        Synth { side, down: false }
    }

    fn down(side: usize) -> Synth {
        Synth { side, down: true }
    }

    #[test]
    fn single_key_passes_through() {
        let mut p = PairState::default();
        assert_eq!(
            ev(&mut p, A, true, SocdMode::LastWins),
            (Verdict::Pass, vec![])
        );
        assert_eq!(
            ev(&mut p, A, false, SocdMode::LastWins),
            (Verdict::Pass, vec![])
        );
    }

    #[test]
    fn last_pressed_wins_and_old_key_comes_back() {
        let mut p = PairState::default();
        ev(&mut p, A, true, SocdMode::LastWins);

        // D pressed while A is held: A gets released for the game.
        assert_eq!(
            ev(&mut p, D, true, SocdMode::LastWins),
            (Verdict::Pass, vec![up(A)])
        );
        assert!(!p.sides[A].sent());
        assert!(p.sides[D].sent());

        // Let go of D: A is pressed again because it's still physically held.
        assert_eq!(
            ev(&mut p, D, false, SocdMode::LastWins),
            (Verdict::Pass, vec![down(A)])
        );
        assert!(p.sides[A].sent());

        assert_eq!(
            ev(&mut p, A, false, SocdMode::LastWins),
            (Verdict::Pass, vec![])
        );
    }

    #[test]
    fn releasing_the_muted_key_is_swallowed() {
        let mut p = PairState::default();
        ev(&mut p, A, true, SocdMode::LastWins);
        ev(&mut p, D, true, SocdMode::LastWins);
        // A was already released for the game, don't send a second "up".
        assert_eq!(
            ev(&mut p, A, false, SocdMode::LastWins),
            (Verdict::Block, vec![])
        );
        assert_eq!(
            ev(&mut p, D, false, SocdMode::LastWins),
            (Verdict::Pass, vec![])
        );
    }

    #[test]
    fn autorepeat_of_muted_key_is_blocked() {
        let mut p = PairState::default();
        ev(&mut p, A, true, SocdMode::LastWins);
        ev(&mut p, D, true, SocdMode::LastWins);
        assert_eq!(
            ev(&mut p, A, true, SocdMode::LastWins),
            (Verdict::Block, vec![])
        );
        assert_eq!(
            ev(&mut p, D, true, SocdMode::LastWins),
            (Verdict::Pass, vec![])
        );
    }

    #[test]
    fn fast_strafe_back_and_forth() {
        let mut p = PairState::default();
        ev(&mut p, A, true, SocdMode::LastWins);
        ev(&mut p, D, true, SocdMode::LastWins);
        ev(&mut p, A, false, SocdMode::LastWins);
        // Press A again while D is held: D is released this time.
        assert_eq!(
            ev(&mut p, A, true, SocdMode::LastWins),
            (Verdict::Pass, vec![up(D)])
        );
        assert_eq!(
            ev(&mut p, A, false, SocdMode::LastWins),
            (Verdict::Pass, vec![down(D)])
        );
        assert_eq!(
            ev(&mut p, D, false, SocdMode::LastWins),
            (Verdict::Pass, vec![])
        );
        assert_eq!(p.sides, [SideState::default(); 2]);
    }

    #[test]
    fn neutral_cancels_both() {
        let mut p = PairState::default();
        ev(&mut p, A, true, SocdMode::Neutral);
        assert_eq!(
            ev(&mut p, D, true, SocdMode::Neutral),
            (Verdict::Block, vec![up(A)])
        );
        assert!(!p.sides[A].sent() && !p.sides[D].sent());

        // Releasing D gives A back.
        assert_eq!(
            ev(&mut p, D, false, SocdMode::Neutral),
            (Verdict::Block, vec![down(A)])
        );
        assert!(p.sides[A].sent());
    }

    #[test]
    fn observe_only_mode_never_needs_blocking() {
        let mut p = PairState::default();
        let mut out = Vec::new();
        p.on_event(A, true, SocdMode::Neutral, false, &mut out);
        p.on_event(D, true, SocdMode::Neutral, false, &mut out);
        // Neutral is downgraded to last-wins when we can't block.
        assert_eq!(out, vec![up(A)]);
        out.clear();

        p.on_event(D, false, SocdMode::Neutral, false, &mut out);
        assert_eq!(out, vec![down(A)]);
        out.clear();

        // A was restored by us, so its physical release gets a safety "up".
        p.on_event(A, false, SocdMode::Neutral, false, &mut out);
        assert_eq!(out, vec![up(A)]);
    }

    #[test]
    fn unknown_release_is_ignored() {
        let mut p = PairState::default();
        assert_eq!(
            ev(&mut p, D, false, SocdMode::LastWins),
            (Verdict::Pass, vec![])
        );
    }
}
