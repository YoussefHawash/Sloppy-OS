#[derive(Debug, PartialEq, Eq)]
pub(super) enum Action {
    Timer(u64),
    CancelTimer,
    Brightness(i32),
    AdjustBrightness(i32),
    Open(&'static str),
    Notes,
}

pub(super) fn parse(transcript: &str) -> Option<Action> {
    let normalized = transcript
        .trim()
        .trim_end_matches(['.', '!', '?'])
        .to_ascii_lowercase();
    let words: Vec<_> = normalized.split_whitespace().collect();
    let words = words.strip_suffix(&["please"]).unwrap_or(&words);
    let words = words.strip_prefix(&["please"]).unwrap_or(words);
    match words {
        ["cancel", "timer"] | ["cancel", "the", "timer"] => Some(Action::CancelTimer),
        ["open", "notes"] | ["open", "my", "notes"] => Some(Action::Notes),
        ["open", "settings"] => Some(Action::Open("settings")),
        ["open", "spotify"] => Some(Action::Open("spotify")),
        ["go", "home"] => Some(Action::Open("home")),
        ["dim", "screen"] | ["dim", "the", "screen"] => Some(Action::AdjustBrightness(-20)),
        ["brighten", "screen"] | ["brighten", "the", "screen"] => {
            Some(Action::AdjustBrightness(20))
        }
        ["set", "brightness", "to", amount @ .., "percent"] => {
            let percent = number(amount)?;
            (percent <= 100).then_some(Action::Brightness(percent as i32))
        }
        ["set", "a", "timer", "for", amount @ .., unit]
        | ["set", "timer", "for", amount @ .., unit] => {
            let scale = match *unit {
                "second" | "seconds" => 1,
                "minute" | "minutes" => 60,
                "hour" | "hours" => 3600,
                _ => return None,
            };
            let seconds = number(amount)?.checked_mul(scale)?;
            (1..=86_400)
                .contains(&seconds)
                .then_some(Action::Timer(seconds))
        }
        _ => None,
    }
}

fn number(words: &[&str]) -> Option<u64> {
    const ONES: [&str; 20] = [
        "zero",
        "one",
        "two",
        "three",
        "four",
        "five",
        "six",
        "seven",
        "eight",
        "nine",
        "ten",
        "eleven",
        "twelve",
        "thirteen",
        "fourteen",
        "fifteen",
        "sixteen",
        "seventeen",
        "eighteen",
        "nineteen",
    ];
    const TENS: [&str; 8] = [
        "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
    ];
    let ones = |word| ONES.iter().position(|&name| name == word).map(|n| n as u64);
    let tens = |word| {
        TENS.iter()
            .position(|&name| name == word)
            .map(|n| (n as u64 + 2) * 10)
    };
    match words {
        ["one", "hundred"] => Some(100),
        ["a"] | ["an"] => Some(1),
        [word] => word
            .parse()
            .ok()
            .or_else(|| ones(*word))
            .or_else(|| tens(*word)),
        [ten, one] => {
            let one = ones(*one)?;
            (1..=9).contains(&one).then_some(tens(*ten)? + one)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_supported_commands() {
        assert_eq!(
            parse("Set a timer for ten minutes."),
            Some(Action::Timer(600))
        );
        assert_eq!(
            parse("please set a timer for an hour"),
            Some(Action::Timer(3600))
        );
        assert_eq!(
            parse("set timer for twenty one seconds"),
            Some(Action::Timer(21))
        );
        assert_eq!(
            parse("set brightness to one hundred percent"),
            Some(Action::Brightness(100))
        );
        assert_eq!(parse("dim the screen"), Some(Action::AdjustBrightness(-20)));
        assert_eq!(parse("open my notes"), Some(Action::Notes));
        assert_eq!(parse("open Spotify"), Some(Action::Open("spotify")));
        assert_eq!(parse("cancel the timer please"), Some(Action::CancelTimer));
    }

    #[test]
    fn rejects_out_of_range_and_unrecognized_commands() {
        for phrase in [
            "set timer for zero seconds",
            "set timer for 25 hours",
            "set timer for 18446744073709551615 hours",
            "set brightness to 101 percent",
            "open terminal",
            "do not dim the screen",
            "",
        ] {
            assert_eq!(parse(phrase), None, "{phrase}");
        }
    }
}
