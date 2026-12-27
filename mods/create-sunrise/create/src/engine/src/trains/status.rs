//! What a train tells its owner (`TrainStatus`): of its track (it came to the end of the track,
//! derailed under stress, met another train, lost its track and found it again) and of its
//! schedule's navigation (no way to the station, no station of that name, found the way again,
//! paused for a driver). Create says a track message once (`track`) until the train runs on fine
//! again (`trackOK`), a navigation failure once (`navigation`) until navigation succeeds; a crash
//! and a pause are always said.

/// A message of `TrainStatus`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    /// `endOfTrack`.
    EndOfTrack,
    /// `highStress`: it derailed.
    CouplingStress,
    /// `failedMigration`: its track is gone and it stands derailed.
    TrackMissing,
    /// `successfulMigration`.
    BackOnTrack,
    /// `crash`.
    Collision,
    /// `failedNavigation`: stations match, none can be reached.
    NoPath,
    /// `failedNavigationNoTarget`: no station matches the filter.
    NoMatch(String),
    /// `successfulNavigation`: a way found after a failure.
    NavigationSuccess,
    /// `manualControls`: a player took the controls of a train running its schedule.
    PausedForManual,
    /// Kubache's: fuel is required and it ran out with none to take (TRAIN-LAVA; always said, its
    /// own repeat is held back where it is raised).
    OutOfFuel,
    /// Kubache's: assembled with fuel required and no fluid tank on any carriage (DIESEL-00
    /// decision 19: allowed, with a warning).
    NoFuelTank,
}

impl Status {
    /// The message's key (`train.status.` and this), its argument if any, and whether it is good
    /// news (Create's light green, else its light red).
    pub fn key(&self) -> (&'static str, Option<&str>, bool) {
        match self {
            Status::EndOfTrack => ("create.train.status.end_of_track", None, false),
            Status::CouplingStress => ("create.train.status.coupling_stress", None, false),
            Status::TrackMissing => ("create.train.status.track_missing", None, false),
            Status::BackOnTrack => ("create.train.status.back_on_track", None, true),
            Status::Collision => ("create.train.status.collision", None, false),
            Status::NoPath => ("create.train.status.no_path", None, false),
            Status::NoMatch(f) => ("create.train.status.no_match", Some(f), false),
            Status::NavigationSuccess => ("create.train.status.navigation_success", None, true),
            Status::PausedForManual => ("create.train.status.paused_for_manual", None, true),
            Status::OutOfFuel => ("create.train.status.out_of_fuel", None, false),
            Status::NoFuelTank => ("create.train.status.no_fuel_tank", None, false),
        }
    }
}

/// A train's `TrainStatus` flags: whether a track message (`track`) or a navigation failure
/// (`navigation`) was said and not yet taken back.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TrackStatus {
    said: bool,
    navigation: bool,
}

impl TrackStatus {
    /// Whether `s` is to be said now (`if (track) return; ... track = true`; `successfulMigration`
    /// only after a track message, which it takes back; the same with `navigation` for the
    /// navigation messages).
    pub fn say(&mut self, s: &Status) -> bool {
        match s {
            Status::Collision
            | Status::PausedForManual
            | Status::OutOfFuel
            | Status::NoFuelTank => true,
            Status::BackOnTrack => std::mem::take(&mut self.said),
            Status::EndOfTrack | Status::CouplingStress | Status::TrackMissing => {
                !std::mem::replace(&mut self.said, true)
            }
            Status::NoPath | Status::NoMatch(_) => !std::mem::replace(&mut self.navigation, true),
            Status::NavigationSuccess => std::mem::take(&mut self.navigation),
        }
    }

    /// `trackOK`: the train runs on fine; the next track message is said again.
    pub fn ok(&mut self) {
        self.said = false;
    }

    /// `newSchedule`: a new schedule forgets a navigation failure.
    pub fn new_schedule(&mut self) {
        self.navigation = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_track_message_is_said_once_until_the_train_runs_fine_again() {
        let mut t = TrackStatus::default();
        assert!(t.say(&Status::EndOfTrack));
        assert!(!t.say(&Status::EndOfTrack));
        assert!(
            !t.say(&Status::CouplingStress),
            "one track message at a time"
        );
        t.ok();
        assert!(t.say(&Status::CouplingStress));
    }

    #[test]
    fn back_on_track_is_said_only_after_the_track_was_missing_and_a_crash_always() {
        let mut t = TrackStatus::default();
        assert!(!t.say(&Status::BackOnTrack));
        assert!(t.say(&Status::TrackMissing));
        assert!(t.say(&Status::BackOnTrack));
        assert!(!t.say(&Status::BackOnTrack));
        assert!(t.say(&Status::Collision));
        assert!(t.say(&Status::Collision));
    }

    #[test]
    fn a_navigation_failure_is_said_once_until_navigation_succeeds() {
        let mut t = TrackStatus::default();
        assert!(
            !t.say(&Status::NavigationSuccess),
            "no success without a failure"
        );
        assert!(t.say(&Status::NoMatch("B*".into())));
        assert!(!t.say(&Status::NoPath), "one navigation failure at a time");
        assert!(t.say(&Status::EndOfTrack), "the track flag is apart");
        assert!(t.say(&Status::NavigationSuccess));
        assert!(!t.say(&Status::NavigationSuccess));
        assert!(t.say(&Status::NoPath));
        t.new_schedule();
        assert!(!t.say(&Status::NavigationSuccess));
        assert!(t.say(&Status::PausedForManual));
        assert!(t.say(&Status::PausedForManual));
    }
}
