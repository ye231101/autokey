//! A geometric model of a standard US QWERTY keyboard.
//!
//! The typing model uses it to decide how long a finger needs to travel between
//! two keys (same finger = slow, alternating hands = fast, …) and which keys a
//! typist is likely to hit by accident (physical neighbours).

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hand {
    Left,
    Right,
    Thumb,
}

#[derive(Clone, Copy, Debug)]
pub struct KeyPos {
    /// Horizontal position, in key widths (row stagger included).
    pub x: f32,
    /// 0 = number row, 1 = top letter row, 2 = home row, 3 = bottom row, 4 = space bar.
    pub row: u8,
    /// 0 = left pinky … 3 = left index, 4/5 = thumbs, 6 = right index … 9 = right pinky.
    pub finger: u8,
    pub hand: Hand,
    /// The character needs Shift.
    pub shift: bool,
}

/// (unshifted, shifted, horizontal offset of the row)
const ROWS: [(&str, &str, f32); 4] = [
    ("`1234567890-=", "~!@#$%^&*()_+", 0.0),
    ("qwertyuiop[]\\", "QWERTYUIOP{}|", 1.5),
    ("asdfghjkl;'", "ASDFGHJKL:\"", 1.75),
    ("zxcvbnm,./", "ZXCVBNM<>?", 2.25),
];

const fn finger_for(row: usize, col: usize) -> u8 {
    if row == 0 {
        match col {
            0 | 1 => 0,
            2 => 1,
            3 => 2,
            4 | 5 => 3,
            6 | 7 => 6,
            8 => 7,
            9 => 8,
            _ => 9,
        }
    } else {
        match col {
            0 => 0,
            1 => 1,
            2 => 2,
            3 | 4 => 3,
            5 | 6 => 6,
            7 => 7,
            8 => 8,
            _ => 9,
        }
    }
}

const fn hand_of(finger: u8) -> Hand {
    match finger {
        0..=3 => Hand::Left,
        4 | 5 => Hand::Thumb,
        _ => Hand::Right,
    }
}

/// The key of every ASCII character, indexed by its code. Built from [`ROWS`] at compile time,
/// so looking a key up costs one array access (the planner does it several times per keystroke).
static KEYS: [Option<KeyPos>; 128] = {
    let mut keys = [None; 128];
    keys[b' ' as usize] = Some(KeyPos { x: 6.5, row: 4, finger: 5, hand: Hand::Thumb, shift: false });
    keys[b'\n' as usize] = Some(KeyPos { x: 13.25, row: 2, finger: 9, hand: Hand::Right, shift: false });
    keys[b'\t' as usize] = Some(KeyPos { x: 0.5, row: 1, finger: 0, hand: Hand::Left, shift: false });
    let mut row = 0;
    while row < ROWS.len() {
        let (lower, upper, offset) = ROWS[row];
        let mut layer = 0;
        while layer < 2 {
            let chars = if layer == 0 { lower.as_bytes() } else { upper.as_bytes() };
            let mut col = 0;
            while col < chars.len() {
                let c = chars[col] as usize;
                assert!(c < 128, "keyboard rows must be ASCII");
                if keys[c].is_none() {
                    let finger = finger_for(row, col);
                    keys[c] = Some(KeyPos {
                        x: offset + col as f32,
                        row: row as u8,
                        finger,
                        hand: hand_of(finger),
                        shift: layer == 1,
                    });
                }
                col += 1;
            }
            layer += 1;
        }
        row += 1;
    }
    keys
};

/// Where the key that produces `c` sits, or `None` for characters that are not
/// on a US keyboard (accents, CJK, emoji, …).
pub fn key_pos(c: char) -> Option<KeyPos> {
    KEYS.get(c as usize).copied().flatten()
}

/// Physical distance between two keys, in key widths.
pub fn distance(a: &KeyPos, b: &KeyPos) -> f32 {
    let dx = a.x - b.x;
    let dy = a.row as f32 - b.row as f32;
    (dx * dx + dy * dy).sqrt()
}

/// Letters whose keys touch the key of `c` (same case as `c`).
pub fn neighbors(c: char) -> Vec<char> {
    let lower = c.to_ascii_lowercase();
    let Some(origin) = key_pos(lower) else {
        return Vec::new();
    };
    ('a'..='z')
        .filter(|&k| k != lower)
        .filter(|&k| key_pos(k).is_some_and(|p| distance(&origin, &p) <= 1.3))
        .map(|k| if c.is_ascii_uppercase() { k.to_ascii_uppercase() } else { k })
        .collect()
}

