# 0001: OpenMLS as the MLS library

Status: accepted, 2026-12-23. The mls-rs adapter has been removed; it is in the history at 844f4d6.

## Context

Chats are MLS groups (RFC 9420) with post-quantum key exchange. Two libraries with a suitable license were built behind the same interface, `MlsEngine`, and had to pass the same tests: OpenMLS 0.10.0 and mls-rs 0.58.2.

Both pass the contract, the protocol tests with loss, duplicates and 40 days offline, and the crash tests.

## Decision

Use OpenMLS.

- It supports the target cipher suite 0x0020 (ML-KEM-768 with X25519, ML-DSA-44) and the fallback 0x0011. mls-rs has no ML-DSA and uses a private suite number.
- Its core had an independent audit. mls-rs had none.
- Its storage writes straight into our transaction. mls-rs needs a buffer that we would have to maintain.
- It builds for Android without special settings.

## Consequences

- The app is larger: 13.8 MB instead of 11.0 MB for the arm64 library.
- The post-quantum suites are a preview feature that follows an IETF draft. Suite numbers may still change, which breaks existing test chats.
- The audit did not cover the crypto provider and the storage crate.
- OpenMLS does not export the error for a repeated message. We detect it by its debug text, and a test guards that.
- OpenMLS drops some database errors. The adapter asks SQLite for its last result, and the contract tests let the database fail throughout every call.
- With either library, a message becomes unreadable if a later packet of the same sender overtakes it across a renewal. Before stage 4 the order has to be guaranteed, or more previous rounds kept.
- The interface stays, so the library can still be replaced.
- The choice between 0x0020 and 0x0011 is separate and open. It affects packet sizes more than speed.
