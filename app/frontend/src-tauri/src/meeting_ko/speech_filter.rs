//! Phrases Whisper invents over silence, music, applause or room noise, ported from JC-LIVE src/silence-filter.mjs
//! and src/speech-activity.mjs (2026-10-21 to 2026-12-16 council broadcasts).
//!
//! The decoder output is kept as raw_engine_output. Only the displayed text drops invented phrases:
//! - a window whose loudest 20 ms frame stays below -65 dBFS is not decoded (1,243 of 1,433 invented segments in the
//!   JC-LIVE recordings were that quiet; real speech peaked at -61.7 dBFS or louder);
//! - text made only of invented phrases ("아멘 아멘", "MBC 뉴스 김지경입니다", "구독과 좋아요", "(박수)") or of three or more
//!   courtesy phrases is dropped;
//! - short phrases Whisper also writes over silence ("네.", "감사합니다.", "시청해 주셔서 감사합니다.") are dropped only when the
//!   window has no sound at -45 dBFS or louder, because people do say them;
//! - invented phrases appended to real speech ("…상정합니다. MBC 뉴스 김성현입니다.") are cut out and a run of three or more
//!   "감사합니다" keeps one.
use once_cell::sync::Lazy;
use regex::Regex;

pub const NEAR_SILENCE_DBFS: f32 = -65.0;
pub const QUIET_DBFS: f32 = -45.0;

const FILLER: &str = "(?:감사합니다|고맙습니다|수고하셨습니다|네|예|아|어|음)";
static FILLER_ONLY: Lazy<Regex> = Lazy::new(|| Regex::new(&format!(r"^(?:\s*{FILLER}[.,!?…~\s]*)+$")).unwrap());
static HESITATION_ONLY: Lazy<Regex> = Lazy::new(|| Regex::new(r"^(?:\s*(?:그|저|어|음|아|으|흠|자|이)[.,!?…~\s]*)+$").unwrap());
static OUTROS: Lazy<Vec<Regex>> = Lazy::new(|| {
    [
        r"^(?:[A-Za-z가-힣]{2,10}\s*)?뉴스\s*[가-힣]{2,4}(?:\s*기자)?입니다\.?$",
        r"^(?:\s*(?:끝까지\s*)?(?:시청|청취)해\s*주셔서\s*(?:정말\s*)?감사합니다[.!~\s]*)+$",
        r"^구독과\s*좋아요",
    ]
    .iter()
    .map(|p| Regex::new(p).unwrap())
    .collect()
});
static REPEATED_RUN: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"((?:감사합니다|고맙습니다)[.,!?…~]?)(?:\s*(?:감사합니다|고맙습니다)[.,!?…~]?){2,}").unwrap());
static COURTESY_LOOP: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^\s*(?:(?:감사합니다|고맙습니다|수고하셨습니다)[.,!?…~\s]*){3,}$").unwrap());
static INVENTED: Lazy<Regex> = Lazy::new(|| {
    Regex::new(concat!(
        r"(?i)(?:아멘|찬송가\s*\d+\s*장|(?:한글\s*)?자막\s*by\s*[^\s.,!?…~]+|다음\s*(?:영상|시간)에서?\s*만나요",
        r"|(?:자막\s*제공\s*및\s*)+광고를\s*포함하고\s*있습니다",
        r"|구독과\s*좋아요(?:\s*부탁\s*(?:드립니다|드려요|해요))?|(?:MBC|KBS|SBS)\s*뉴스\s*[가-힣]{3}입니다",
        r"|(?:지금까지\s*)?이\s*시각\s*세계였습니다)"
    ))
    .unwrap()
});
static INVENTED_WHOLE: Lazy<Vec<Regex>> = Lazy::new(|| {
    [
        r"^(?:\s*(?:[(\[]\s*)?(?:박수|음악|웃음)(?:\s*[)\]])?[.!~\s]*|\s*♪+\s*)+$",
        r"^(?:\s*찬송가[.!~\s]*)+$",
        r"^\s*(?:한글\s*)?자막\s*제공자?[.!\s]*$",
    ]
    .iter()
    .map(|p| Regex::new(p).unwrap())
    .collect()
});

fn edge(c: Option<char>) -> bool {
    c.map_or(true, |c| c.is_whitespace() || ".,!?…~".contains(c))
}

