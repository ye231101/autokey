//! Turns text into a timed sequence of keystrokes that looks like a person typed it.
//!
//! The model combines several well-known properties of human typing:
//!
//! * **Speed & spacing** – the average interval between keystrokes matches the
//!   requested words-per-minute, but every interval is log-normally jittered and
//!   depends on the keys involved (same finger is slow, alternating hands and
//!   practised letter pairs are fast, Shift and the number row cost extra).
//! * **Rhythm** – the overall pace drifts slowly (an Ornstein–Uhlenbeck process),
//!   some words come out in fluent bursts, and the first keystrokes are a little
//!   slower while the typist "warms up".
//! * **Pauses** – short gaps between words, longer ones after commas, sentences,
//!   line and paragraph breaks, and occasional "thinking" pauses.
//! * **Typos** – hitting a neighbouring key, swapping two letters, skipping or
//!   doubling a letter, holding Shift too long. Typists often notice a mistake a
//!   few keystrokes later, then stop, press Backspace and retype.
//! * **Key holds** – each key is held down for a realistic, varying time.
//!
//! For code editors the plan can also undo what the editor adds by itself – indentation,
//! closing brackets, quotes and tags – so the code comes out exactly as written
//! (see [`CodeEditor::Exact`]). Those editing keys go out in bursts together with a key
//! that is typed anyway (see [`Step::chained`]), so all a viewer sees is the typing.

use serde::{Deserialize, Serialize};

use super::layout::{self, key_pos};
use super::profile::{MAX_WPM, MIN_WPM, TypingProfile};
use super::rng::Rng;

/// Shortest gap allowed between releasing one key and pressing the next.
const MIN_GAP: f64 = 0.008;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Char(char),
    Enter,
    Tab,
    Backspace,
    /// The arrow keys: move the cursor one character.
    Left,
    Right,
    /// Shift+Home (⌘⇧← on macOS): select to the start of the line. Code editors stop after the
    /// indentation first; pressing it again selects up to the very start.
    SelectToLineStart,
    /// Shift+End (⌘⇧→ on macOS): select to the end of the line.
    SelectToLineEnd,
}

#[derive(Clone, Copy, Debug)]
pub struct Step {
    /// Seconds to wait after the previous key was released before pressing this one.
    pub delay: f32,
    /// Seconds the key is held down.
    pub hold: f32,
    pub action: Action,
    /// How many characters of the source text are correctly typed after this step.
    pub progress: u32,
    /// This key starts correcting a typo (the first Backspace of the correction).
    pub fixes_typo: bool,
    /// Sent in the same instant as the step before it, as one burst of keys (without delay or
    /// hold). The window applies a whole burst before it redraws, so only its outcome shows:
    /// code editor mode's editing keys stay invisible this way.
    pub chained: bool,
}

pub struct Plan {
    pub steps: Vec<Step>,
    /// Planned duration in seconds (without user pauses).
    pub total_secs: f64,
    /// Number of characters in the (normalised) source text.
    pub chars: usize,
    /// Number of typos the plan contains.
    pub typos: usize,
}

impl Plan {
    /// Overall typing speed including pauses and corrections.
    pub fn effective_wpm(&self) -> f64 {
        if self.total_secs <= 0.0 {
            return 0.0;
        }
        (self.chars as f64 / 5.0) / (self.total_secs / 60.0)
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct PlanOptions {
    pub code_editor: CodeEditor,
}

/// How to type into code editors, which indent new lines and close brackets by themselves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CodeEditor {
    /// Type every character as written.
    #[default]
    Off,
    /// Also undo what the editor adds by itself – indentation, closing brackets, quotes and
    /// tags, comment prefixes – so the code comes out exactly as written. How: see
    /// `Planner::exact_line_break`, `Planner::exact_reindent` and `Planner::exact_closing_tag`.
    Exact,
    /// Leave out the spaces and tabs at the start of lines and let the editor indent them.
    SkipIndentation,
}

/// Normalises line endings and drops control characters that cannot be typed.
pub fn normalize(text: &str) -> Vec<char> {
    let mut out = Vec::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push('\n');
            }
            '\n' | '\t' => out.push(c),
            '\u{feff}' => {} // byte-order mark
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// Byte offset in the original `text` after `count` characters of its normalised
/// form (see [`normalize`]) – used to highlight the part that has been typed.
pub fn source_offset(text: &str, count: usize) -> usize {
    let mut seen = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if seen == count {
            return i;
        }
        match c {
            '\r' => {
                if chars.peek().is_some_and(|&(_, next)| next == '\n') {
                    chars.next();
                }
                seen += 1;
            }
            '\n' | '\t' => seen += 1,
            '\u{feff}' => {}
            c if c.is_control() => {}
            _ => seen += 1,
        }
    }
    text.len()
}

