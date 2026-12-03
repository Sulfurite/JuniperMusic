//! Local script conversion through the Windows Unicode library.

pub(super) fn has_kana(text: &str) -> bool {
    text.chars().any(|ch| matches!(ch, '\u{3041}'..='\u{30ff}' | '\u{31f0}'..='\u{31ff}' | '\u{ff66}'..='\u{ff9f}'))
}

#[cfg(windows)]
pub(super) fn transform(text: &str, japanese_document: bool) -> Option<String> {
    let high_han = |ch| matches!(ch, '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '\u{20000}'..='\u{323af}');
    let kana = has_kana(text);
    let script = if kana {
        "Katakana-Hiragana; Hiragana-Latin"
    } else if text.chars().any(|ch| matches!(ch, '\u{1100}'..='\u{11ff}' | '\u{3131}'..='\u{318e}' | '\u{ac00}'..='\u{d7a3}')) {
        "Hangul-Latin"
    } else if !japanese_document && text.chars().any(high_han) {
        "Han-Latin"
    } else if text.chars().any(|ch| matches!(ch, '\u{0370}'..='\u{03ff}' | '\u{1f00}'..='\u{1fff}')) {
        "Greek-Latin"
    } else if text.chars().any(|ch| matches!(ch, 'Ґ' | 'ґ' | 'Є' | 'є' | 'І' | 'і' | 'Ї' | 'ї')) {
        "Ukrainian-Latin/BGN"
    } else {
        return None;
    };
    if kana && text.contains('ー') && !text.contains(LONG_VOWEL_MARKER) {
        let marked = text.replace('ー', &LONG_VOWEL_MARKER.to_string());
        return icu::transform(script, &marked)
            .map(macronize)
            .filter(|text_out| text_out != text);
    }
    icu::transform(script, text).filter(|text_out| text_out != text)
}

#[cfg(windows)]
const LONG_VOWEL_MARKER: char = '\u{e000}';

#[cfg(windows)]
fn macronize(transliterated: String) -> String {
    let mut result = String::with_capacity(transliterated.len());
    for ch in transliterated.chars() {
        if ch != LONG_VOWEL_MARKER {
            result.push(ch);
            continue;
        }
        let vowel = match result.chars().next_back() {
            Some('a' | 'ā') => 'ā',
            Some('e' | 'ē') => 'ē',
            Some('i' | 'ī') => 'ī',
            Some('o' | 'ō') => 'ō',
            Some('u' | 'ū') => 'ū',
            _ => {
                result.push('ー');
                continue;
            }
        };
        result.pop();
        result.push(vowel);
    }
    result
}

#[cfg(not(windows))]
pub(super) fn transform(_: &str, _: bool) -> Option<String> {
    None
}

#[cfg(windows)]
mod icu {
    use std::{cell::RefCell, collections::HashMap, ffi::c_void, ptr::NonNull};

    #[link(name = "icu")]
    unsafe extern "C" {
        fn utrans_openU(
            id: *const u16,
            id_length: i32,
            direction: i32,
            rules: *const u16,
            rules_length: i32,
            parse_error: *mut c_void,
            error: *mut i32,
        ) -> *mut c_void;
        fn utrans_transUChars(
            trans: *const c_void,
            text: *mut u16,
            text_length: *mut i32,
            text_capacity: i32,
            start: i32,
            limit: *mut i32,
            error: *mut i32,
        );
        fn utrans_close(trans: *mut c_void);
    }

    thread_local! {
        static TRANSFORMS: RefCell<HashMap<&'static str, Option<Transform>>> = RefCell::default();
    }

    pub(super) fn transform(name: &'static str, text: &str) -> Option<String> {
        TRANSFORMS.with(|transforms| {
            transforms
                .borrow_mut()
                .entry(name)
                .or_insert_with(|| Transform::open(name))
                .as_ref()?
                .apply(text)
        })
    }

    struct Transform(NonNull<c_void>);

    impl Transform {
        fn open(name: &str) -> Option<Self> {
            let id: Vec<u16> = name.encode_utf16().collect();
            let mut error = 0;
            // ICU borrows the ID only for the duration of this call. Null rules select a built-in transform.
            let transform = unsafe {
                utrans_openU(
                    id.as_ptr(),
                    i32::try_from(id.len()).ok()?,
                    0,
                    std::ptr::null(),
                    0,
                    std::ptr::null_mut(),
                    &mut error,
                )
            };
            let transform = Self(NonNull::new(transform)?);
            (error <= 0).then_some(transform)
        }

        fn apply(&self, text: &str) -> Option<String> {
            let original: Vec<u16> = text.encode_utf16().collect();
            let mut capacity = original.len().checked_mul(4)?.checked_add(8)?;
            let max_capacity = original.len().checked_mul(16)?.checked_add(32)?;
            for _ in 0..2 {
                let mut buffer = Vec::new();
                buffer.try_reserve_exact(capacity).ok()?;
                buffer.extend_from_slice(&original);
                buffer.resize(capacity, 0);
                let mut length = i32::try_from(original.len()).ok()?;
                let mut limit = length;
                let mut error = 0;
                // ICU mutates only the initialized output buffer and the three stack values.
                unsafe {
                    utrans_transUChars(
                        self.0.as_ptr(),
                        buffer.as_mut_ptr(),
                        &mut length,
                        i32::try_from(buffer.len()).ok()?,
                        0,
                        &mut limit,
                        &mut error,
                    );
                }
                let length = usize::try_from(length).ok()?;
                if error <= 0 {
                    return String::from_utf16(buffer.get(..length)?).ok();
                }
                const BUFFER_OVERFLOW: i32 = 15;
                if error != BUFFER_OVERFLOW || length > max_capacity {
                    return None;
                }
                capacity = length.checked_add(1)?;
            }
            None
        }
    }

    impl Drop for Transform {
        fn drop(&mut self) {
            // This handle was returned by utrans_openU and belongs to the current thread.
            unsafe {
                utrans_close(self.0.as_ptr());
            }
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn windows_icu_converts_supported_scripts_and_leaves_unread_kanji_alone() {
        assert_eq!(
            transform("你好世界", false).as_deref(),
            Some("nǐ hǎo shì jiè")
        );
        assert_eq!(
            transform("안녕하세요", false).as_deref(),
            Some("annyeonghaseyo")
        );
        assert_eq!(
            transform("まっちゃ ジュニパー", true).as_deref(),
            Some("matcha junipā")
        );
        assert_eq!(transform("Україна", false).as_deref(), Some("Ukrayina"));
        assert_eq!(transform("世界", true), None);
    }
}