/// Byte ranges of invented phrases standing as whole words, with their trailing punctuation.
fn invented_ranges(text: &str) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    for found in INVENTED.find_iter(text) {
        if !edge(text[..found.start()].chars().next_back()) || !edge(text[found.end()..].chars().next()) {
            continue;
        }
        let tail = text[found.end()..].chars().take_while(|c| ".,!?…~".contains(*c)).map(char::len_utf8).sum::<usize>();
        ranges.push((found.start(), found.end() + tail));
    }
    ranges
}

pub fn filler_only(text: &str) -> bool {
    FILLER_ONLY.is_match(text.trim())
}

/// Cuts invented phrases out of recognized text. Text without them is returned unchanged.
pub fn strip_invented(text: &str) -> String {
    let value = text.trim();
    let ranges = invented_ranges(value);
    if ranges.is_empty() {
        return value.to_string();
    }
    let mut out = String::with_capacity(value.len());
    let mut at = 0;
    for (start, end) in ranges {
        out.push_str(&value[at..start]);
        out.push(' ');
        at = end;
    }
    out.push_str(&value[at..]);
    static SPACE_BEFORE_MARK: Lazy<Regex> = Lazy::new(|| Regex::new(r"\s+([.,!?…~])").unwrap());
    static SPACES: Lazy<Regex> = Lazy::new(|| Regex::new(r"\s{2,}").unwrap());
    let out = SPACE_BEFORE_MARK.replace_all(&out, "$1");
    SPACES.replace_all(&out, " ").trim().to_string()
}

/// Text made of invented phrases, alone or around filler words ("아멘 아멘 감사합니다."), is not speech.
pub fn invented_only(text: &str) -> bool {
    let value = text.trim();
    if INVENTED_WHOLE.iter().any(|p| p.is_match(value)) {
        return true;
    }
    if invented_ranges(value).is_empty() {
        return false;
    }
    let rest = strip_invented(value);
    rest.is_empty() || filler_only(&rest) || HESITATION_ONLY.is_match(&rest) || COURTESY_LOOP.is_match(&rest) || INVENTED_WHOLE.iter().any(|p| p.is_match(&rest))
}

/// Phrases Whisper also produces over silence or music. People say them too, so they count as silence only without
/// clear sound.
pub fn suspect_text(text: &str) -> bool {
    let value = text.trim();
    !value.is_empty()
        && (filler_only(value) || HESITATION_ONLY.is_match(value) || OUTROS.iter().any(|p| p.is_match(value)) || COURTESY_LOOP.is_match(value) || invented_only(value))
}

/// "…입니다. 감사합니다. 감사합니다. 감사합니다." keeps one closing courtesy phrase.
pub fn collapse_repeats(text: &str) -> String {
    REPEATED_RUN.replace_all(text, "$1").trim().to_string()
}

/// Loudest 20 ms frame of 16 kHz samples in dBFS (JC-LIVE speech-activity.mjs).
pub fn loudest_frame_dbfs(samples: &[f32]) -> f32 {
    let mut loudest = 0f64;
    for frame in samples.chunks(320) {
        let energy = frame.iter().map(|v| (*v as f64) * (*v as f64)).sum::<f64>() / frame.len() as f64;
        loudest = loudest.max(energy);
    }
    (10.0 * (loudest + 1e-12).log10()) as f32
}

/// A window too quiet to hold speech is not decoded at all.
pub fn near_silence(samples: &[f32]) -> bool {
    samples.len() >= 320 && loudest_frame_dbfs(samples) < NEAR_SILENCE_DBFS
}