/// Builds a keystroke plan for `text`.
pub fn build_plan(text: &str, profile: &TypingProfile, options: PlanOptions, rng: &mut Rng) -> Plan {
    let chars = normalize(text);
    let mut planner = Planner::new(&chars, profile, options, rng);
    planner.run();
    planner.finish()
}

fn action_for(c: char) -> Action {
    match c {
        '\n' => Action::Enter,
        '\t' => Action::Tab,
        c => Action::Char(c),
    }
}

fn is_sentence_end(c: char) -> bool {
    matches!(c, '.' | '!' | '?' | '…' | '。' | '！' | '？')
}

fn is_clause_end(c: char) -> bool {
    matches!(c, ',' | ';' | ':' | '—' | '–' | '，' | '；' | '：' | '、')
}

fn is_closer(c: char) -> bool {
    matches!(c, ')' | ']' | '}' | '"' | '\'' | '”' | '’' | '»' | '）' | '」' | '』')
}

fn is_closing_bracket(c: char) -> bool {
    matches!(c, ')' | ']' | '}')
}

struct Draft {
    action: Action,
    /// Press-to-press motor interval (scaled during calibration).
    motor: f64,
    /// Deliberate pause added on top of the motor interval.
    pause: f64,
    hold: f64,
    progress: u32,
    /// Ordinary typing keystroke whose motor time is calibrated to the target speed.
    scalable: bool,
    fixes_typo: bool,
    chained: bool,
}

struct Planner<'a> {
    text: &'a [char],
    profile: &'a TypingProfile,
    options: PlanOptions,
    rng: &'a mut Rng,
    drafts: Vec<Draft>,
    /// Seconds per keystroke at the requested speed.
    base: f64,
    /// Log-normal jitter of single keystrokes.
    sigma: f64,
    /// Median of that jitter which keeps its mean at 1.
    jitter_median: f64,
    /// Multiplier for punctuation / line / paragraph pauses.
    pause_scale: f64,
    /// Slower typists also react and think more slowly.
    pace: f64,
    /// Slowly wandering log-speed offset.
    drift: f64,
    burst_left: u32,
    burst_factor: f64,
    prev: Option<char>,
    keystrokes: u32,
    pending_pause: f64,
    typos: usize,
    /// Characters typed on the current line after the indentation that code editor mode typed
    /// with the line break (typos included).
    typed_on_line: usize,
}

impl<'a> Planner<'a> {
    fn new(text: &'a [char], profile: &'a TypingProfile, options: PlanOptions, rng: &'a mut Rng) -> Self {
        let wpm = f64::from(profile.wpm.clamp(MIN_WPM, MAX_WPM));
        let sigma = 0.08 + 0.4 * f64::from(profile.variation.clamp(0.0, 1.0));
        Self {
            text,
            profile,
            options,
            rng,
            drafts: Vec::with_capacity(text.len() + text.len() / 8),
            base: 12.0 / wpm, // 60 s / (wpm × 5 keystrokes per word)
            sigma,
            jitter_median: (-sigma * sigma / 2.0).exp(),
            pause_scale: 0.15 + 1.7 * f64::from(profile.pauses.clamp(0.0, 1.0)),
            pace: (60.0 / wpm).sqrt().clamp(0.6, 1.6),
            drift: 0.0,
            burst_left: 0,
            burst_factor: 1.0,
            prev: None,
            keystrokes: 0,
            pending_pause: 0.0,
            typos: 0,
            typed_on_line: 0,
        }
    }

    fn humanize(&self) -> bool {
        self.profile.humanize
    }

