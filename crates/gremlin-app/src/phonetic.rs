/*
######################################################
||                                                  ||
||  File:       phonetic.rs                         ||
||  Abstract:   Double-Metaphone & QWERTY scoring.  ||
||  Date:       12/24/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! Deterministic English phonics encoder (Double-Metaphone variant), OSA edit distance,
//! QWERTY keyboard adjacency scoring, and casing preservation for Tier 1+ spellchecking.

/// Maximum code length emitted by [`double_metaphone`] so long words remain bounded.
const MAX_PHONETIC_LEN: usize = 12;

/// Compute primary and alternate English phonetic keys for `word`.
///
/// The primary key favors consonantized readings of English digraphs (for example `ough -> F`
/// so `enough` and `enuff` collide on `ANF`), while the alternate key captures silent readings
/// (for example `ough -> ""` so `though` and `tho` collide on `0`).
///
/// # Returns
///
/// A `(primary, alternate)` pair of uppercase ASCII phonetic codes, or empty strings when
/// `word` contains no ASCII alphabetic characters.
#[must_use]
pub fn double_metaphone(word: &str) -> (String, String) {
    let clean: Vec<u8> = word
        .bytes()
        .filter(u8::is_ascii_alphabetic)
        .map(|b| b.to_ascii_lowercase())
        .collect();
    if clean.is_empty() {
        return (String::new(), String::new());
    }

    let mut primary = String::with_capacity(MAX_PHONETIC_LEN);
    let mut alternate = String::with_capacity(MAX_PHONETIC_LEN);
    let mut idx = consume_silent_prefix(&clean, &mut primary, &mut alternate);

    while idx < clean.len()
        && (primary.len() < MAX_PHONETIC_LEN || alternate.len() < MAX_PHONETIC_LEN)
    {
        idx += step_phonetic(&clean, idx, &mut primary, &mut alternate);
    }

    (primary, alternate)
}

fn push_code(buf: &mut String, code: &str) {
    for ch in code.chars() {
        if buf.len() >= MAX_PHONETIC_LEN {
            break;
        }
        if !buf.ends_with(ch) {
            buf.push(ch);
        }
    }
}

fn push_both(primary: &mut String, alternate: &mut String, code: &str) {
    push_code(primary, code);
    push_code(alternate, code);
}

const fn is_vowel(b: u8) -> bool {
    matches!(b, b'a' | b'e' | b'i' | b'o' | b'u' | b'y')
}

fn consume_silent_prefix(bytes: &[u8], primary: &mut String, alternate: &mut String) -> usize {
    let prefixes: &[(&[u8], &str)] = &[
        (b"kn", "N"),
        (b"gn", "N"),
        (b"pn", "N"),
        (b"wr", "R"),
        (b"ps", "S"),
        (b"wh", "W"),
    ];
    for &(prefix, code) in prefixes {
        if bytes.starts_with(prefix) {
            push_both(primary, alternate, code);
            return prefix.len();
        }
    }
    if bytes[0] == b'x' {
        push_both(primary, alternate, "S");
        return 1;
    }
    0
}

fn step_multi_char(slice: &[u8], primary: &mut String, alternate: &mut String) -> Option<usize> {
    if slice.starts_with(b"ough") || slice.starts_with(b"augh") {
        push_code(primary, "F");
        return Some(4);
    }
    if slice.starts_with(b"tion") || slice.starts_with(b"sion") || slice.starts_with(b"cion") {
        push_both(primary, alternate, "XN");
        return Some(4);
    }
    if slice.starts_with(b"igh") {
        return Some(3);
    }
    if slice.starts_with(b"dge") || slice.starts_with(b"dgi") || slice.starts_with(b"dgy") {
        push_both(primary, alternate, "J");
        return Some(3);
    }
    if slice.starts_with(b"dg") {
        push_both(primary, alternate, "J");
        return Some(2);
    }
    if slice.starts_with(b"ph") {
        push_both(primary, alternate, "F");
        return Some(2);
    }
    if slice.starts_with(b"ck") {
        push_both(primary, alternate, "K");
        return Some(2);
    }
    if slice.starts_with(b"ch") || slice.starts_with(b"sh") {
        push_both(primary, alternate, "X");
        return Some(2);
    }
    if slice.starts_with(b"th") {
        push_both(primary, alternate, "0");
        return Some(2);
    }
    None
}

fn step_phonetic(bytes: &[u8], idx: usize, primary: &mut String, alternate: &mut String) -> usize {
    let slice = &bytes[idx..];
    if let Some(consumed) = step_multi_char(slice, primary, alternate) {
        return consumed;
    }
    if slice.starts_with(b"gh") {
        let prev_is_vowel = idx > 0 && is_vowel(bytes[idx - 1]);
        if !prev_is_vowel && slice.get(2) != Some(&b't') {
            push_both(primary, alternate, "K");
        }
        return 2;
    }

    let ch = bytes[idx];
    let next = bytes.get(idx + 1).copied();
    if is_vowel(ch) {
        if idx == 0 {
            push_both(primary, alternate, "A");
        }
        return 1;
    }

    let code = match ch {
        b'b' => Some("B"),
        b'c' if matches!(next, Some(b'e' | b'i' | b'y')) => Some("S"),
        b'g' if matches!(next, Some(b'e' | b'i' | b'y')) => Some("J"),
        b'c' | b'k' | b'q' | b'g' => Some("K"),
        b'd' => Some("D"),
        b'f' | b'v' => Some("F"),
        b'h' if idx == 0 && next.is_some_and(is_vowel) => Some("H"),
        b'j' => Some("J"),
        b'l' => Some("L"),
        b'm' => Some("M"),
        b'n' => Some("N"),
        b'p' => Some("P"),
        b'r' => Some("R"),
        b's' | b'z' => Some("S"),
        b't' => Some("T"),
        b'w' if idx == 0 && next.is_some_and(is_vowel) => Some("W"),
        b'x' => Some("KS"),
        _ => None,
    };
    if let Some(sym) = code {
        push_both(primary, alternate, sym);
    }
    1
}

/// Compute Optimal String Alignment (restricted Damerau-Levenshtein) edit distance.
///
/// Uses a stack-allocated rolling DP table for inputs up to 64 Unicode scalar values and falls
/// back to heap vectors for longer strings.
///
/// # Returns
///
/// Minimum number of single-character insertions, deletions, substitutions, or adjacent
/// transpositions transforming `a` into `b`.
#[must_use]
pub fn osa_distance(a: &str, b: &str) -> usize {
    const STACK_MAX: usize = 64;
    let mut a_buf = ['\0'; STACK_MAX];
    let mut b_buf = ['\0'; STACK_MAX];
    let mut n = 0usize;
    let mut m = 0usize;
    let mut fits_stack = true;

    for ch in a.chars() {
        if n >= STACK_MAX {
            fits_stack = false;
            break;
        }
        a_buf[n] = ch;
        n += 1;
    }
    if fits_stack {
        for ch in b.chars() {
            if m >= STACK_MAX {
                fits_stack = false;
                break;
            }
            b_buf[m] = ch;
            m += 1;
        }
    }

    if fits_stack {
        return osa_distance_stack(&a_buf[..n], &b_buf[..m]);
    }
    osa_distance_heap(a, b)
}

fn osa_distance_stack(a_buf: &[char], b_buf: &[char]) -> usize {
    const STACK_MAX: usize = 64;
    let n = a_buf.len();
    let m = b_buf.len();
    if n == 0 {
        return m;
    }
    if m == 0 {
        return n;
    }
    let mut prev2 = [0u16; STACK_MAX + 1];
    let mut prev = [0u16; STACK_MAX + 1];
    let mut curr = [0u16; STACK_MAX + 1];
    for (j, cell) in prev.iter_mut().enumerate().take(m + 1) {
        *cell = j as u16;
    }
    for i in 1..=n {
        curr[0] = i as u16;
        let a_i = a_buf[i - 1];
        for j in 1..=m {
            let cost = u16::from(a_i != b_buf[j - 1]);
            let mut best = (prev[j] + 1).min(curr[j - 1] + 1).min(prev[j - 1] + cost);
            let transposed = i > 1 && j > 1 && a_i == b_buf[j - 2] && a_buf[i - 2] == b_buf[j - 1];
            if transposed {
                best = best.min(prev2[j - 2] + 1);
            }
            curr[j] = best;
        }
        std::mem::swap(&mut prev2, &mut prev);
        std::mem::swap(&mut prev, &mut curr);
    }
    usize::from(prev[m])
}

fn osa_distance_heap(a: &str, b: &str) -> usize {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    let n = a_chars.len();
    let m = b_chars.len();
    if n == 0 {
        return m;
    }
    if m == 0 {
        return n;
    }
    let cols = m + 1;
    let mut prev2 = vec![0usize; cols];
    let mut prev = (0..cols).collect::<Vec<_>>();
    let mut curr = vec![0usize; cols];
    for i in 1..=n {
        curr[0] = i;
        let a_i = a_chars[i - 1];
        for j in 1..=m {
            let cost = usize::from(a_i != b_chars[j - 1]);
            let mut best = (prev[j] + 1).min(curr[j - 1] + 1).min(prev[j - 1] + cost);
            if i > 1 && j > 1 && a_i == b_chars[j - 2] && a_chars[i - 2] == b_chars[j - 1] {
                best = best.min(prev2[j - 2] + 1);
            }
            curr[j] = best;
        }
        std::mem::swap(&mut prev2, &mut prev);
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[m]
}

const fn qwerty_coords(ch: u8) -> Option<(f64, f64)> {
    // Physical ANSI QWERTY row stagger: Q-row = 0.0, A-row = +0.25u, Z-row = +0.75u.
    match ch.to_ascii_lowercase() {
        b'q' => Some((0.0, 0.0)),
        b'w' => Some((1.0, 0.0)),
        b'e' => Some((2.0, 0.0)),
        b'r' => Some((3.0, 0.0)),
        b't' => Some((4.0, 0.0)),
        b'y' => Some((5.0, 0.0)),
        b'u' => Some((6.0, 0.0)),
        b'i' => Some((7.0, 0.0)),
        b'o' => Some((8.0, 0.0)),
        b'p' => Some((9.0, 0.0)),
        b'a' => Some((0.25, 1.0)),
        b's' => Some((1.25, 1.0)),
        b'd' => Some((2.25, 1.0)),
        b'f' => Some((3.25, 1.0)),
        b'g' => Some((4.25, 1.0)),
        b'h' => Some((5.25, 1.0)),
        b'j' => Some((6.25, 1.0)),
        b'k' => Some((7.25, 1.0)),
        b'l' => Some((8.25, 1.0)),
        b'z' => Some((0.75, 2.0)),
        b'x' => Some((1.75, 2.0)),
        b'c' => Some((2.75, 2.0)),
        b'v' => Some((3.75, 2.0)),
        b'b' => Some((4.75, 2.0)),
        b'n' => Some((5.75, 2.0)),
        b'm' => Some((6.75, 2.0)),
        _ => None,
    }
}

fn qwerty_sub_cost(a: u8, b: u8) -> f64 {
    let al = a.to_ascii_lowercase();
    let bl = b.to_ascii_lowercase();
    if al == bl {
        return 0.0;
    }
    match (qwerty_coords(al), qwerty_coords(bl)) {
        (Some((x1, y1)), Some((x2, y2))) => {
            let dist = (x1 - x2).hypot(y1 - y2);
            if dist <= 1.25 {
                0.40
            } else if dist <= 2.25 {
                0.70
            } else {
                1.0
            }
        }
        _ => 1.0,
    }
}

/// Compute alignment-aware QWERTY-weighted Optimal String Alignment (OSA) edit distance.
///
/// Uses physical ANSI row stagger so adjacent-key substitutions cost `0.40`, near-key
/// substitutions cost `0.70`, adjacent transpositions cost `0.55`, doubled-letter
/// insertions/deletions cost `0.85`, and unrelated edits cost `1.0`. Because weights are
/// evaluated inside DP alignment, insertions and deletions do not misalign trailing letters.
#[must_use]
pub fn qwerty_osa_distance(query: &str, candidate: &str) -> f64 {
    let qb = query.as_bytes();
    let cb = candidate.as_bytes();
    let n = qb.len();
    let m = cb.len();
    if n == 0 {
        return m as f64;
    }
    if m == 0 {
        return n as f64;
    }

    let cols = m + 1;
    let mut prev2 = vec![0.0f64; cols];
    let mut prev: Vec<f64> = (0..cols).map(|j| j as f64).collect();
    let mut curr = vec![0.0f64; cols];

    for i in 1..=n {
        curr[0] = i as f64;
        let a_i = qb[i - 1].to_ascii_lowercase();
        let a_prev = (i > 1).then(|| qb[i - 2].to_ascii_lowercase());
        for j in 1..=m {
            let b_j = cb[j - 1].to_ascii_lowercase();
            let b_prev = (j > 1).then(|| cb[j - 2].to_ascii_lowercase());

            let del_cost = if a_prev == Some(a_i) { 0.85 } else { 1.0 };
            let ins_cost = if b_prev == Some(b_j) { 0.85 } else { 1.0 };
            let sub_cost = qwerty_sub_cost(a_i, b_j);

            let mut best = (prev[j] + del_cost)
                .min(curr[j - 1] + ins_cost)
                .min(prev[j - 1] + sub_cost);
            if i > 1
                && j > 1
                && a_i == cb[j - 2].to_ascii_lowercase()
                && qb[i - 2].to_ascii_lowercase() == b_j
            {
                best = best.min(prev2[j - 2] + 0.55);
            }
            curr[j] = best;
        }
        std::mem::swap(&mut prev2, &mut prev);
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[m]
}

/// Compute an alignment-aware normalized QWERTY keyboard penalty in `[0.0, 1.0]`.
///
/// Defined as `qwerty_osa_distance(query, candidate) / osa_distance(query, candidate)` so
/// adjacent-key slips yield `~0.40`, transpositions yield `~0.55`, and distant substitutions
/// approach `1.0`, without false misalignment on insertions or deletions.
#[must_use]
pub fn qwerty_adj_penalty(query: &str, candidate: &str) -> f64 {
    let ed = osa_distance(query, candidate);
    if ed == 0 {
        return 0.0;
    }
    (qwerty_osa_distance(query, candidate) / (ed as f64)).clamp(0.0, 1.0)
}

/// Apply the letter-casing style of `query` (`UPPER`, `Title`, or `lower`) onto `candidate`.
///
/// # Returns
///
/// A newly allocated string with `query`'s casing style preserved.
#[must_use]
pub fn preserve_query_casing(query: &str, candidate: &str) -> String {
    let alpha_count = query.chars().filter(|c| c.is_alphabetic()).count();
    let all_upper = alpha_count >= 2
        && query
            .chars()
            .filter(|c| c.is_alphabetic())
            .all(char::is_uppercase);
    if all_upper {
        return candidate.to_uppercase();
    }
    if query.chars().next().is_some_and(char::is_uppercase) {
        let mut chars = candidate.chars();
        return match chars.next() {
            Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
            None => String::new(),
        };
    }
    candidate.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phonetic_pairs_collide_or_stay_close() {
        let (e1, _) = double_metaphone("enuff");
        let (e2, _) = double_metaphone("enough");
        assert_eq!(e1, e2);

        let (k1, _) = double_metaphone("nolidge");
        let (k2, _) = double_metaphone("knowledge");
        assert_eq!(k1, k2);

        let (p1, _) = double_metaphone("fisiks");
        let (p2, _) = double_metaphone("physics");
        assert_eq!(p1, p2);

        let (f1, _) = double_metaphone("fantom");
        let (f2, _) = double_metaphone("phantom");
        assert_eq!(f1, f2);

        let (t1, _) = double_metaphone("tho");
        let (_, t2_alt) = double_metaphone("though");
        assert_eq!(t1, t2_alt);

        let (a1, _) = double_metaphone("altunititives");
        let (a2, _) = double_metaphone("alternatives");
        assert!(osa_distance(&a1, &a2) <= 2, "{a1} vs {a2}");
    }

    #[test]
    fn qwerty_adjacent_keys_penalized_less_than_distant() {
        let near = qwerty_adj_penalty("teh", "teg");
        let far = qwerty_adj_penalty("teh", "teq");
        assert!(near < far, "near={near} far={far}");
        assert!((qwerty_osa_distance("teh", "teg") - 0.40).abs() < 1e-6);
        assert!((qwerty_osa_distance("teh", "teq") - 1.00).abs() < 1e-6);
    }

    #[test]
    fn qwerty_osa_handles_stagger_transpositions_and_insertions_without_misalignment() {
        // Physical ANSI stagger: `f` (3.25, 1.0) and `v` (3.75, 2.0) -> dist 1.12 <= 1.25 -> 0.40
        assert!((qwerty_osa_distance("fast", "vast") - 0.40).abs() < 1e-6);
        // Adjacent transposition: `teh` -> `the` costs 0.55
        assert!((qwerty_osa_distance("teh", "the") - 0.55).abs() < 1e-6);
        // Doubled-letter omission does not misalign trailing letters
        let doubled = qwerty_osa_distance("accomodate", "accommodate");
        assert!((doubled - 0.85).abs() < 1e-6, "doubled={doubled}");
        // Combined omission + adjacent slip (`s` for `a`) beats omission + distant slip (`p` for `a`)
        let omit_plus_adj = qwerty_osa_distance("accomodste", "accommodate");
        let omit_plus_far = qwerty_osa_distance("accomodpte", "accommodate");
        assert!(
            omit_plus_adj < omit_plus_far,
            "omit_plus_adj={omit_plus_adj} omit_plus_far={omit_plus_far}"
        );
    }

    #[test]
    fn casing_preservation_handles_all_three_styles() {
        assert_eq!(preserve_query_casing("ENUFF", "enough"), "ENOUGH");
        assert_eq!(preserve_query_casing("Enuff", "enough"), "Enough");
        assert_eq!(preserve_query_casing("enuff", "enough"), "enough");
    }
}
