# 0002: The Rust core owns the database

Status: accepted

## Context

The chat history and the MLS state must be saved together. If a message key is used up but the message is not stored, the message is lost. If the message is stored but the key is not marked as used, the state is wrong after a restart. SQLite only guarantees this within one transaction on one connection.

## Decision

The Rust core opens the only connection and runs every transaction. Kotlin reads and writes through the core and never opens the file. Android provides the database key, wrapped with a key from the Android Keystore.

An MLS library has to work inside a transaction it is given and must not keep state in memory between calls.

- OpenMLS: its SQLite storage accepts a borrowed connection, so it writes straight into the transaction.
- mls-rs: it wanted storage it can own, so a buffer loaded the chat from the transaction and wrote it back. It was dropped, see 0001.

## Consequences

- A failed call is undone by rolling back. There is nothing to repair in memory.
- Room and other Kotlin database libraries cannot be used for chats. Live updates need an own signal from the core.
- There must be one `ChatEngine` per process.
- Every message loads and stores the state of its chat. The measurements include this.