/// Frequent English letter pairs. Practised typists hit them as one fluent motion.
const COMMON_BIGRAMS: [&str; 48] = [
    "th", "he", "in", "er", "an", "re", "on", "at", "en", "nd", "ti", "es", "or", "te", "of", "ed", "is", "it", "al",
    "ar", "st", "to", "nt", "ng", "se", "ha", "as", "ou", "io", "le", "ve", "co", "me", "de", "hi", "ri", "ro", "ic",
    "ne", "ea", "ra", "ce", "li", "ch", "ll", "be", "ma", "si",
];

/// [`COMMON_BIGRAMS`] as bit sets, built at compile time: bit `j` of entry `i` is set when the
/// `i`-th letter of the alphabet followed by the `j`-th one is a common pair.
static BIGRAMS: [u32; 26] = {
    let mut sets = [0u32; 26];
    let mut i = 0;
    while i < COMMON_BIGRAMS.len() {
        let pair = COMMON_BIGRAMS[i].as_bytes();
        assert!(pair.len() == 2 && pair[0].is_ascii_lowercase() && pair[1].is_ascii_lowercase());
        sets[(pair[0] - b'a') as usize] |= 1 << (pair[1] - b'a');
        i += 1;
    }
    sets
};

pub fn is_common_bigram(a: char, b: char) -> bool {
    let (a, b) = (a.to_ascii_lowercase(), b.to_ascii_lowercase());
    a.is_ascii_lowercase()
        && b.is_ascii_lowercase()
        && (BIGRAMS[(a as u8 - b'a') as usize] & (1 << (b as u8 - b'a'))) != 0
}

/// Multiplier for the time it takes to move from key `prev` to key `next`
/// (1.0 = average). Captures finger travel, hand alternation, Shift usage and
/// practised letter pairs.
pub fn transition_factor(prev: Option<char>, next: char) -> f64 {
    let Some(next_pos) = key_pos(next) else {
        // Characters that are not on the keyboard (é, ü, 你, …) take longer to produce.
        return 1.35;
    };
    let mut factor = 1.0;
    if next_pos.shift {
        factor *= 1.25; // coordinate Shift with the key
    }
    if next_pos.row == 0 {
        factor *= 1.15; // reaching up to the number row
    }
    if !next.is_alphanumeric() && !next.is_whitespace() {
        factor *= 1.08; // punctuation is typed a little more deliberately
    }
    let Some(prev) = prev else { return factor };
    let Some(prev_pos) = key_pos(prev) else { return factor * 1.1 };

    if prev.eq_ignore_ascii_case(&next) {
        factor *= 0.85; // double letters are quick
    } else if prev_pos.finger == next_pos.finger {
        // Same finger must leave one key and travel to another: the slowest case.
        factor *= 1.2 + 0.08 * distance(&prev_pos, &next_pos) as f64;
    } else if prev_pos.hand == Hand::Thumb || next_pos.hand == Hand::Thumb {
        factor *= 0.92; // the space bar is pressed by the idle thumb
    } else if prev_pos.hand != next_pos.hand {
        factor *= 0.86; // alternating hands overlap their movements
    } else {
        factor *= 1.0 + 0.03 * distance(&prev_pos, &next_pos) as f64;
    }
    if is_common_bigram(prev, next) {
        factor *= 0.84;
    }
    factor
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neighbours_of_f() {
        let mut n = neighbors('f');
        n.sort_unstable();
        assert_eq!(n, vec!['c', 'd', 'g', 'r', 't', 'v']);
        assert!(neighbors('F').iter().all(|c| c.is_ascii_uppercase()));
    }

    #[test]
    fn every_letter_has_neighbours() {
        for c in 'a'..='z' {
            assert!(!neighbors(c).is_empty(), "{c} has no neighbours");
        }
    }

    #[test]
    fn shifted_characters_are_found() {
        assert!(key_pos('A').unwrap().shift);
        assert!(key_pos('?').unwrap().shift);
        assert!(!key_pos('/').unwrap().shift);
        assert!(key_pos('한').is_none());
    }

    #[test]
    fn alternating_hands_are_faster_than_same_finger() {
        assert!(transition_factor(Some('a'), 'l') < transition_factor(Some('d'), 'e'));
    }
}
