# 5. Envelopes

Date: 2026-12-24. Status: accepted, to be reviewed by experts before release.

## Decision

Every packet travels in an envelope that is encrypted for the receiving device with HPKE (RFC 9180, base mode) and X-Wing (ML-KEM-768 with X25519), using the implementation behind OpenMLS.

| Part | Bytes |
| --- | --- |
| version, currently 1 | 1 |
| HPKE output | 1120 |
| encrypted: packet, `0x80`, zeros | the rest, including a 16-byte tag |

- An envelope has 4096, 8192, 16384 or 32768 bytes. The server refuses everything else.
- The context (`info`) is `clearito envelope v1\0` and the id of the receiving device.
- The packet inside names the chat, not the sender. MLS alone decides who wrote a message. A second, unproven sender would only invite mix-ups.
- The envelope key of a device is signed with the account key, over `clearito envelope v1\0`, scheme, account, device and key. The server keeps it for first requests and for contacts that were away for too long.
- A new pair of keys is made every 30 days and whenever somebody is blocked. Old private keys are kept for 14 days: 7 days in which others may still use them, and 7 days in the queue.

## Consequences

- Anybody who knows the envelope key can create an envelope. That is intended: opening one proves nothing.
- Old envelopes become readable for somebody who steals the private key within those 14 days. They would learn which chat a packet belongs to, but not what it says.
- Chats of one device can share a key, because the server must not be able to tell contacts apart.

## What experts should check

- The combination of HPKE in base mode around MLS, without any proof of the sender in the envelope.
- The signature of the account key under both device records and envelope keys, separated by a prefix.
- The secret of an invitation, sent inside MLS, as proof that the sender was invited.
