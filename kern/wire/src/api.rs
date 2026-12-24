//! Requests and responses of the server. Bytes travel as Base64, ids as 32 hex digits, times as
//! Unix seconds.

use base64::{Engine, prelude::BASE64_STANDARD};
use serde::{Deserialize, Serialize};

use crate::{AccountId, DeviceId};

/// Bytes as Base64.
mod b64 {
    use base64::{Engine, prelude::BASE64_STANDARD};
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    pub fn serialize<S: Serializer>(bytes: &impl AsRef<[u8]>, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&BASE64_STANDARD.encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>, T: TryFrom<Vec<u8>>>(d: D) -> Result<T, D::Error> {
        let bytes = BASE64_STANDARD
            .decode(String::deserialize(d)?)
            .map_err(|_| D::Error::custom("not Base64"))?;
        bytes.try_into().map_err(|_| D::Error::custom("wrong length"))
    }
}

/// Ids as 32 hexadecimal digits.
mod id {
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    pub fn serialize<S: Serializer>(id: &[u8; 16], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&super::to_hex(id))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<[u8; 16], D::Error> {
        super::from_hex(&String::deserialize(d)?).ok_or_else(|| D::Error::custom("not an id"))
    }
}

pub fn to_hex(id: &[u8; 16]) -> String {
    format!("{:032x}", u128::from_be_bytes(*id))
}

pub fn from_hex(text: &str) -> Option<[u8; 16]> {
    if text.len() != 32 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some(u128::from_str_radix(text, 16).ok()?.to_be_bytes())
}

/// Bytes inside a list or an optional field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Blob(#[serde(with = "b64")] pub Vec<u8>);

impl Blob {
    pub fn from_base64(text: &str) -> Option<Blob> {
        BASE64_STANDARD.decode(text).ok().map(Blob)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RequestCode {
    pub number: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckCode {
    pub number: String,
    pub code: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Checked {
    pub ticket: String,
    pub existing: Option<Existing>,
}

/// The account that a number already has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Existing {
    #[serde(with = "id")]
    pub account: AccountId,
    pub pin: PinState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_until: Option<i64>,
    pub wait_over: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PinState {
    None,
    Required,
    Locked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    New,
    /// Same account, new keys.
    Recover,
    /// Deletes the old account of this number and creates another one.
    Replace,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Register {
    pub ticket: String,
    pub mode: Mode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin: Option<String>,
    #[serde(with = "id")]
    pub account: AccountId,
    #[serde(with = "id")]
    pub device: DeviceId,
    #[serde(with = "b64")]
    pub login_key: [u8; 32],
    #[serde(with = "b64")]
    pub record: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StartWait {
    pub ticket: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Waiting {
    pub wait_until: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Challenge {
    #[serde(with = "b64")]
    pub nonce: [u8; 32],
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogIn {
    #[serde(with = "id")]
    pub account: AccountId,
    #[serde(with = "id")]
    pub device: DeviceId,
    #[serde(with = "b64")]
    pub nonce: [u8; 32],
    #[serde(with = "b64")]
    pub signature: [u8; 64],
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoggedIn {
    pub token: String,
    pub time: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountStatus {
    pub findable: bool,
    pub pin: bool,
    pub pin_locked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_until: Option<i64>,
    pub wait_over: bool,
    pub packages_left: u32,
    /// Whether the server has the keys others need to reach this device.
    pub address_known: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SetFindable {
    pub findable: bool,
}

/// Without `new` the PIN is removed.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SetPin {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SetNumber {
    pub ticket: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin: Option<String>,
    pub delete_existing: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub existing_pin: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorePackages {
    pub packages: Vec<Blob>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_resort: Option<Blob>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackagesLeft {
    pub left: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Taken {
    #[serde(with = "id")]
    pub device: DeviceId,
    #[serde(with = "b64")]
    pub record: Vec<u8>,
    #[serde(with = "b64")]
    pub package: Vec<u8>,
    #[serde(with = "b64")]
    pub envelope_key: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SetAddress {
    /// Signed with the account key.
    #[serde(with = "b64")]
    pub envelope_key: Vec<u8>,
    /// SHA-256 of the delivery key.
    #[serde(with = "b64")]
    pub delivery_hash: [u8; 32],
    /// Whether the previous delivery key works for some more days.
    pub keep_previous: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Address {
    #[serde(with = "id")]
    pub device: DeviceId,
    #[serde(with = "b64")]
    pub record: Vec<u8>,
    #[serde(with = "b64")]
    pub envelope_key: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MatchNumbers {
    /// As they are written in the address book.
    pub numbers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Matches {
    pub matches: Vec<Match>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Match {
    /// Exactly as it was sent.
    pub number: String,
    #[serde(with = "id")]
    pub account: AccountId,
}

/// One entry of the queue, oldest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Queued {
    #[serde(with = "id")]
    pub id: [u8; 16],
    #[serde(with = "b64")]
    pub packet: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    NumberNotSupported,
    TooManyCodes,
    CodeWrong,
    CodeExpired,
    TicketInvalid,
    ModeMismatch,
    PinRequired,
    PinWrong,
    PinLocked,
    PinFormat,
    NoPin,
    Replaced,
    SignatureWrong,
    Unknown,
    Deleted,
    SessionInvalid,
    NumberInUse,
    ExistingPinRequired,
    ExistingPinWrong,
    ExistingPinLocked,
    TooLarge,
    TooMany,
    Unreachable,
    DeliveryKeyInvalid,
    TooManyRequests,
    TooManyNumbers,
    /// The request does not have the expected form.
    BadRequest,
    NotFound,
    Internal,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorBody {
    pub error: ErrorCode,
    /// Attempts left.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left: Option<u32>,
    /// Seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after: Option<i64>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{from_value, json, to_value};

    #[test]
    fn json_is_fixed() {
        let account = "000102030405060708090a0b0c0d0e0f";
        let body = json!({
            "ticket": "t", "mode": "recover", "account": account, "device": "ff".repeat(16),
            "login_key": "AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE=", "record": "AAE=",
        });
        let request: Register = from_value(body.clone()).unwrap();
        assert_eq!(request.account[15], 15);
        assert_eq!(request.login_key, [1; 32]);
        assert_eq!((request.mode, request.pin.as_deref()), (Mode::Recover, None));
        assert_eq!(to_value(&request).unwrap(), body);

        let answer = Checked {
            ticket: "t".into(),
            existing: None,
        };
        assert_eq!(
            to_value(&answer).unwrap(),
            json!({ "ticket": "t", "existing": null })
        );
        let error = ErrorBody {
            error: ErrorCode::ExistingPinWrong,
            left: Some(2),
            retry_after: None,
        };
        assert_eq!(
            to_value(&error).unwrap(),
            json!({ "error": "existing_pin_wrong", "left": 2 })
        );
    }

    #[test]
    fn malformed_values_are_rejected() {
        let take = |device: &str, package: &str| {
            from_value::<Taken>(
                json!({ "device": device, "record": "", "package": package, "envelope_key": "" }),
            )
        };
        assert!(take(&"ab".repeat(16), "AAE=").is_ok());
        for bad in ["", "ab", &"g0".repeat(16), &"ab".repeat(17), &"ä".repeat(16)] {
            assert!(take(bad, "AAE=").is_err(), "{bad}");
        }
        assert!(take(&"ab".repeat(16), "?").is_err());
        let short_key = json!({ "account": "ab".repeat(16), "device": "ab".repeat(16), "nonce": "AAE=", "signature": "" });
        assert!(from_value::<LogIn>(short_key).is_err());
    }
}