#[derive(Debug, PartialEq, Eq)]
pub enum Review {
    Keep(String),
    Drop(&'static str),
}

/// Decides what to show for decoded text. loudest_dbfs is the loudest 20 ms frame of the decoded window.
pub fn review(text: &str, loudest_dbfs: f32) -> Review {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Review::Drop("empty");
    }
    if COURTESY_LOOP.is_match(trimmed) || invented_only(trimmed) {
        return Review::Drop("invented");
    }
    if loudest_dbfs < QUIET_DBFS && suspect_text(trimmed) {
        return Review::Drop("quiet");
    }
    let kept = collapse_repeats(&strip_invented(trimmed));
    if kept.is_empty() {
        Review::Drop("invented")
    } else {
        Review::Keep(kept)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOUD: f32 = -20.0;
    const QUIET: f32 = -50.0;

    fn dropped(text: &str, level: f32) -> bool {
        matches!(review(text, level), Review::Drop(_))
    }

    #[test]
    fn repeated_courtesy_phrases_are_dropped_but_a_spoken_thank_you_stays() {
        assert!(dropped("감사합니다 감사합니다 감사합니다 감사합니다", LOUD));
        assert!(!dropped("감사합니다. 감사합니다.", LOUD));
        assert!(dropped("네, 네, 네.", QUIET));
        assert!(dropped("감사합니다.", QUIET));
        assert!(!dropped("감사합니다.", LOUD));
        assert!(!dropped("질의해 주셔서 감사합니다.", QUIET));
        assert!(!dropped("그.", LOUD));
        assert!(dropped("음… 어.", QUIET));
        assert!(!dropped("그 부분은 검토하겠습니다.", QUIET));
        assert_eq!(collapse_repeats("이상입니다. 감사합니다. 감사합니다. 감사합니다. 감사합니다."), "이상입니다. 감사합니다.");
        assert_eq!(collapse_repeats("감사합니다. 감사합니다."), "감사합니다. 감사합니다.");
        assert!(!dropped("시청해주셔서 감사합니다.", LOUD));
        assert!(dropped("시청해 주셔서 감사합니다. 시청해 주셔서 감사합니다.", QUIET));
        assert!(dropped("MBC 뉴스 김성현입니다.", LOUD));
        assert!(dropped("구독과 좋아요 부탁드립니다.", LOUD));
        assert!(!dropped("오늘 회의를 시청해 주셔서 감사합니다. 다음 안건으로 넘어가겠습니다.", QUIET));
        assert!(dropped("감사합니다. 감사합니다. 감사합니다.", LOUD));
        assert_eq!(review("다음 안건을 상정합니다. 감사합니다. 감사합니다. 감사합니다.", LOUD), Review::Keep("다음 안건을 상정합니다. 감사합니다.".into()));
    }

    #[test]
    fn phrases_invented_over_music_are_dropped_or_cut_out() {
        for text in ["아멘 아멘 아멘", "찬송가 5장.", "찬송가", "한글자막 by 한효정", "(박수)", "다음 영상에서 만나요!", "MBC 뉴스 김지경입니다.",
            "감사합니다. 감사합니다. 감사합니다. 아멘.", "아멘 아멘 한글자막 by 한효정", "자막제공자", "♪♪", "이 시각 세계였습니다."] {
            assert!(dropped(text, LOUD), "{text}");
        }
        for text in ["찬송가 소음 민원이 있습니다.", "청각장애인을 위한 자막 제공 예산입니다.", "연합뉴스 변지철 기자입니다.", "박수를 쳐 주시기 바랍니다."] {
            assert!(!dropped(text, LOUD), "{text}");
        }
        assert_eq!(strip_invented("다음은 애국가를 부르겠습니다. 찬송가 2장"), "다음은 애국가를 부르겠습니다.");
        assert_eq!(strip_invented("의사일정 제1항을 상정합니다. MBC 뉴스 김성현입니다."), "의사일정 제1항을 상정합니다.");
        assert_eq!(strip_invented("투표를 다 하셨습니까? 아멘"), "투표를 다 하셨습니까?");
        assert_eq!(strip_invented("아멘이라는 단어"), "아멘이라는 단어");
    }

    #[test]
    fn recess_inventions_are_not_speech() {
        for text in ["자막 제공 및 자막 제공 및 광고를 포함하고 있습니다.", "다음 시간에 만나요."] {
            assert!(invented_only(text), "{text}");
        }
        assert!(suspect_text("끝까지 시청해 주셔서 감사합니다."));
        assert!(!invented_only("자막 제공 및 광고 문제는 다음 시간에 논의하겠습니다."));
    }

    #[test]
    fn sound_levels_use_the_loudest_twenty_millisecond_frame() {
        assert!(near_silence(&vec![0.0001; 16_000]));
        let mut speech = vec![0.0001f32; 16_000];
        speech[8_000..8_320].iter_mut().for_each(|v| *v = 0.1);
        assert!(!near_silence(&speech));
        assert!((loudest_frame_dbfs(&vec![0.1; 320]) + 20.0).abs() < 0.01);
        assert!(!near_silence(&[]));
    }
}
