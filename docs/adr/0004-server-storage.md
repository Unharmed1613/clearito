# 0004: Two database files and separate secrets on the server

Status: accepted, 2026-12-23

## Context

The server has to know that a number has an account, but must not reveal numbers, when somebody registered, or who writes to whom, even if its files are stolen. Accounts need a backup. Waiting messages do not: after a restore they would arrive twice or could not be decrypted.

## Decision

- `konten.sqlite` holds accounts, devices and the ids of deleted accounts. `warteschlange.sqlite` holds key packages and queues and is never backed up.
- Tables about accounts are `WITHOUT ROWID`. Row numbers would reveal the order of registration. The ids are random.
- Phone numbers are stored as HMAC-SHA-256, PINs as Argon2id with a secret. Both keys are in a file outside of the data directory. `init-secrets` creates it and never overwrites it, and the server does not start without it.
- SMS codes, tickets, random numbers and sessions only exist in memory. After a restart everybody logs in again.
- Times are stored as the month of the last use, and as expiry rounded up to the hour. The only exact time is the start of a waiting period, because its end has to be shown.
- `secure_delete` overwrites deleted rows, and the WAL file is emptied every hour.

## Consequences

- Deleting an account touches two files, which is not atomic. The account goes first, so nothing can be handed out afterwards. `clean_up` removes leftovers.
- Whoever has the database **and** the secrets can compute the checksum of every German mobile number and link accounts to numbers. The secrets therefore need their own encrypted backup, never in the same place.
- Losing the secrets means that no account can be found by its number again.
- `tests/privacy.rs` searches the files for numbers, PINs and codes, and lists every column. A new column has to be added there on purpose.
