//! What is inside an MLS message: type (1 byte), message id (16 bytes) and a CBOR body.
//!
//! Older versions ignore fields and types they do not know.

use std::fmt;

use ciborium::{from_reader, into_writer};
use clearito_mls_api::MlsError;
use serde::de::{DeserializeOwned, Error, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::ChatError;

pub type MessageId = [u8; 16];

/// What a contact has to know to reach somebody.
#[derive(Clone, PartialEq, Eq)]
pub struct Card {
    pub name: String,
    /// Lets the holder deliver envelopes without a login.
    pub delivery_key: [u8; 32],
    /// The encoded and signed [`clearito_mls_api::EnvelopeKey`].
    pub envelope_key: Vec<u8>,
    /// Only a higher version replaces a card.
    pub version: u32,
}

#[derive(Clone, PartialEq, Eq)]
pub enum Content {
    Request {
        card: Card,
        /// Proves that the sender has opened an invitation.
        secret: Option<[u8; 16]>,
    },
    Accept(Card),
    Card(Card),
    /// The delivery key does not work any more. Sent with a login.
    CardWanted(Card),
    /// The secret of an invitation, from somebody who is a contact already.
    Verify([u8; 16]),
    /// The id of the message that arrived.
    Confirm(MessageId),
    Text(String),
    /// From a newer version.
    Unknown(u8),
}

/// Encoded as a byte string, not as a list of numbers.
struct Bytes(Vec<u8>);

impl Serialize for Bytes {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_bytes(&self.0)
    }
}

impl<'de> Deserialize<'de> for Bytes {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Read;
        impl<'de> Visitor<'de> for Read {
            type Value = Bytes;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("bytes")
            }
            fn visit_bytes<E: Error>(self, bytes: &[u8]) -> Result<Bytes, E> {
                Ok(Bytes(bytes.into()))
            }
            // Bytes in several pieces, which CBOR allows.
            fn visit_seq<A: SeqAccess<'de>>(self, _: A) -> Result<Bytes, A::Error> {
                Err(A::Error::custom("expected bytes"))
            }
        }
        d.deserialize_bytes(Read)
    }
}

#[derive(Serialize, Deserialize)]
struct CardBody {
    name: String,
    delivery_key: Bytes,
    envelope_key: Bytes,
    version: u32,
}

#[derive(Serialize, Deserialize)]
struct RequestBody {
    card: CardBody,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    secret: Option<Bytes>,
}

impl From<&Card> for CardBody {
    fn from(card: &Card) -> Self {
        CardBody {
            name: card.name.clone(),
            delivery_key: Bytes(card.delivery_key.into()),
            envelope_key: Bytes(card.envelope_key.clone()),
            version: card.version,
        }
    }
}

fn malformed() -> ChatError {
    MlsError::Invalid("message content".into()).into()
}

fn fixed<const N: usize>(bytes: Bytes) -> Result<[u8; N], ChatError> {
    bytes.0.try_into().map_err(|_| malformed())
}

impl TryFrom<CardBody> for Card {
    type Error = ChatError;
    fn try_from(body: CardBody) -> Result<Self, ChatError> {
        Ok(Card {
            name: body.name,
            delivery_key: fixed(body.delivery_key)?,
            envelope_key: body.envelope_key.0,
            version: body.version,
        })
    }
}

fn write(out: &mut Vec<u8>, body: &impl Serialize) {
    into_writer(body, out).expect("writing to memory cannot fail");
}

fn read<T: DeserializeOwned>(body: &[u8]) -> Result<T, ChatError> {
    from_reader(body).map_err(|_| malformed())
}

impl Content {
    pub fn encode(&self, id: &MessageId) -> Vec<u8> {
        let kind = match self {
            Content::Request { .. } => 1,
            Content::Accept(_) => 2,
            Content::Card(_) => 3,
            Content::CardWanted(_) => 4,
            Content::Verify(_) => 5,
            Content::Confirm(_) => 6,
            Content::Text(_) => 16,
            Content::Unknown(kind) => *kind,
        };
        let mut out = vec![kind];
        out.extend(id);
        match self {
            Content::Request { card, secret } => write(
                &mut out,
                &RequestBody {
                    card: card.into(),
                    secret: secret.map(|s| Bytes(s.into())),
                },
            ),
            Content::Accept(card) | Content::Card(card) | Content::CardWanted(card) => {
                write(&mut out, &CardBody::from(card))
            }
            Content::Verify(bytes) | Content::Confirm(bytes) => write(&mut out, &Bytes((*bytes).into())),
            Content::Text(text) => write(&mut out, text),
            Content::Unknown(_) => {}
        }
        out
    }

    pub fn decode(bytes: &[u8]) -> Result<(MessageId, Content), ChatError> {
        let (&kind, rest) = bytes.split_first().ok_or_else(malformed)?;
        let (id, body) = rest.split_first_chunk::<16>().ok_or_else(malformed)?;
        let card = || read::<CardBody>(body)?.try_into();
        let content = match kind {
            1 => {
                let body: RequestBody = read(body)?;
                Content::Request {
                    card: body.card.try_into()?,
                    secret: body.secret.map(fixed).transpose()?,
                }
            }
            2 => Content::Accept(card()?),
            3 => Content::Card(card()?),
            4 => Content::CardWanted(card()?),
            5 => Content::Verify(fixed(read(body)?)?),
            6 => Content::Confirm(fixed(read(body)?)?),
            16 => Content::Text(read(body)?),
            other => Content::Unknown(other),
        };
        Ok((*id, content))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card() -> Card {
        Card {
            name: "Zoë 🎉".into(),
            delivery_key: [200; 32],
            envelope_key: vec![201; 3000],
            version: 7,
        }
    }

    #[test]
    fn content_survives() {
        for (kind, content) in [
            (
                1,
                Content::Request {
                    card: card(),
                    secret: None,
                },
            ),
            (
                1,
                Content::Request {
                    card: card(),
                    secret: Some([202; 16]),
                },
            ),
            (2, Content::Accept(card())),
            (3, Content::Card(card())),
            (4, Content::CardWanted(card())),
            (5, Content::Verify([203; 16])),
            (6, Content::Confirm([204; 16])),
            (16, Content::Text("grüße 👋".into())),
            (99, Content::Unknown(99)),
        ] {
            let bytes = content.encode(&[9; 16]);
            assert_eq!(bytes[0], kind);
            assert!(bytes.len() < 3200, "bytes are not lists");
            let (id, read) = Content::decode(&bytes).unwrap();
            assert!(id == [9; 16] && read == content, "{kind}");
            for len in 0..bytes.len().min(300) {
                assert!(Content::decode(&bytes[..len]).is_err(), "{kind} cut to {len}");
            }
        }
    }

    #[test]
    fn unknown_fields_are_ignored() {
        #[derive(Serialize)]
        struct Newer {
            #[serde(flatten)]
            card: CardBody,
            picture: Bytes,
        }
        let mut bytes = vec![3; 17];
        write(
            &mut bytes,
            &Newer {
                card: (&card()).into(),
                picture: Bytes(vec![1; 9]),
            },
        );
        assert!(Content::decode(&bytes).unwrap().1 == Content::Card(card()));
    }

    #[test]
    fn wrong_lengths_are_refused() {
        let mut bytes = vec![5; 17];
        write(&mut bytes, &Bytes(vec![1; 15]));
        assert!(Content::decode(&bytes).is_err());
        let mut bytes = vec![5; 17];
        write(&mut bytes, &vec![1u8; 16]);
        assert!(Content::decode(&bytes).is_err(), "a list of numbers");
    }
}