    fn run(&mut self) {
        let mut i = 0;
        // Nothing but spaces and tabs typed on the current line yet.
        let mut blank_line = true;
        // The current line was started by code editor mode's line break, not by the user.
        let mut own_line = false;
        while i < self.text.len() {
            let c = self.text[i];
            match self.options.code_editor {
                CodeEditor::SkipIndentation if blank_line && (c == ' ' || c == '\t') => {
                    i += 1;
                    continue;
                }
                CodeEditor::Exact if c == '\n' => {
                    i = self.exact_line_break(i, blank_line);
                    (blank_line, own_line) = (true, true);
                    continue;
                }
                CodeEditor::Exact if own_line && self.reindents_line(i, blank_line) => {
                    self.exact_reindent(i);
                    blank_line = false;
                    i += 1;
                    continue;
                }
                CodeEditor::Exact if c == '<' && self.text.get(i + 1) == Some(&'/') => {
                    self.exact_closing_tag(i);
                    blank_line = false;
                    i += 2;
                    continue;
                }
                _ => {}
            }
            blank_line = c == '\n' || (blank_line && (c == ' ' || c == '\t'));
            if self.humanize()
                && self.profile.typo_rate > 0.0
                && let Some(next) = self.maybe_typo(i)
            {
                i = next;
                continue;
            }
            let pause = self.context_pause(i);
            self.key(c, pause, i as u32 + 1);
            i += 1;
        }
    }

    /// Code editor mode: the line break at `i`, together with the next line's indentation. It
    /// all goes out as one burst with the Enter key, so the new line simply appears at its own
    /// indentation, the way editors indent new lines, and only the line's content is typed:
    ///
    /// 1. Before Enter, whatever the editor put after the cursor – the closing brackets, quotes
    ///    and tags it added – is deleted, and an open list of suggestions is closed, so that
    ///    Enter does not pick a suggestion instead of breaking the line.
    /// 2. After Enter, what the editor put on the new line – its indentation, a comment's ` * ` –
    ///    is replaced by the line's own indentation.
    ///
    /// Returns where the content of the new line starts in the text.
    fn exact_line_break(&mut self, i: usize, blank_line: bool) -> usize {
        let start = i + 1; // where the new line starts in the text
        let content = start + self.text[start..].iter().take_while(|&&c| c == ' ' || c == '\t').count();
        // A space closes suggestions. Then select from just before it to the end of the line and
        // type a space over all of that, which a plain Backspace deletes again: deleting a
        // selection instead would make VS Code suggest words again.
        let before: &[Action] = if blank_line {
            &[]
        } else {
            &[Action::Char(' '), Action::Left, Action::SelectToLineEnd, Action::Char(' '), Action::Backspace]
        };
        // A placeholder after what the editor put on the new line: the first Shift+Home then
        // stops at the indentation, the second selects up to the start of the line.
        let mut after = vec![Action::Char(';'), Action::SelectToLineStart, Action::SelectToLineStart];
        if start == content {
            after.push(Action::Backspace);
        } else {
            // Another placeholder replaces the selection, and the indentation goes in front of
            // it, so the line is never blank while it is typed: Tab on a blank line jumps to an
            // indentation of the editor's choosing.
            after.extend([Action::Char(';'), Action::Left]);
            after.extend(self.text[start..content].iter().map(|&c| action_for(c)));
            after.extend([Action::Right, Action::Backspace]);
        }
        let pause = self.context_pause(i);
        self.key_in_burst(before, '\n', &after, pause, content as u32);
        self.typed_on_line = 0;
        content
    }

    /// Code editor mode: whether typing the character at `i` makes editors re-indent its line –
    /// a closing bracket first on the line, or the `>` that ends a closing tag first on the line.
    fn reindents_line(&self, i: usize, blank_line: bool) -> bool {
        match self.text[i] {
            c if blank_line => is_closing_bracket(c),
            '>' => {
                let before = &self.text[self.line_bounds(i).1..i];
                before.starts_with(&['<', '/']) && !before.contains(&'>')
            }
            _ => false,
        }
    }

    /// Where the line holding `i` starts in the text, and where its content starts after the
    /// indentation.
    fn line_bounds(&self, i: usize) -> (usize, usize) {
        let start = self.text[..i].iter().rposition(|&c| c == '\n').map_or(0, |n| n + 1);
        (start, start + self.text[start..i].iter().take_while(|&&c| c == ' ' || c == '\t').count())
    }

