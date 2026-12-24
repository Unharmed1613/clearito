# 6. Contacts, requests and tasks

## Status

Accepted, 2026-12-24.

## Context

Nobody may be written to who has not agreed. The server must not learn who knows whom, so it cannot
keep track of requests either. Everything therefore happens between the two phones, in messages that
can get lost, arrive twice or cross each other.

## Decision

### States

Each phone keeps one row per other account.

| State | Meaning | Leaves it through |
| --- | --- | --- |
| Requested | The user asked. | Accept, a request from the same key, or a card request → Accepted |
| Incoming | They asked. | Accepting → Accepted, declining → Declined |
| Accepted | Both may write. | Blocking → Blocked |
| Declined | Kept for 7 days, only to ignore repetitions. Not shown. | 7 days, or a valid invitation |
| Blocked | Everything from them is dropped unread, whatever key they use. | Unblocking → Accepted if it was accepted before, otherwise gone |

### Tasks

Whatever has to go to the server is a row in `tasks`. A packet is encrypted when the task is handed out,
in the same transaction. A repetition is encrypted again and keeps its message id. The tasks of
one contact are done strictly one after the other. `Accept`, `Card` and `Verify` are repeated every 3
days until `Confirm` arrives, 10 times at most.

**Requests stay unconfirmed.** A confirmation would tell the sender that the phone is in use and that
the request was seen or declined. Instead, the sender may ask again after 7 days.

### Which chat counts

A request starts a chat, so two requests that cross start two.

1. A request from somebody the user has asked, with the same account key, counts as acceptance.
2. Whoever knows both chats takes the one with the smaller id and sends `Accept` there, with the
   welcome if the other side has not answered in it yet.
3. The chat in which a valid `Accept` arrives always counts.
4. The other chat is deleted once both sides are known to use the same one.
5. Somebody who has accepted but was never confirmed follows a repeated request into its new chat.
   Without this rule, a lost `Accept` could leave both sides in different chats.

### Reaching a contact

If the delivery key is refused, the phone looks up the address and sends `CardWanted` once, with
a login. Everything else waits for the card and the phone asks again after a day. Somebody who
is blocked gets no answer. `CardWanted` from somebody the user has asked also counts as acceptance:
only a phone that has accepted sends it, and its `Accept` may not get through.

If the address shows another account key, they have a new phone. The contact loses its check, the old
history stays readable, and a new request goes out by itself.

### Checking

An invitation carries the checksum of the account key and a secret that works once. If the server
hands out another key than the one in the invitation, nothing is sent. Without an invitation a swapped
key cannot be noticed, so such contacts are shown as not checked.

## Consequences

- A login is needed for a request and for `CardWanted`, for nothing else.
- Keys change every 30 days and with each block. After a regular change the old delivery key works for 7
  more days, after a block it stops at once. Old envelope keys stay readable for 14 days.
- A phone that was offline for longer than the keys last finds its way back with one login.
