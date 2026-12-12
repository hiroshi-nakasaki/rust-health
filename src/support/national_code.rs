//! Iranian national code (کد ملی) validation.
//!
//! A national code is a 10-digit string whose last digit is a check digit:
//! multiply the first nine digits, from the left, by 10, 9, 8, 7, 6, 5, 4,
//! 3 and 2, add the products, and take the remainder modulo 11. If the
//! remainder is 0 or 1, the tenth digit must equal it; otherwise it must
//! equal 11 minus the remainder. Codes with all ten digits the same
//! (e.g. `0000000000`) are rejected.
//!
//! Deliberate decisions, open to revisit:
//! - Persian digits (۰-۹) and Arabic-Indic digits (٠-٩) are normalized to
//!   ASCII before checking; anything else non-numeric makes the code
//!   invalid.
//! - No zero-padding: an 8- or 9-digit input is rejected, not padded to
//!   10. Padding would silently guess a different person's code; the
//!   login form must tell the user the code needs exactly 10 digits.
//! - The check digit proves only that the digits are self-consistent —
//!   it cannot confirm the code belongs to a real person.

/// Convert Persian and Arabic-Indic digits to ASCII and trim surrounding
/// whitespace. Any other character is left untouched, so validation
/// rejects it.
pub fn normalize_national_code(input: &str) -> String {
    input
        .trim()
        .chars()
        .map(|c| match c {
            '۰'..='۹' => char::from_u32('0' as u32 + (c as u32 - '۰' as u32)).unwrap_or(c),
            '٠'..='٩' => char::from_u32('0' as u32 + (c as u32 - '٠' as u32)).unwrap_or(c),
            other => other,
        })
        .collect()
}

/// Expected check digit for the first nine digits of a national code.
fn expected_check_digit(first_nine: &[u32; 9]) -> u32 {
    let sum: u32 = first_nine
        .iter()
        .enumerate()
        .map(|(i, digit)| digit * (10 - i as u32))
        .sum();
    let remainder = sum % 11;
    if remainder < 2 { remainder } else { 11 - remainder }
}

/// Whether `input` is a valid national code after normalization.
pub fn is_valid_national_code(input: &str) -> bool {
    let code = normalize_national_code(input);
    if code.len() != 10 || !code.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    let digits: Vec<u32> = code.bytes().map(|b| (b - b'0') as u32).collect();
    if digits.iter().all(|&digit| digit == digits[0]) {
        return false;
    }
    let mut first_nine = [0u32; 9];
    first_nine.copy_from_slice(&digits[..9]);
    digits[9] == expected_check_digit(&first_nine)
}

/// Mask a national code for API responses (ADR-3): the first three
/// and last two digits stay visible, the middle five are stars —
/// `0012345679` becomes `001*****79`, the h-dashboard `/me` shape
/// (#2137). The full code never leaves the server in a response.
/// Input is the stored ASCII form; anything that is not exactly
/// 10 characters masks to all stars rather than leaking a prefix.
pub fn mask_national_code(code: &str) -> String {
    if code.len() != 10 || !code.is_ascii() {
        return "**********".to_string();
    }
    format!("{}*****{}", &code[..3], &code[8..])
}

/// Build a valid 10-digit code from a 9-digit prefix, for factories and
/// seeds. `prefix` is zero-padded on the left to nine digits.
pub fn with_check_digit(prefix: u32) -> String {
    debug_assert!(prefix <= 999_999_999);
    let first_nine_str = format!("{prefix:09}");
    let digits: Vec<u32> = first_nine_str.bytes().map(|b| (b - b'0') as u32).collect();
    let mut first_nine = [0u32; 9];
    first_nine.copy_from_slice(&digits);
    format!("{first_nine_str}{}", expected_check_digit(&first_nine))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_valid_codes_pass() {
        // 0012345679: 0*10+0*9+1*8+2*7+3*6+4*5+5*4+6*3+7*2 = 112,
        // 112 % 11 = 2, so the check digit is 11 - 2 = 9.
        assert!(is_valid_national_code("0012345679"));
        // 7731689956: weighted sum 313, 313 % 11 = 5, check digit 11 - 5 = 6.
        assert!(is_valid_national_code("7731689956"));
        // 0499370899: weighted sum 266, 266 % 11 = 2, check digit 9.
        assert!(is_valid_national_code("0499370899"));
        // 4400176142: third h-dashboard `UsersTableSeeder` account (شهاب
        // عباسی). Weighted sum 152, 152 % 11 = 9, check digit 11 - 9 = 2.
        // The seeder used to carry 4400176143 (wrong check digit); it was
        // corrected to this code in h-dashboard.
        assert!(is_valid_national_code("4400176142"));
    }

    #[test]
    fn persian_and_arabic_digits_are_normalized() {
        assert!(is_valid_national_code("۰۰۱۲۳۴۵۶۷۹"));
        assert!(is_valid_national_code("٠٠١٢٣٤٥٦٧٩"));
        assert_eq!(normalize_national_code(" ۱۲۳ "), "123");
    }

    #[test]
    fn invalid_codes_fail() {
        assert!(!is_valid_national_code("1111111111"));
        assert!(!is_valid_national_code("0000000000"));
        assert!(!is_valid_national_code("0012345678")); // wrong check digit
        // 4400176143: the old third h-dashboard seeder code — weighted sum
        // 152, 152 % 11 = 9, so the check digit must be 2, not 3.
        assert!(!is_valid_national_code("4400176143"));
        assert!(!is_valid_national_code("123456789")); // 9 digits, no padding
        assert!(!is_valid_national_code("001234567")); // 9 digits
        assert!(!is_valid_national_code("00123456790")); // 11 digits
        assert!(!is_valid_national_code("001234567a"));
        assert!(!is_valid_national_code(""));
    }

    #[test]
    fn masking_keeps_first_three_and_last_two() {
        assert_eq!(mask_national_code("0012345679"), "001*****79");
        assert_eq!(mask_national_code("7731689956"), "773*****56");
        // Malformed input leaks nothing.
        assert_eq!(mask_national_code("123"), "**********");
        assert_eq!(mask_national_code(""), "**********");
    }

    #[test]
    fn generated_codes_are_valid() {
        for prefix in [1, 123456789, 987654321] {
            let code = with_check_digit(prefix);
            assert_eq!(code.len(), 10);
            assert!(is_valid_national_code(&code), "{code}");
        }
        // Prefix 0 builds 0000000000, which the all-same-digits rule
        // rejects by design — factories use a 9-digit range, so this
        // cannot occur there.
        assert!(!is_valid_national_code(&with_check_digit(0)));
    }
}
