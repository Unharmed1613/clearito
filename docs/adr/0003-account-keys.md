# 0003: Account keys and device records

Status: accepted, 2026-12-23. The combination has not been reviewed by cryptographers yet.

## Context

MLS authenticates a device by its signature key, but does not say which account it belongs to. Users verify an account, for example with a QR code, and later an account may have several devices. The server hands out key packages and could swap them.

## Decision

- Every account has an account key, every device a device key. The device key is the MLS signature key. The account key signs a **device record**: scheme, account id, device id, account key and device key, prefixed with `clearito device v1\0`.
- Both keys use the signature scheme of the chat's cipher suite, ML-DSA-44 for 0x0020. So the proof is as strong as the chat itself.
- The MLS credential is a `BasicCredential` with the account id and the device id, 32 bytes.
- Whoever starts or joins a chat checks the signature, the scheme, and that account, device and device key are those of the other MLS leaf. Chats with the own account are refused.
- The record travels **next to** the key package and the welcome, not inside MLS. In the credential it would be repeated in every renewal, about 3.7 KB more with 0x0020, and a normal message would no longer fit into 16 KB.
- Logging in uses a separate Ed25519 key. It signs `clearito login v1\0`, account id, device id and a random number from the server. It protects no message, so it does not need post-quantum security yet.

## Consequences

- A server that swaps only the record or only the key package is noticed at once. A server that swaps both, with an own account key, is only noticed when users verify each other (stage 3).
- The record is signed with the key it contains, so it does not prove that the account id is genuine. Whoever receives one has to ask the server or an invitation which key belongs to the account, see 0006.
- After a recovery an account has a new account key. Contacts have to be told.
- Private keys only exist in the encrypted database of the core and never cross the Kotlin interface.

## For the reviewers

- Is the signed text of the record and of the login unambiguous and separated from everything MLS signs?
- Is it enough to bind the record to the leaf when a chat starts? Renewals may not change the identity, which the core checks.
- Does anything rely on the account id in a record without having checked its key against another source?
- Is the login safe against a server that forwards random numbers from another server?
