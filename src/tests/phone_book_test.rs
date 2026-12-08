// src/tests/phone_book_test.rs
use crate::constants::MAX_PHONE_LENGTH;
use crate::phone_book::{MAX_PHONE_COUNT, PhoneBook, numbers_match};

#[test]
fn test_phone_book_adds_and_retrieves_numbers() {
    let mut book = PhoneBook::new();
    assert!(book.is_empty());
    assert_eq!(book.len(), 0);

    book.add_number("+905551112233").unwrap();
    book.add_number("+905554445566").unwrap();

    assert_eq!(book.len(), 2);
    assert!(!book.is_empty());
    assert_eq!(book.get_first(), Some("+905551112233"));
    assert_eq!(book.get(1), Some("+905554445566"));
    assert_eq!(book.get(2), None);
    assert!(book.contains("+905551112233"));

    let collected: Vec<&str> = book.iter().collect();
    assert_eq!(collected, vec!["+905551112233", "+905554445566"]);

    book.clear();
    assert!(book.is_empty());
    assert_eq!(book.get_first(), None);
}

#[test]
fn test_phone_book_rejects_duplicates_and_too_long_numbers() {
    let mut book = PhoneBook::new();
    let too_long = "1".repeat(MAX_PHONE_LENGTH);

    book.add_number("12345").unwrap();
    book.add_number("+79211234567").unwrap();

    assert_eq!(book.add_number("12345"), Err("Phone number already exists"));
    assert_eq!(book.add_number("89211234567"), Err("Phone number already exists"));
    assert!(book.contains("89211234567"));
    assert_eq!(book.add_number(&too_long), Err("Phone number too long"));
    assert_eq!(book.add_number("   "), Err("Empty phone number"));
}

#[test]
fn test_phone_book_stops_accepting_numbers_when_full() {
    let mut book = PhoneBook::new();
    assert_eq!(MAX_PHONE_COUNT, 16);

    for i in 0..MAX_PHONE_COUNT {
        book.add_number(&format!("55500{:02}", i)).unwrap();
    }

    assert_eq!(book.len(), MAX_PHONE_COUNT);
    assert_eq!(book.add_number("5559999"), Err("Phone book full"));
}

#[test]
fn test_numbers_match_handles_gsm_formats() {
    assert!(numbers_match("+79211234567", "+79211234567"));
    assert!(numbers_match("+79211234567", "89211234567"));
    assert!(numbers_match("79211234567", "+7 (921) 123-45-67"));
    assert!(!numbers_match("+79211234567", "+79211234568"));
    assert!(numbers_match("+998", "+998"));
    assert!(!numbers_match("+998", "+999"));
    assert!(!numbers_match("", "+79211234567"));
}