    /// Code editor mode: types the character at `i`, which makes editors re-indent its line, and
    /// in the same burst puts the line's own indentation back in front of the line's content:
    /// back to where the content starts, select what the editor put before it, type the
    /// indentation over that, and forward again.
    fn exact_reindent(&mut self, i: usize) {
        let (start, content) = self.line_bounds(i);
        // What is really on the line: typos that stay can make it longer or shorter than the text.
        let back = self.typed_on_line + 1;
        let mut after = vec![Action::Left; back];
        after.push(Action::SelectToLineStart);
        if start == content {
            // Nothing to type: replace the selection (if any) with a placeholder and delete that,
            // because Backspace with nothing selected would join the line with the one above.
            after.extend([Action::Char(';'), Action::Backspace]);
        } else {
            after.extend(self.text[start..content].iter().map(|&c| action_for(c)));
        }
        after.extend(std::iter::repeat_n(Action::Right, back));
        let pause = self.context_pause(i);
        self.key_in_burst(&[], self.text[i], &after, pause, i as u32 + 1);
    }

    /// Code editor mode: types `</`. Editors complete the closing tag the moment `/` follows `<`
    /// (VS Code even after a lone `/` inside an element, a moment later). So the `/` goes in
    /// after a space, which the same burst deletes again – a change that also cancels what VS
    /// Code would add later.
    fn exact_closing_tag(&mut self, i: usize) {
        let pause = self.context_pause(i);
        self.key('<', pause, i as u32 + 1);
        let pause = self.context_pause(i + 1);
        let after = [Action::Left, Action::Backspace, Action::Right];
        self.key_in_burst(&[Action::Char(' ')], '/', &after, pause, i as u32 + 2);
    }

    /// Records one typing keystroke.
    fn key(&mut self, c: char, pause: f64, progress: u32) {
        let motor = self.motor_interval(c);
        let hold = self.hold_time();
        let pause = pause + std::mem::take(&mut self.pending_pause);
        self.drafts.push(Draft {
            action: action_for(c),
            motor,
            pause,
            hold,
            progress,
            scalable: true,
            fixes_typo: false,
            chained: false,
        });
        self.prev = Some(c);
        self.keystrokes += 1;
        self.typed_on_line += 1;
    }

    /// Records the typing keystroke `c` together with editing keys of code editor mode, `before`
    /// and `after` it, as one burst at the moment the typist presses `c` (see [`Step::chained`]).
    /// The editor applies the whole burst before it redraws, so only `c` seems to be typed.
    fn key_in_burst(&mut self, before: &[Action], c: char, after: &[Action], pause: f64, progress: u32) {
        let motor = self.motor_interval(c);
        let pause = pause + std::mem::take(&mut self.pending_pause);
        let actions = before.iter().copied().chain([action_for(c)]).chain(after.iter().copied());
        for (k, action) in actions.enumerate() {
            let first = k == 0;
            self.drafts.push(Draft {
                action,
                motor: if first { motor } else { 0.0 },
                pause: if first { pause } else { 0.0 },
                hold: 0.0,
                progress,
                scalable: first,
                fixes_typo: false,
                chained: !first,
            });
        }
        self.prev = Some(c);
        self.keystrokes += 1;
        self.typed_on_line += 1;
    }

    /// Time from the previous key press to pressing `c`, before pauses.
    fn motor_interval(&mut self, c: char) -> f64 {
        if !self.humanize() {
            return self.base;
        }
        let rhythm = f64::from(self.profile.rhythm.clamp(0.0, 1.0));
        const THETA: f64 = 0.04;
        let wander = 0.012 + 0.05 * rhythm;
        self.drift = (self.drift * (1.0 - THETA) + wander * self.rng.normal()).clamp(-0.6, 0.6);

        let mut t = self.base * self.drift.exp() * layout::transition_factor(self.prev, c);
        if self.burst_left > 0 {
            self.burst_left -= 1;
            t *= self.burst_factor;
        }
        if self.keystrokes < 30 {
            t *= 1.0 + 0.3 * (1.0 - f64::from(self.keystrokes) / 30.0); // warming up
        }
        // Mean-preserving log-normal jitter.
        t *= self.rng.lognormal(self.jitter_median, self.sigma);
        t.clamp(self.base * 0.3, self.base * 5.0)
    }

