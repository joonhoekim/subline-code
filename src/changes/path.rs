//! Paths in saved files. JSON has only text, so a path that is not UTF-8 is a
//! list of bytes.
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::{
    ffi::OsString,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};

#[derive(Deserialize)]
#[serde(untagged)]
enum Any {
    Text(PathBuf),
    Bytes(Vec<u8>),
}

pub fn serialize<S: Serializer>(path: &Path, to: S) -> Result<S::Ok, S::Error> {
    match path.to_str() {
        Some(text) => text.serialize(to),
        None => path.as_os_str().as_bytes().serialize(to),
    }
}

pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<PathBuf, D::Error> {
    Ok(match Any::deserialize(from)? {
        Any::Text(path) => path,
        Any::Bytes(bytes) => OsString::from_vec(bytes).into(),
    })
}
