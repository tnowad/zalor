//! Phone numbers and bank account numbers in recognised text. (Links are found by the app's own
//! link finder.) Only a guess to offer an action: the user sees the number before anything
//! uses it.

/// The most of each kind offered.
const MOST: usize = 10;

/// Words that say a line (or the one after it) is about a bank account.
const BANK_WORDS: [&str; 18] = [
    "stk",
    "số tài khoản",
    "so tai khoan",
    "số tk",
    "tài khoản",
    "account",
    "a/c",
    "ngân hàng",
    "bank",
    "vietcombank",
    "techcombank",
    "vietinbank",
    "bidv",
    "agribank",
    "mbbank",
    "vpbank",
    "tpbank",
    "sacombank",
];

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Numbers {
    /// Vietnamese or international phone numbers, digits and a leading `+` only.
    pub phones: Vec<String>,
    /// Digits only.
    pub accounts: Vec<String>,
}

zalo_redact::redacted_debug!(
    struct Numbers {}
);

/// Whether `number` (with a leading `+` when written) is a phone number: `0` and 9 digits (a
/// landline `02` and 9), `+84` and 9 or 10, or another `+` number of 8 to 15.
fn phone(number: &str) -> bool {
    let len = |n: &str| n.len();
    match number.strip_prefix('+') {
        Some(rest) if rest.starts_with("84") => (11..=12).contains(&len(rest)),
        Some(rest) => (8..=15).contains(&len(rest)),
        None if number.starts_with("02") => number.len() == 11,
        None => number.len() == 10 && number.starts_with('0') && !number.starts_with("00"),
    }
}

/// Runs of digits in `line`, the spaces, dots and hyphens inside them dropped.
fn runs(line: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut run = String::new();
    let mut gap = 0;
    let mut chars = line.chars().peekable();
    let mut before = ' ';
    while let Some(c) = chars.next() {
        if c.is_ascii_digit() {
            run.push(c);
            gap = 0;
        } else if c == '+' && run.is_empty() && chars.peek().is_some_and(char::is_ascii_digit) {
            run.push(c);
        } else if matches!(c, ' ' | '.' | '-') && !run.is_empty() && gap == 0 && before != c {
            gap = 1;
        } else if matches!(c, '(' | ')') && !run.is_empty() {
            gap = 0;
        } else if !run.is_empty() {
            found.push(std::mem::take(&mut run));
            gap = 0;
        }
        before = c;
    }
    if !run.is_empty() {
        found.push(run);
    }
    found
}

/// The numbers in `text`, each once, in order.
pub fn numbers(text: &str) -> Numbers {
    let mut out = Numbers::default();
    let mut about_bank = false;
    let push = |list: &mut Vec<String>, n: String| {
        if list.len() < MOST && !list.contains(&n) {
            list.push(n);
        }
    };
    for line in text.lines() {
        let lower = line.to_lowercase();
        let here = BANK_WORDS.iter().any(|w| lower.contains(w));
        let before = out.accounts.len();
        for run in runs(line) {
            let digits = run.trim_start_matches('+');
            if (here || about_bank) && !run.starts_with('+') && (6..=19).contains(&digits.len()) {
                push(&mut out.accounts, run);
            } else if phone(&run) {
                push(&mut out.phones, run);
            }
        }
        // A label alone on its line ("STK") speaks of the next one.
        about_bank = here && out.accounts.len() == before;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phones_and_accounts_are_told_apart() {
        let found = numbers(
            "Liên hệ: 0912 345 678 hoặc +84 (28) 3822.1234\n\
             Ngân hàng Vietcombank\n\
             0071 0012 34567\n\
             STK: 19036123456789 (MB)\n\
             Tổng cộng 1.250.000 đ ngày 25/12/2026, mã 123456789012",
        );
        assert_eq!(found.phones, ["0912345678", "+842838221234"]);
        assert_eq!(found.accounts, ["0071001234567", "19036123456789"]);
    }

    #[test]
    fn any_text_is_read_without_panic() {
        for text in [
            "",
            "+",
            "+++ 1",
            "0-0-0",
            "\u{202e}0912345678",
            &"9".repeat(10_000),
        ] {
            let _ = numbers(text);
        }
        let many: String = (0..100)
            .map(|i| (90_000_000 + i).to_string())
            .fold(String::new(), |all, n| all + "09" + &n + "\n");
        assert_eq!(numbers(&many).phones.len(), MOST);
    }
}
