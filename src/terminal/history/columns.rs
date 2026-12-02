// SPDX-License-Identifier: GPL-3.0-or-later
// Date and author formatting adapted from Tig util.c, copyright 2006-2026 Jonas Fonseca.
use std::{
    borrow::Cow,
    ffi::{CStr, CString},
    mem::MaybeUninit,
    time::{SystemTime, UNIX_EPOCH},
};

pub(super) fn author<'a>(mode: &[u8], name: &'a str, email: &'a str) -> Cow<'a, str> {
    match mode {
        b"email" => email.into(),
        b"email-user" => email.split('@').next().unwrap_or_default().into(),
        b"abbreviated" => {
            let mut words = name
                .split(|ch: char| ch.is_ascii_whitespace() || ch.is_ascii_punctuation())
                .filter(|word| !word.is_empty())
                .peekable();
            let mut text = String::new();
            while let Some(word) = words.next() {
                if words.peek().is_some() {
                    text.extend(word.chars().take(1));
                } else {
                    text.push_str(word);
                }
            }
            text.into()
        }
        _ => name.into(),
    }
}

pub(super) fn date(mode: &[u8], local: bool, format: &str, raw: &str) -> String {
    let Some((epoch, date)) = raw.split_once(' ') else {
        return String::new();
    };
    let zone = date.split_ascii_whitespace().next_back()
        .filter(|zone| matches!(zone.as_bytes(), [b'+' | b'-', digits @ ..] if digits.len() == 4 && digits.iter().all(u8::is_ascii_digit)))
        .unwrap_or("+0000");
    let Ok(epoch) = epoch.parse::<i64>() else {
        // Older ISO records remain useful for the default column.
        return match (raw.get(..16), raw.get(19..)) {
            (Some(minutes), Some(zone)) => format!("{minutes}{zone}"),
            _ => String::new(),
        };
    };
    if epoch == 0 {
        return String::new();
    }
    if matches!(mode, b"relative" | b"relative-compact") {
        return relative(epoch, mode == b"relative-compact");
    }
    if mode != b"custom"
        && !local
        && let (Some(minutes), Some(zone)) = (date.get(..16), date.get(19..))
    {
        return format!("{minutes}{zone}");
    }
    let offset = zone.parse::<i64>().unwrap_or(0);
    let seconds = (offset / 100 * 60 + offset % 100) * 60;
    let timestamp = if local {
        epoch
    } else {
        epoch.saturating_add(seconds)
    };
    let mut result = MaybeUninit::uninit();
    // SAFETY: timestamp is initialized, and the conversion writes one tm into result.
    let tm = unsafe {
        if local {
            crate::platform::localtime(&timestamp, result.as_mut_ptr())
        } else {
            crate::platform::gmtime(&timestamp, result.as_mut_ptr())
        }
    };
    if tm.is_null() {
        return String::new();
    }
    let format = if mode == b"custom" && !format.is_empty() {
        format
    } else if local {
        "%Y-%m-%d %H:%M"
    } else {
        "%Y-%m-%d %H:%M %z"
    };
    let format = if local {
        Cow::Borrowed(format)
    } else {
        // Keep escaped percent sequences literal when substituting the commit's offset.
        let mut parts = format
            .split("%%")
            .map(|part| part.replace("%z", zone).replace("%Z", zone));
        let mut text = parts.next().unwrap_or_default();
        for part in parts {
            text.push_str("%%");
            text.push_str(&part);
        }
        Cow::Owned(text)
    };
    let Ok(format) = CString::new(format.as_ref()) else {
        return String::new();
    };
    let mut buf = [0; 1024];
    // SAFETY: tm and format are valid, and strftime is given the exact buffer length.
    if unsafe { crate::platform::strftime(buf.as_mut_ptr(), buf.len(), format.as_ptr(), tm) } == 0 {
        return String::new();
    }
    // SAFETY: a successful strftime call NUL-terminates the result.
    unsafe { CStr::from_ptr(buf.as_ptr()) }
        .to_string_lossy()
        .into_owned()
}

fn relative(epoch: i64, compact: bool) -> String {
    let now = std::env::var("TEST_TIME_NOW")
        .ok()
        .and_then(|t| t.parse().ok())
        .unwrap_or_else(|| {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |t| t.as_secs() as i64)
        });
    let seconds = now.abs_diff(epoch);
    let (unit, symbol, scale, _) = [
        ("second", 's', 1, 120),
        ("minute", 'm', 60, 7_200),
        ("hour", 'h', 3_600, 172_800),
        ("day", 'D', 86_400, 1_209_600),
        ("week", 'W', 604_800, 3_024_000),
        ("month", 'M', 2_592_000, 31_536_000),
        ("year", 'Y', 31_536_000, 0),
    ]
    .into_iter()
    .find(|&(_, _, _, limit)| limit == 0 || seconds < limit)
    .unwrap();
    let length = seconds / scale;
    if compact {
        format!("{}{length}{symbol}", if epoch > now { "-" } else { "" })
    } else {
        format!(
            "{length} {unit}{} {}",
            if length > 1 { "s" } else { "" },
            if epoch > now { "ahead" } else { "ago" }
        )
    }
}