    fn hold_time(&mut self) -> f64 {
        if !self.humanize() {
            return (self.base * 0.3).clamp(0.004, 0.03);
        }
        let median = (self.base * 0.42).clamp(0.018, 0.1);
        self.rng.lognormal(median, 0.22).clamp(0.012, 0.2)
    }

    /// Deliberate pause before typing the source character at `i`.
    fn context_pause(&mut self, i: usize) -> f64 {
        if !self.humanize() || i == 0 {
            return 0.0;
        }
        let c = self.text[i];
        let prev = self.text[i - 1];
        let pauses = f64::from(self.profile.pauses.clamp(0.0, 1.0));
        let mut pause = 0.0;

        if !c.is_whitespace() && prev.is_whitespace() {
            // Start of a word: what came before decides how long the typist stops.
            let mut j = i;
            let mut newlines = 0;
            while j > 0 && self.text[j - 1].is_whitespace() {
                if self.text[j - 1] == '\n' {
                    newlines += 1;
                }
                j -= 1;
            }
            while j > 0 && is_closer(self.text[j - 1]) {
                j -= 1;
            }
            let ender = j.checked_sub(1).map(|k| self.text[k]);
            let (median, sigma) = if newlines >= 2 {
                (1.4, 0.45) // new paragraph
            } else if newlines == 1 {
                (0.55, 0.45) // new line
            } else if ender.is_some_and(is_sentence_end) {
                (0.45, 0.45) // new sentence
            } else if ender.is_some_and(is_clause_end) {
                (0.18, 0.45) // after a comma, colon, …
            } else {
                (0.035, 0.6) // ordinary word gap
            };
            pause += self.rng.lognormal(median, sigma) * self.pause_scale * self.pace;

            // Now and then the typist stops to think about what comes next.
            if self.rng.chance(0.07 * pauses) {
                pause += self.rng.lognormal(1.0, 0.55).clamp(0.3, 6.0) * self.pace;
            }

            // Some words come out in one quick, fluent burst.
            let rhythm = f64::from(self.profile.rhythm.clamp(0.0, 1.0));
            if self.burst_left == 0 && self.rng.chance(0.04 + 0.16 * rhythm) {
                let word = self.text[i..].iter().take_while(|c| c.is_alphanumeric()).count();
                self.burst_left = (word + self.rng.below(6)) as u32;
                self.burst_factor = self.rng.range(0.7, 0.88);
            }
        } else if c.is_alphanumeric() && prev.is_alphanumeric() && self.rng.chance(0.008 * pauses) {
            // A rare hesitation in the middle of a word.
            pause += self.rng.lognormal(0.3, 0.4).clamp(0.12, 1.2) * self.pace;
        }
        pause
    }

    fn random_neighbor(&mut self, c: char) -> Option<char> {
        let neighbors = layout::neighbors(c);
        if neighbors.is_empty() { None } else { Some(neighbors[self.rng.below(neighbors.len())]) }
    }

    /// Possibly makes a typo at source position `i`.
    /// Returns the source index to continue from if a typo was made.
    fn maybe_typo(&mut self, i: usize) -> Option<usize> {
        let c = self.text[i];
        if !c.is_ascii_alphabetic() {
            return None;
        }
        let pos = key_pos(c)?;
        let difficulty = match pos.finger {
            0 | 9 => 1.35, // pinkies
            1 | 8 => 1.15, // ring fingers
            _ => 0.9,
        };
        let prev = i.checked_sub(1).map(|j| self.text[j]);
        let word_start = !prev.is_some_and(char::is_alphanumeric);
        let mut probability = f64::from(self.profile.typo_rate) * difficulty;
        if word_start {
            probability *= 0.6;
        }
        if self.burst_left > 0 {
            probability *= 1.25; // rushing causes mistakes
        }
        if !self.rng.chance(probability) {
            return None;
        }

        #[derive(Clone, Copy)]
        enum Kind {
            Substitute,
            Insert,
            Transpose,
            Omit,
            ShiftSlip,
        }

        let next_letter = self.text.get(i + 1).copied().filter(char::is_ascii_alphabetic);
        let shift_slip = c.is_ascii_lowercase()
            && prev.is_some_and(|p| p.is_ascii_uppercase())
            && (i < 2 || !self.text[i - 2].is_alphanumeric());

        let mut kinds = vec![(Kind::Substitute, 0.55), (Kind::Insert, 0.13)];
        if let Some(n) = next_letter {
            if !n.eq_ignore_ascii_case(&c) {
                kinds.push((Kind::Transpose, 0.15));
            }
            kinds.push((Kind::Omit, 0.12));
        }
        if shift_slip {
            kinds.push((Kind::ShiftSlip, 0.4));
        }

        // (keys actually typed, how many of them are right, where to continue if uncorrected)
        let (typed, correct_prefix, skip_to) = match self.rng.weighted(&kinds) {
            Kind::Substitute => (vec![self.random_neighbor(c)?], 0, i + 1),
            Kind::Insert => {
                let extra = if self.rng.chance(0.4) { c } else { self.random_neighbor(c)? };
                (vec![c, extra], 1, i + 1)
            }
            Kind::Transpose => (vec![next_letter?, c], 0, i + 2),
            Kind::Omit => (Vec::new(), 0, i + 1),
            Kind::ShiftSlip => (vec![c.to_ascii_uppercase()], 0, i + 1),
        };
        Some(self.mistake(i, &typed, correct_prefix, skip_to))
    }

