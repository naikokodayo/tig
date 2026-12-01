// SPDX-License-Identifier: GPL-3.0-or-later
use std::ffi::{OsStr, OsString};

pub(super) fn args(revision: &str, path: Option<&OsStr>) -> Vec<OsString> {
    let mut object = OsString::from(revision);
    if let Some(path) = path {
        object.push(":");
        object.push(path);
    }
    vec![
        "cat-file".into(),
        "blob".into(),
        "--end-of-options".into(),
        object,
    ]
}
