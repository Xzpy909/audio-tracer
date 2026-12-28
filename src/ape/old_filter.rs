//! The filters from version 3.80 to 3.92. They work on a whole channel of a packet.

/// Turns the numbers of a channel into samples. `level` goes from 1 to 4.
pub(super) fn apply(channel: &mut [i32], level: u16, version: u16) {
    match level {
        1 => apply_fast(channel),
        2 if channel.len() >= 8 => finish(channel, 4, 10),
        3 if channel.len() >= 20 => {
            apply_16(channel);
            finish(channel, 16, 10);
        }
        4 if version < 3830 && channel.len() >= 134 => {
            apply_long::<128>(channel, 11);
            finish(channel, 128, 10);
        }
        4 if version >= 3830 && channel.len() >= 262 => {
            apply_8(channel, 256);
            apply_long::<256>(channel, 12);
            finish(channel, 256, 11);
        }
        // Short packets are stored as they are.
        _ => {}
    }
}

/// 1 for a negative number, and -1 for all others.
#[inline]
fn opposite_sign(value: i32) -> i32 {
    if value < 0 {
        1
    } else {
        -1
    }
}

fn apply_fast(channel: &mut [i32]) {
    let [first, second, rest @ ..] = channel else { return };
    let (mut before, mut last) = (*first, *second);
    let mut sum = *second;
    let mut weight = 375i32;
    for value in rest {
        let line = last.wrapping_mul(2).wrapping_sub(before);
        let sample = value.wrapping_add(line.wrapping_mul(weight) >> 9);
        weight += if *value ^ line > 0 { 1 } else { -1 };
        (before, last) = (last, sample);
        sum = sum.wrapping_add(sample);
        *value = sum;
    }
}

/// The filter with 8 weights. Unlike the others, it guesses from what was stored.
fn apply_8(channel: &mut [i32], start: usize) {
    let mut weights = [0i32; 8];
    let mut history = [0i32; 8];
    for value in &mut channel[start..] {
        let stored = *value;
        let sum = guess(&mut weights, &history, stored);
        history.copy_within(..7, 1);
        history[0] = stored;
        *value = stored.wrapping_sub(sum >> 9);
    }
}

fn apply_16(channel: &mut [i32]) {
    let mut weights = [0i32; 16];
    for i in 16..channel.len() {
        let (before, rest) = channel.split_at_mut(i);
        let sum = guess(&mut weights, before[i - 16..].try_into().unwrap(), rest[0]);
        rest[0] = rest[0].wrapping_sub(sum >> 9);
    }
}

/// Sums up the samples times their weight, and then makes the weights better.
#[inline]
fn guess<const N: usize>(weights: &mut [i32; N], samples: &[i32; N], value: i32) -> i32 {
    let mut sum = 0i32;
    let sign = value.signum();
    for (weight, &sample) in weights.iter_mut().zip(samples) {
        sum = sum.wrapping_add(sample.wrapping_mul(*weight));
        *weight += sign * opposite_sign(sample);
    }
    sum
}

/// The long filter. It only sees the low 16 bits of the samples.
fn apply_long<const N: usize>(channel: &mut [i32], shift: u32) {
    let mut weights = [0i16; N];
    let mut low: Vec<i16> = channel.iter().map(|&sample| sample as i16).collect();
    let mut steps: Vec<i16> = channel.iter().map(|&s| opposite_sign(s) as i16).collect();
    for i in N..channel.len() {
        let value = channel[i];
        let sign = value.signum() as i16;
        let mut sum = 0i32;
        let history = low[i - N..i].iter().zip(&steps[i - N..i]);
        for (weight, (&sample, &step)) in weights.iter_mut().zip(history) {
            sum = sum.wrapping_add(i32::from(sample) * i32::from(*weight));
            *weight = weight.wrapping_add(sign * step);
        }
        let sample = value.wrapping_sub(sum >> shift);
        channel[i] = sample;
        (low[i], steps[i]) = (sample as i16, opposite_sign(sample) as i16);
    }
}

/// The last filters, which all levels but the first one share. The first `start` numbers only need
/// to be summed up.
fn finish(channel: &mut [i32], start: usize, shift: u32) {
    let mul = |a: i32, b: i32| a.wrapping_mul(b);
    let (first, rest) = channel.split_at_mut(start);
    let [.., c, b, a] = *first else { return };
    // Three guesses from the last samples
    let mut near = [curve(a, b, c), a.wrapping_sub(b) << 1, a];
    let mut near_weights = [64i32, 115, 64];
    let mut before = b;
    // Two guesses from the samples of the next step
    let mut line = a.wrapping_mul(2).wrapping_sub(b);
    let mut last = a;
    let (mut line_weight, mut last_weight) = (740i32, 0i32);
    let mut sum = 0i32;
    for sample in first {
        sum = sum.wrapping_add(*sample);
        *sample = sum;
    }

    for value in rest {
        let guess =
            near.iter().zip(near_weights).fold(0i32, |s, (&a, b)| s.wrapping_add(mul(a, b)));
        let sample = value.wrapping_add(guess >> 11);
        let sign = value.signum();
        for ((weight, &source), step) in near_weights.iter_mut().zip(&near).zip([1, 4, 4]) {
            *weight -= sign * step * opposite_sign(source);
        }
        let newest = near[2];
        near = [curve(sample, newest, before), sample.wrapping_sub(newest) << 1, sample];
        before = newest;

        let guess = mul(line, line_weight).wrapping_sub(mul(last, last_weight));
        let next = sample.wrapping_add(guess >> shift);
        let sign = sample.signum();
        line_weight -= sign * 2 * opposite_sign(line);
        last_weight += sign * opposite_sign(last);
        line = next.wrapping_mul(2).wrapping_sub(last);
        last = next;

        sum = next.wrapping_add(mul(sum, 31) >> 5);
        *value = sum;
    }
}

/// The newest sample comes first.
#[inline]
fn curve(a: i32, b: i32, c: i32) -> i32 {
    a.wrapping_add(c.wrapping_sub(b) << 3)
}