    fn mistake(&mut self, i: usize, typed: &[char], correct_prefix: usize, skip_to: usize) -> usize {
        self.typos += 1;
        let progress = i as u32;
        let mut pause = self.context_pause(i);
        for &ch in typed {
            self.key(ch, pause, progress);
            pause = 0.0;
        }

        if !self.profile.correct_typos {
            self.pending_pause += pause;
            return skip_to;
        }

        // The typist often notices the mistake only a few keystrokes later. In code editor mode
        // only letters and digits: a bracket, quote or tag typed and deleted again could leave
        // behind what the editor added for it.
        let exact = self.options.code_editor == CodeEditor::Exact;
        let available = self.text[skip_to..]
            .iter()
            .take(3)
            .take_while(|&&c| if exact { c.is_alphanumeric() } else { !matches!(c, '\n' | '\t') })
            .count();
        let min_extra = usize::from(typed.is_empty()); // a skipped letter shows only once something follows
        let extra = self.rng.weighted(&[(0usize, 0.45), (1, 0.3), (2, 0.15), (3, 0.1)]).max(min_extra).min(available);
        for k in 0..extra {
            let idx = skip_to + k;
            let p = if k == 0 && typed.is_empty() { pause } else { self.context_pause(idx) };
            self.key(self.text[idx], p, progress);
        }

        // Stop, delete back to the mistake, and carry on from there.
        let keep = i + correct_prefix;
        self.backspaces(typed.len() - correct_prefix + extra, keep as u32);
        self.prev = keep.checked_sub(1).map(|j| self.text[j]);
        keep
    }

    fn backspaces(&mut self, count: usize, progress: u32) {
        if count == 0 {
            return;
        }
        let reaction = self.rng.lognormal(0.32, 0.35).clamp(0.12, 1.4) * self.pace;
        let interval = (self.base * 0.7).clamp(0.065, 0.17);
        for k in 0..count {
            let motor = self.rng.lognormal(interval, 0.15);
            let hold = self.rng.lognormal(interval * 0.55, 0.2).clamp(0.02, 0.12);
            let pause = if k == 0 { reaction } else { 0.0 };
            self.drafts.push(Draft {
                action: Action::Backspace,
                motor,
                pause,
                hold,
                progress,
                scalable: false,
                fixes_typo: k == 0,
                chained: false,
            });
            self.keystrokes += 1;
        }
        self.typed_on_line = self.typed_on_line.saturating_sub(count);
        // A short moment to re-orient before typing again.
        self.pending_pause += self.rng.lognormal(0.15, 0.35).clamp(0.05, 0.6) * self.pace;
    }

