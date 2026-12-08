// /src/phone_book.rs
use heapless::String;
use crate::constants::MAX_PHONE_LENGTH;

pub const MAX_PHONE_COUNT: usize = 16;

/// Compares two phone numbers with GSM normalization:
/// - exact trimmed match always succeeds;
/// - if both contain at least 10 ASCII digits, compares the last 10 digits
///   (so `+79211234567` and `89211234567` match).
pub fn numbers_match(a: &str, b: &str) -> bool {
    let a = a.trim();
    let b = b.trim();
    if a.is_empty() || b.is_empty() {
        return false;
    }
    if a == b {
        return true;
    }

    let mut a_digits = [0u8; 32];
    let mut a_len = 0usize;
    for byte in a.bytes() {
        if byte.is_ascii_digit() && a_len < a_digits.len() {
            a_digits[a_len] = byte;
            a_len += 1;
        }
    }

    let mut b_digits = [0u8; 32];
    let mut b_len = 0usize;
    for byte in b.bytes() {
        if byte.is_ascii_digit() && b_len < b_digits.len() {
            b_digits[b_len] = byte;
            b_len += 1;
        }
    }

    if a_len >= 10 && b_len >= 10 {
        a_digits[a_len - 10..a_len] == b_digits[b_len - 10..b_len]
    } else {
        false
    }
}

pub struct PhoneBook {
    phones: [Option<String<MAX_PHONE_LENGTH>>; MAX_PHONE_COUNT],
    count: usize,
}

impl PhoneBook {
    pub const fn new() -> Self {
        Self {
            phones: [const { None }; MAX_PHONE_COUNT],
            count: 0,
        }
    }

    pub fn clear(&mut self) {
        for slot in &mut self.phones {
            *slot = None;
        }
        self.count = 0;
    }

    pub fn len(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    pub fn get(&self, idx: usize) -> Option<&str> {
        self.phones.get(idx).and_then(|opt| opt.as_deref())
    }

    pub fn iter(&self) -> impl Iterator<Item = &str> {
        self.phones[..self.count].iter().flatten().map(|s| s.as_str())
    }

    pub fn add_number(&mut self, number: &str) -> Result<(), &'static str> {
        let trimmed = number.trim();
        if trimmed.is_empty() {
            return Err("Empty phone number");
        }
        if self.count >= MAX_PHONE_COUNT {
            return Err("Phone book full");
        }
        if trimmed.len() >= MAX_PHONE_LENGTH {
            return Err("Phone number too long");
        }
        if self.contains(trimmed) {
            return Err("Phone number already exists");
        }

        let mut s: String<MAX_PHONE_LENGTH> = String::new();
        if s.push_str(trimmed).is_err() {
            return Err("Failed to add number");
        }

        self.phones[self.count] = Some(s);
        self.count += 1;
        Ok(())
    }

    pub fn get_first(&self) -> Option<&str> {
        self.get(0)
    }

    pub fn contains(&self, number: &str) -> bool {
        self.iter().any(|entry| numbers_match(entry, number))
    }
}

impl Default for PhoneBook {
    fn default() -> Self {
        Self::new()
    }
}
