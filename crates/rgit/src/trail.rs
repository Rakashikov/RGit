//! The places somebody has jumped from, to come back to them.

use rgit_core::ObjectId;

/// More steps nobody goes back.
const MOST: usize = 100;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    /// The graph, with everything as it was left.
    Git,
    /// What the service has built, with the log that was open.
    Runs,
    File {
        commit: ObjectId,
        path: String,
        /// The first line is 1.
        line: u32,
    },
}

#[derive(Debug, Default)]
pub struct Trail {
    back: Vec<Place>,
    ahead: Vec<Place>,
}

impl Trail {
    /// Somebody jumps from here to a new place.
    pub fn leave(&mut self, here: Place) {
        self.ahead.clear();
        if self.back.last() != Some(&here) {
            self.back.push(here);
        }
        if self.back.len() > MOST {
            self.back.remove(0);
        }
    }

    pub fn go_back(&mut self, here: Place) -> Option<Place> {
        let place = self.back.pop()?;
        self.ahead.push(here);
        Some(place)
    }

    pub fn go_ahead(&mut self, here: Place) -> Option<Place> {
        let place = self.ahead.pop()?;
        self.back.push(here);
        Some(place)
    }

    /// Whether there is a place behind and one ahead.
    pub fn ways(&self) -> (bool, bool) {
        (!self.back.is_empty(), !self.ahead.is_empty())
    }
}