    fn finish(self) -> Plan {
        // Calibrate so the average ordinary keystroke matches the requested speed exactly.
        let (sum, count) =
            self.drafts.iter().filter(|d| d.scalable).fold((0.0, 0usize), |(s, n), d| (s + d.motor, n + 1));
        let scale = if self.humanize() && count > 0 && sum > 0.0 {
            ((count as f64 * self.base) / sum).clamp(0.5, 2.0)
        } else {
            1.0
        };

        let mut steps = Vec::with_capacity(self.drafts.len());
        let mut prev_hold = 0.0;
        let mut total = 0.0;
        for (k, d) in self.drafts.iter().enumerate() {
            let motor = if d.scalable { d.motor * scale } else { d.motor };
            let delay = if k == 0 || d.chained { 0.0 } else { (motor + d.pause - prev_hold).max(MIN_GAP) };
            total += delay + d.hold;
            prev_hold = d.hold;
            steps.push(Step {
                delay: delay as f32,
                hold: d.hold as f32,
                action: d.action,
                progress: d.progress,
                fixes_typo: d.fixes_typo,
                chained: d.chained,
            });
        }
        Plan { steps, total_secs: total, chars: self.text.len(), typos: self.typos }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::typing::editor_model::{Behavior, replay as replay_in};

    /// Replays a plan in a plain text field.
    fn replay(plan: &Plan) -> String {
        replay_in(plan, Behavior::TEXT_FIELD)
    }

    const SAMPLE: &str = "The quick brown fox jumps over the lazy dog. Typing like a human means\n\
        making the occasional mistake, pausing to think, and then carrying on!\n\n\
        \tSecond paragraph: numbers 12345, symbols (#@!), CAPITALS and \"quotes\".\r\n\
        Unicode works too: café, naïve, 한국어, 日本語 and emoji 🎉.";

    fn heavy_profile() -> TypingProfile {
        TypingProfile {
            humanize: true,
            wpm: 80.0,
            variation: 0.8,
            typo_rate: 0.12,
            correct_typos: true,
            pauses: 1.0,
            rhythm: 1.0,
        }
    }

    #[test]
    fn corrected_typos_always_produce_the_exact_text() {
        let expected: String = normalize(SAMPLE).into_iter().collect();
        for seed in 0..300 {
            let plan = build_plan(SAMPLE, &heavy_profile(), PlanOptions::default(), &mut Rng::seeded(seed));
            assert_eq!(replay(&plan), expected, "seed {seed}");
        }
    }

    #[test]
    fn source_offset_maps_normalised_positions() {
        let text = "ab\r\ncd";
        assert_eq!(source_offset(text, 0), 0);
        assert_eq!(source_offset(text, 2), 2);
        assert_eq!(source_offset(text, 3), 4); // "\r\n" counts as one character
        assert_eq!(source_offset(text, 5), text.len());
        assert_eq!(source_offset("한국", 1), "한".len());
    }

    #[test]
    fn plans_contain_typos_and_backspaces() {
        let plan = build_plan(SAMPLE, &heavy_profile(), PlanOptions::default(), &mut Rng::seeded(1));
        assert!(plan.typos > 0);
        assert!(plan.steps.iter().any(|s| s.action == Action::Backspace));
    }

    #[test]
    fn uncorrected_typos_change_the_text_but_never_backspace() {
        let profile = TypingProfile { correct_typos: false, ..heavy_profile() };
        let plan = build_plan(SAMPLE, &profile, PlanOptions::default(), &mut Rng::seeded(3));
        assert!(plan.steps.iter().all(|s| s.action != Action::Backspace));
        assert_ne!(replay(&plan), normalize(SAMPLE).into_iter().collect::<String>());
    }

    #[test]
    fn progress_is_monotonic_and_complete() {
        let code = "fn main() {\n\tlet v = vec![\n\t\t1,\n\t];\n    println!(\"<b>{v:?}</b>\");\n}\n";
        for code_editor in [CodeEditor::Off, CodeEditor::Exact, CodeEditor::SkipIndentation] {
            for text in [SAMPLE, code] {
                for seed in 0..50 {
                    let options = PlanOptions { code_editor };
                    let plan = build_plan(text, &heavy_profile(), options, &mut Rng::seeded(seed));
                    let mut last = 0;
                    for step in &plan.steps {
                        assert!(step.progress >= last, "{code_editor:?}, seed {seed}");
                        last = step.progress;
                    }
                    assert_eq!(last as usize, plan.chars, "{code_editor:?}, seed {seed}");
                }
            }
        }
    }

    #[test]
    fn skip_indentation_removes_leading_whitespace() {
        let text = "fn main() {\n    let x = 1;\n\tprintln!(\"{x}\");\n}";
        let options = PlanOptions { code_editor: CodeEditor::SkipIndentation };
        let plan = build_plan(text, &TypingProfile::default(), options, &mut Rng::seeded(9));
        assert_eq!(replay(&plan), "fn main() {\nlet x = 1;\nprintln!(\"{x}\");\n}");
    }

    #[test]
    fn only_the_first_backspace_of_a_correction_counts_as_a_fixed_typo() {
        let options = PlanOptions { code_editor: CodeEditor::Exact };
        for seed in 0..20 {
            let plan = build_plan(SAMPLE, &heavy_profile(), options, &mut Rng::seeded(seed));
            let fixed = plan.steps.iter().filter(|s| s.fixes_typo).count();
            assert_eq!(fixed, plan.typos, "seed {seed}");
            assert!(plan.steps.iter().filter(|s| s.fixes_typo).all(|s| s.action == Action::Backspace));
        }
    }

    #[test]
    fn robotic_mode_is_constant_and_exact() {
        let profile = TypingProfile { humanize: false, wpm: 120.0, ..Default::default() };
        let plan = build_plan("hello world", &profile, PlanOptions::default(), &mut Rng::seeded(5));
        assert_eq!(replay(&plan), "hello world");
        assert_eq!(plan.steps.len(), 11);
        let expected = 11.0 * 12.0 / 120.0;
        assert!((plan.total_secs - expected).abs() < 0.11, "total {}", plan.total_secs);
    }

    #[test]
    fn keystroke_speed_matches_requested_wpm() {
        // With pauses and typos disabled the only remaining extras are tiny word gaps.
        let text = "the quick brown fox jumps over the lazy dog ".repeat(40);
        for wpm in [30.0, 60.0, 120.0] {
            let profile = TypingProfile {
                humanize: true,
                wpm,
                variation: 0.5,
                typo_rate: 0.0,
                correct_typos: true,
                pauses: 0.0,
                rhythm: 0.5,
            };
            let plan = build_plan(&text, &profile, PlanOptions::default(), &mut Rng::seeded(11));
            let measured = plan.effective_wpm();
            assert!(measured > f64::from(wpm) * 0.85 && measured <= f64::from(wpm) * 1.02, "wpm {wpm}: {measured}");
        }
    }

    #[test]
    fn natural_profile_has_human_like_variation() {
        let text = "the quick brown fox jumps over the lazy dog ".repeat(20);
        let plan = build_plan(&text, &TypingProfile::default(), PlanOptions::default(), &mut Rng::seeded(2));
        let gaps: Vec<f64> = plan.steps.iter().skip(1).map(|s| f64::from(s.delay + s.hold)).collect();
        let mean = gaps.iter().sum::<f64>() / gaps.len() as f64;
        let var = gaps.iter().map(|g| (g - mean).powi(2)).sum::<f64>() / gaps.len() as f64;
        let cv = var.sqrt() / mean;
        assert!(cv > 0.3, "intervals are too regular (cv = {cv})");
    }

    /// Prints a sample plan. Run with:
    /// `cargo test dump_sample_plan -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn dump_sample_plan() {
        let text = "Hello there, this is AutoKey. It types like a person!
New line here.";
        let plan = build_plan(text, &TypingProfile::default(), PlanOptions::default(), &mut Rng::seeded(4));
        let mut t = 0.0;
        for step in &plan.steps {
            t += f64::from(step.delay);
            let key = match step.action {
                Action::Char(' ') => "␣".to_owned(),
                Action::Char(c) => c.to_string(),
                Action::Enter => "⏎".to_owned(),
                Action::Tab => "⇥".to_owned(),
                Action::Backspace => "⌫".to_owned(),
                Action::Left => "←".to_owned(),
                Action::Right => "→".to_owned(),
                Action::SelectToLineStart => "⇧Home".to_owned(),
                Action::SelectToLineEnd => "⇧End".to_owned(),
            };
            println!("{t:7.3}s  {key:2}  wait {:4.0} ms  hold {:3.0} ms", step.delay * 1000.0, step.hold * 1000.0);
            t += f64::from(step.hold);
        }
        println!("total {:.2}s, {} typos, {:.0} WPM overall", plan.total_secs, plan.typos, plan.effective_wpm());
    }
}
