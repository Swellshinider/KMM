use std::{
    collections::hash_map::RandomState,
    hash::{BuildHasher, Hasher},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// Default average delay between characters in `human` mode when no explicit delay is set.
pub(crate) const DEFAULT_HUMAN_CHAR_DELAY_MS: u64 = 75;

/// Probability (percent, 0..=100) that a character in `human` mode is mistyped before correction.
pub(crate) const TYPO_CHANCE_PERCENT: u64 = 5;

static SEED_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Lightweight SplitMix64 PRNG requiring no external crates.
#[derive(Debug, Clone)]
pub(crate) struct Rng {
    state: u64,
}

impl Rng {
    pub(crate) fn from_entropy() -> Self {
        let mut hasher = RandomState::new().build_hasher();
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        hasher.write_u128(nanos);
        hasher.write_u32(std::process::id());
        hasher.write_u64(SEED_COUNTER.fetch_add(1, Ordering::Relaxed));
        Self::from_seed(hasher.finish())
    }

    pub(crate) fn from_seed(seed: u64) -> Self {
        // Ensure a non-trivial starting state even for seed == 0.
        Self {
            state: seed.wrapping_add(0x9E37_79B9_7F4A_7C15),
        }
    }

    pub(crate) fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform random integer in `0..upper` (unbiased rejection sampling).
    pub(crate) fn next_bounded(&mut self, upper: u64) -> u64 {
        debug_assert!(upper > 0);
        let threshold = u64::MAX - (u64::MAX % upper);
        loop {
            let value = self.next_u64();
            if value < threshold {
                return value % upper;
            }
        }
    }

    /// Uniform random integer in `min..=max`.
    pub(crate) fn range_inclusive(&mut self, min: u64, max: u64) -> u64 {
        if min >= max {
            return min;
        }
        min + self.next_bounded(max - min + 1)
    }

    /// Returns `true` with `TYPO_CHANCE_PERCENT`% probability (5%).
    pub(crate) fn should_typo(&mut self) -> bool {
        self.next_bounded(100) < TYPO_CHANCE_PERCENT
    }
}

/// Returns physically adjacent QWERTY keyboard characters for realistic typos.
///
/// Letters map to adjacent letters (matching QWERTY US / ABNT2) and digits map to
/// adjacent digits so numeric fields never silently drop a mistyped letter before
/// Backspace runs. Case is applied separately in [`pick_typo_char`].
pub(crate) fn keyboard_neighbors(ch: char) -> Option<&'static [char]> {
    let lower = match ch {
        'A'..='Z' => ch.to_ascii_lowercase(),
        'Á' | 'À' | 'Â' | 'Ã' | 'á' | 'à' | 'â' | 'ã' => 'a',
        'É' | 'Ê' | 'é' | 'ê' => 'e',
        'Í' | 'í' => 'i',
        'Ó' | 'Ô' | 'Õ' | 'ó' | 'ô' | 'õ' => 'o',
        'Ú' | 'ú' => 'u',
        'Ç' | 'ç' => 'ç',
        other => other,
    };

    match lower {
        // Top letter row: q w e r t y u i o p
        'q' => Some(&['w', 'a', 's']),
        'w' => Some(&['q', 'e', 'a', 's', 'd']),
        'e' => Some(&['w', 'r', 's', 'd', 'f']),
        'r' => Some(&['e', 't', 'd', 'f', 'g']),
        't' => Some(&['r', 'y', 'f', 'g', 'h']),
        'y' => Some(&['t', 'u', 'g', 'h', 'j']),
        'u' => Some(&['y', 'i', 'h', 'j', 'k']),
        'i' => Some(&['u', 'o', 'j', 'k', 'l']),
        'o' => Some(&['i', 'p', 'k', 'l']),
        'p' => Some(&['o', 'l']),

        // Home letter row: a s d f g h j k l (ç on ABNT2)
        'a' => Some(&['q', 'w', 's', 'z']),
        's' => Some(&['q', 'w', 'e', 'a', 'd', 'z', 'x']),
        'd' => Some(&['w', 'e', 'r', 's', 'f', 'x', 'c']),
        'f' => Some(&['e', 'r', 't', 'd', 'g', 'c', 'v']),
        'g' => Some(&['r', 't', 'y', 'f', 'h', 'v', 'b']),
        'h' => Some(&['t', 'y', 'u', 'g', 'j', 'b', 'n']),
        'j' => Some(&['y', 'u', 'i', 'h', 'k', 'n', 'm']),
        'k' => Some(&['u', 'i', 'o', 'j', 'l', 'm']),
        'l' => Some(&['i', 'o', 'p', 'k']),
        'ç' => Some(&['l', 'k', 'p']),

        // Bottom letter row: z x c v b n m
        'z' => Some(&['a', 's', 'x']),
        'x' => Some(&['s', 'd', 'z', 'c']),
        'c' => Some(&['d', 'f', 'x', 'v']),
        'v' => Some(&['f', 'g', 'c', 'b']),
        'b' => Some(&['g', 'h', 'v', 'n']),
        'n' => Some(&['h', 'j', 'b', 'm']),
        'm' => Some(&['j', 'k', 'n']),

        // Digit row: 1 2 3 4 5 6 7 8 9 0
        '1' => Some(&['2']),
        '2' => Some(&['1', '3']),
        '3' => Some(&['2', '4']),
        '4' => Some(&['3', '5']),
        '5' => Some(&['4', '6']),
        '6' => Some(&['5', '7']),
        '7' => Some(&['6', '8']),
        '8' => Some(&['7', '9']),
        '9' => Some(&['8', '0']),
        '0' => Some(&['9']),

        _ => None,
    }
}

