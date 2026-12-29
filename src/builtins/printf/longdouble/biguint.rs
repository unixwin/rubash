use std::cmp::Ordering;

// ================= minimal unsigned big integer (base 2^64) =================

#[derive(Clone, Default)]
pub(super) struct BigUint {
    limbs: Vec<u64>,
}

impl BigUint {
    pub(super) fn zero() -> Self {
        Self { limbs: Vec::new() }
    }

    pub(super) fn from_u64(v: u64) -> Self {
        if v == 0 {
            Self::zero()
        } else {
            Self { limbs: vec![v] }
        }
    }

    pub(super) fn is_zero(&self) -> bool {
        self.limbs.is_empty()
    }

    pub(super) fn is_one(&self) -> bool {
        self.limbs.len() == 1 && self.limbs[0] == 1
    }

    pub(super) fn normalize(&mut self) {
        while self.limbs.last() == Some(&0) {
            self.limbs.pop();
        }
    }

    pub(super) fn bit_len(&self) -> usize {
        match self.limbs.last() {
            None => 0,
            Some(&top) => (self.limbs.len() - 1) * 64 + (64 - top.leading_zeros() as usize),
        }
    }

    pub(super) fn cmp(&self, other: &Self) -> Ordering {
        if self.limbs.len() != other.limbs.len() {
            return self.limbs.len().cmp(&other.limbs.len());
        }
        for (a, b) in self.limbs.iter().rev().zip(other.limbs.iter().rev()) {
            if a != b {
                return a.cmp(b);
            }
        }
        Ordering::Equal
    }

    pub(super) fn add_small(&mut self, mut a: u64) {
        let mut i = 0;
        while a != 0 {
            if i == self.limbs.len() {
                self.limbs.push(0);
            }
            let (sum, carry) = self.limbs[i].overflowing_add(a);
            self.limbs[i] = sum;
            a = carry as u64;
            i += 1;
        }
    }

    pub(super) fn mul_small(&mut self, m: u32) {
        if m == 1 || self.is_zero() {
            return;
        }
        if m == 0 {
            self.limbs.clear();
            return;
        }
        let mut carry: u64 = 0;
        for limb in self.limbs.iter_mut() {
            let cur = (*limb as u128) * (m as u128) + carry as u128;
            *limb = cur as u64;
            carry = (cur >> 64) as u64;
        }
        if carry != 0 {
            self.limbs.push(carry);
        }
    }

    pub(super) fn bit(&self, i: usize) -> bool {
        (self.limbs.get(i / 64).copied().unwrap_or(0) >> (i % 64)) & 1 == 1
    }

    pub(super) fn set_bit(&mut self, i: usize) {
        let word = i / 64;
        if self.limbs.len() <= word {
            self.limbs.resize(word + 1, 0);
        }
        self.limbs[word] |= 1 << (i % 64);
    }

    pub(super) fn shl(&mut self, bits: usize) {
        if self.is_zero() || bits == 0 {
            return;
        }
        let words = bits / 64;
        let rem = bits % 64;
        if words > 0 {
            let mut shifted = vec![0u64; words];
            shifted.append(&mut self.limbs);
            self.limbs = shifted;
        }
        if rem > 0 {
            let mut carry = 0u64;
            for limb in self.limbs.iter_mut() {
                let next = *limb >> (64 - rem);
                *limb = (*limb << rem) | carry;
                carry = next;
            }
            if carry != 0 {
                self.limbs.push(carry);
            }
        }
    }

    pub(super) fn sub_assign(&mut self, other: &Self) {
        // Requires `self >= other`.
        let mut borrow: i128 = 0;
        for i in 0..self.limbs.len() {
            let subtrahend = other.limbs.get(i).copied().unwrap_or(0) as i128 + borrow;
            let minuend = self.limbs[i] as i128;
            self.limbs[i] = minuend.wrapping_sub(subtrahend) as u64;
            borrow = if minuend < subtrahend { 1 } else { 0 };
        }
        debug_assert!(borrow == 0);
        self.normalize();
    }

    /// Restoring binary long division; `divisor` must be non-zero.
    pub(super) fn divmod(&self, divisor: &Self) -> (Self, Self) {
        if divisor.is_one() {
            return (self.clone(), Self::zero());
        }
        if self.cmp(divisor) == Ordering::Less {
            return (Self::zero(), self.clone());
        }
        let width = self.bit_len();
        let mut quotient = Self::zero();
        let mut remainder = Self::zero();
        for i in (0..width).rev() {
            remainder.shl(1);
            if self.bit(i) {
                remainder.add_small(1);
            }
            if remainder.cmp(divisor) != Ordering::Less {
                remainder.sub_assign(divisor);
                quotient.set_bit(i);
            }
        }
        (quotient, remainder)
    }

    /// Divide in place by a small `divisor` (< 2^32), returning the remainder.
    pub(super) fn divmod_small(&mut self, divisor: u32) -> u32 {
        let mut rem: u64 = 0;
        for limb in self.limbs.iter_mut().rev() {
            let cur = ((rem as u128) << 64) | (*limb as u128);
            *limb = (cur / divisor as u128) as u64;
            rem = (cur % divisor as u128) as u64;
        }
        self.normalize();
        rem as u32
    }

    pub(super) fn low_u64(&self) -> u64 {
        self.limbs.first().copied().unwrap_or(0)
    }

    /// `(self >> bits) mod 2^64`.
    pub(super) fn shr_to_u64(&self, bits: usize) -> u64 {
        let word = bits / 64;
        let rem = bits % 64;
        let low = self.limbs.get(word).copied().unwrap_or(0) >> rem;
        if rem == 0 {
            return low;
        }
        low | (self.limbs.get(word + 1).copied().unwrap_or(0) << (64 - rem))
    }

    /// Keep only the low `bits` bits.
    pub(super) fn mask_low(&mut self, bits: usize) {
        let keep = bits / 64;
        let rem = bits % 64;
        if rem > 0 {
            if self.limbs.len() > keep {
                self.limbs[keep] &= (1u64 << rem) - 1;
                self.limbs.truncate(keep + 1);
            }
        } else {
            self.limbs.truncate(keep);
        }
        self.normalize();
    }

    pub(super) fn to_decimal_string(&self) -> String {
        if self.is_zero() {
            return "0".to_string();
        }
        let mut work = self.clone();
        let mut chunks: Vec<u32> = Vec::new();
        while !work.is_zero() {
            chunks.push(work.divmod_small(1_000_000_000));
        }
        let Some(first) = chunks.pop() else {
            return "0".to_string();
        };
        let mut out = first.to_string();
        while let Some(chunk) = chunks.pop() {
            out.push_str(&format!("{chunk:09}"));
        }
        out
    }
}
