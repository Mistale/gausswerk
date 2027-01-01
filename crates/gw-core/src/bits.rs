//! Sets of splats or faces as bits: item `i`'s is bit `i % 32` of word `i / 32`.

/// Whether `i` is in the set `words`; what's past its end isn't.
pub fn bit(words: &[u32], i: usize) -> bool {
    words.get(i / 32).is_some_and(|w| w & (1 << (i % 32)) != 0)
}

/// The set of those of `0..len` that `on` holds for.
pub fn words_where(len: usize, on: impl Fn(usize) -> bool) -> Vec<u32> {
    let mut words = vec![0; len.div_ceil(32)];
    for i in (0..len).filter(|&i| on(i)) {
        words[i / 32] |= 1 << (i % 32);
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_hold_what_was_asked_for() {
        let on = |i: usize| i.is_multiple_of(5) && i != 30;
        let words = words_where(40, on);
        assert_eq!(words.len(), 2);
        assert!((0..100).all(|i| bit(&words, i) == (i < 40 && on(i))));
        assert!(words_where(0, |_| true).is_empty());
    }
}