/// Picks a nearby mistyped character matching the original's uppercase/lowercase form.
pub(crate) fn pick_typo_char(ch: char, rng: &mut Rng) -> Option<char> {
    let neighbors = keyboard_neighbors(ch)?;
    let chosen = neighbors[rng.next_bounded(neighbors.len() as u64) as usize];
    let adjusted = if ch.is_uppercase() {
        chosen.to_ascii_uppercase()
    } else {
        chosen
    };
    debug_assert_ne!(adjusted, ch);
    Some(adjusted)
}

/// Jittered inter-character delay for `human` typing mode.
///
/// When `base_ms == 0`, returns zero so explicit `--delay 0` remains fast.
pub(crate) fn human_char_delay(base_ms: u64, typed: char, rng: &mut Rng) -> Duration {
    if base_ms == 0 {
        return Duration::ZERO;
    }
    let min_ms = (base_ms * 60 / 100).max(1);
    let max_ms = (base_ms * 140 / 100).max(min_ms);
    let mut ms = rng.range_inclusive(min_ms, max_ms);
    if matches!(typed, ' ' | ',' | '.' | '!' | '?' | ';' | ':') {
        let extra_min = (base_ms * 15 / 100).max(1);
        let extra_max = (base_ms * 45 / 100).max(extra_min);
        ms = ms.saturating_add(rng.range_inclusive(extra_min, extra_max));
    }
    Duration::from_millis(ms)
}

/// Pause after typing a wrong character before pressing Backspace (noticing the mistake).
pub(crate) fn typo_notice_delay(base_ms: u64, rng: &mut Rng) -> Duration {
    if base_ms == 0 {
        return Duration::ZERO;
    }
    let min_ms = (base_ms * 150 / 100).max(1);
    let max_ms = (base_ms * 280 / 100).max(min_ms);
    Duration::from_millis(rng.range_inclusive(min_ms, max_ms))
}

/// Brief pause after pressing Backspace before typing the correct character.
pub(crate) fn typo_correct_delay(base_ms: u64, rng: &mut Rng) -> Duration {
    if base_ms == 0 {
        return Duration::ZERO;
    }
    let min_ms = (base_ms * 70 / 100).max(1);
    let max_ms = (base_ms * 130 / 100).max(min_ms);
    Duration::from_millis(rng.range_inclusive(min_ms, max_ms))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typo_probability_is_approximately_five_percent() {
        let mut rng = Rng::from_seed(42);
        let trials = 20_000;
        let hits = (0..trials).filter(|_| rng.should_typo()).count();
        let ratio = hits as f64 / trials as f64;
        assert!(
            (0.04..=0.06).contains(&ratio),
            "expected ~5% typo rate, got {:.2}%",
            ratio * 100.0
        );
    }

    #[test]
    fn all_letters_and_digits_have_valid_distinct_neighbors_preserving_case() {
        let mut rng = Rng::from_seed(7);
        for ch in ('a'..='z').chain('A'..='Z').chain('0'..='9') {
            let neighbors = keyboard_neighbors(ch).expect("expected neighbors");
            assert!(!neighbors.is_empty());
            for _ in 0..20 {
                let wrong = pick_typo_char(ch, &mut rng).unwrap();
                assert_ne!(wrong, ch);
                assert!(!wrong.is_control());
                if ch.is_ascii_uppercase() {
                    assert!(wrong.is_ascii_uppercase(), "{ch} -> {wrong}");
                } else if ch.is_ascii_lowercase() {
                    assert!(wrong.is_ascii_lowercase(), "{ch} -> {wrong}");
                } else {
                    assert!(wrong.is_ascii_digit(), "{ch} -> {wrong}");
                }
            }
        }
        // Accented characters also produce valid nearby letters.
        for ch in ['á', 'é', 'í', 'ó', 'ú', 'ã', 'ç', 'Á', 'Ç'] {
            let wrong = pick_typo_char(ch, &mut rng).unwrap();
            assert_ne!(wrong, ch);
            assert_eq!(wrong.is_uppercase(), ch.is_uppercase());
        }
        // Spaces and unmapped symbols skip typos.
        assert!(pick_typo_char(' ', &mut rng).is_none());
        assert!(pick_typo_char('@', &mut rng).is_none());
    }

    #[test]
    fn timing_helpers_scale_with_base_and_respect_zero() {
        let mut rng = Rng::from_seed(99);
        assert_eq!(human_char_delay(0, 'a', &mut rng), Duration::ZERO);
        assert_eq!(typo_notice_delay(0, &mut rng), Duration::ZERO);
        assert_eq!(typo_correct_delay(0, &mut rng), Duration::ZERO);

        for _ in 0..100 {
            let d = human_char_delay(DEFAULT_HUMAN_CHAR_DELAY_MS, 'a', &mut rng).as_millis() as u64;
            assert!((45..=105).contains(&d), "unexpected char delay {d}ms");
            let notice =
                typo_notice_delay(DEFAULT_HUMAN_CHAR_DELAY_MS, &mut rng).as_millis() as u64;
            assert!(
                (112..=210).contains(&notice),
                "unexpected notice {notice}ms"
            );
            let correct =
                typo_correct_delay(DEFAULT_HUMAN_CHAR_DELAY_MS, &mut rng).as_millis() as u64;
            assert!(
                (52..=97).contains(&correct),
                "unexpected correct {correct}ms"
            );
        }
    }
}
