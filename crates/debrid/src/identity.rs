use std::str::FromStr;

use data_encoding::{BASE32_NOPAD, HEXLOWER, HEXLOWER_PERMISSIVE};
use reqwest::Url;

#[derive(Clone, Copy, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct InfoHash([u8; 20]);

#[derive(Debug, thiserror::Error)]
#[error("expected a single unambiguous BitTorrent v1 identity")]
pub struct InvalidIdentity;

impl FromStr for InfoHash {
    type Err = InvalidIdentity;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let bytes = match value.len() {
            40 => HEXLOWER_PERMISSIVE.decode(value.as_bytes()),
            32 => BASE32_NOPAD.decode(value.to_ascii_uppercase().as_bytes()),
            _ => return Err(InvalidIdentity),
        }
        .map_err(|_| InvalidIdentity)?;
        Ok(Self(bytes.try_into().map_err(|_| InvalidIdentity)?))
    }
}

impl From<[u8; 20]> for InfoHash {
    fn from(value: [u8; 20]) -> Self {
        Self(value)
    }
}

impl InfoHash {
    pub(crate) fn hex(self) -> String {
        HEXLOWER.encode(&self.0)
    }
}

#[derive(Clone)]
pub struct Magnet {
    pub(crate) url: Url,
    hash: InfoHash,
}

impl Magnet {
    pub fn hash(&self) -> InfoHash {
        self.hash
    }
}

impl FromStr for Magnet {
    type Err = InvalidIdentity;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let url = Url::parse(value).map_err(|_| InvalidIdentity)?;
        if url.scheme() != "magnet" || url.has_authority() || !url.path().is_empty() {
            return Err(InvalidIdentity);
        }
        let mut hash = None;
        for (key, value) in url.query_pairs() {
            if key.eq_ignore_ascii_case("xt")
                && let Some((prefix, raw)) = value.split_at_checked(9)
                && prefix.eq_ignore_ascii_case("urn:btih:")
            {
                let next = raw.parse()?;
                if hash.replace(next).is_some_and(|old| old != next) {
                    return Err(InvalidIdentity);
                }
            }
        }
        Ok(Self {
            url,
            hash: hash.ok_or(InvalidIdentity)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn canonical_identity(mut bytes: [u8; 20], bit in 0usize..160) {
            let hex = HEXLOWER.encode(&bytes);
            let uri = |hash: &[u8]| {
                let base32 = BASE32_NOPAD.encode(hash).to_lowercase();
                format!("magnet:?xt=urn:btih:{hex}&xt=urn%3Abtih%3A{base32}")
            };
            prop_assert_eq!(uri(&bytes).parse::<Magnet>().unwrap().hash().hex(), hex.as_str());
            bytes[bit / 8] ^= 1 << (bit % 8);
            prop_assert!(uri(&bytes).parse::<Magnet>().is_err());
        }
    }
}
