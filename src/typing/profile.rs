//! User-adjustable description of *how* AutoKey types.

use serde::{Deserialize, Serialize};

pub const MIN_WPM: f32 = 10.0;
pub const MAX_WPM: f32 = 250.0;
pub const MAX_TYPO_RATE: f32 = 0.12;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TypingProfile {
    /// Master switch. When off, AutoKey types at a constant speed with no mistakes or pauses.
    pub humanize: bool,
    /// Typing speed in words per minute (1 word = 5 keystrokes).
    pub wpm: f32,
    /// How irregular the time between keystrokes is (0 = metronome, 1 = very uneven).
    pub variation: f32,
    /// Share of letters that get a typo (0.02 = 2 %).
    pub typo_rate: f32,
    /// Notice and fix typos with Backspace (otherwise they stay in the text).
    pub correct_typos: bool,
    /// How often and how long the typist stops to think (0 = never, 1 = a lot).
    pub pauses: f32,
    /// Speed bursts and slow-downs, like a real typist's flow (0 = steady, 1 = lively).
    pub rhythm: f32,
}

impl Default for TypingProfile {
    fn default() -> Self {
        PRESETS[1].profile()
    }
}

impl TypingProfile {
    /// Keeps all values inside their valid ranges (e.g. after loading a hand-edited file).
    pub fn sanitize(&mut self) {
        fn fix(v: &mut f32, lo: f32, hi: f32, default: f32) {
            *v = if v.is_finite() { v.clamp(lo, hi) } else { default };
        }
        fix(&mut self.wpm, MIN_WPM, MAX_WPM, 60.0);
        fix(&mut self.variation, 0.0, 1.0, 0.45);
        fix(&mut self.typo_rate, 0.0, MAX_TYPO_RATE, 0.02);
        fix(&mut self.pauses, 0.0, 1.0, 0.5);
        fix(&mut self.rhythm, 0.0, 1.0, 0.5);
    }
}

pub struct Preset {
    pub name: &'static str,
    pub description: &'static str,
    humanize: bool,
    wpm: f32,
    variation: f32,
    typo_rate: f32,
    pauses: f32,
    rhythm: f32,
}

impl Preset {
    pub fn profile(&self) -> TypingProfile {
        TypingProfile {
            humanize: self.humanize,
            wpm: self.wpm,
            variation: self.variation,
            typo_rate: self.typo_rate,
            correct_typos: true,
            pauses: self.pauses,
            rhythm: self.rhythm,
        }
    }

    fn matches(&self, p: &TypingProfile) -> bool {
        let close = |a: f32, b: f32| (a - b).abs() < 0.005;
        if self.humanize != p.humanize || !close(self.wpm, p.wpm) {
            return false;
        }
        if !self.humanize {
            return true; // the other knobs are ignored without humanization
        }
        close(self.variation, p.variation)
            && close(self.typo_rate, p.typo_rate)
            && close(self.pauses, p.pauses)
            && close(self.rhythm, p.rhythm)
            && p.correct_typos
    }
}

pub const PRESETS: [Preset; 5] = [
    Preset {
        name: "Relaxed",
        description: "Unhurried typing with plenty of thinking pauses",
        humanize: true,
        wpm: 38.0,
        variation: 0.55,
        typo_rate: 0.015,
        pauses: 0.75,
        rhythm: 0.5,
    },
    Preset {
        name: "Natural",
        description: "An average person typing at a comfortable pace",
        humanize: true,
        wpm: 60.0,
        variation: 0.45,
        typo_rate: 0.02,
        pauses: 0.5,
        rhythm: 0.5,
    },
    Preset {
        name: "Fast",
        description: "A confident typist in a hurry",
        humanize: true,
        wpm: 90.0,
        variation: 0.38,
        typo_rate: 0.025,
        pauses: 0.35,
        rhythm: 0.6,
    },
    Preset {
        name: "Expert",
        description: "A trained touch typist: quick, steady and accurate",
        humanize: true,
        wpm: 125.0,
        variation: 0.25,
        typo_rate: 0.008,
        pauses: 0.25,
        rhythm: 0.35,
    },
    Preset {
        name: "Robotic",
        description: "Constant speed, no typos and no pauses",
        humanize: false,
        wpm: 150.0,
        variation: 0.0,
        typo_rate: 0.0,
        pauses: 0.0,
        rhythm: 0.0,
    },
];

/// Index of the preset that `profile` corresponds to, if any.
pub fn matching_preset(profile: &TypingProfile) -> Option<usize> {
    PRESETS.iter().position(|p| p.matches(profile))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_match_themselves() {
        for (i, preset) in PRESETS.iter().enumerate() {
            assert_eq!(matching_preset(&preset.profile()), Some(i), "{}", preset.name);
        }
    }

    #[test]
    fn sanitize_clamps_values() {
        let mut p = TypingProfile { wpm: 10_000.0, typo_rate: f32::NAN, ..Default::default() };
        p.sanitize();
        assert_eq!(p.wpm, MAX_WPM);
        assert_eq!(p.typo_rate, 0.02);
    }
}
