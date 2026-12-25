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

### Who may ask in the name of an account

A phone signs its own device record, so a modified app can put any account id into it. That a request
decrypts proves only that the sender has the account key in the record, not that this key belongs to
the account. Only two sources can say so: the server and an invitation.

- A request takes effect at once only if its key is already known for the account, or fits the
  fingerprint of an invitation that the user has opened.
- Any other request is **held**: it is stored apart, not shown and not answered, until the phone has
  looked the account up. If the server names the same key, the request goes on. If not, it is
  deleted together with its chat. A valid secret is not used up before that.
- At most 100 requests are held, the oldest ones are dropped. If the server cannot find the account, the phone
  asks three times, with growing pauses, and then forgets the request.
- `Accept` and `CardWanted` need no lookup, they only count with the key that is already known.

If the user has opened an invitation, its fingerprint decides, also about an `Accept` that was already on its way.
Whoever does not fit gets nothing, and the warning stays until a code fits.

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

- A login is needed to deliver a request or `CardWanted`, and for lookups, for nothing else.
- Each request from an unknown key costs a lookup. The server learns nothing new about who asks whom, as the request
  itself was delivered with a login. It does learn when the phone has fetched the request. Many forged
  requests can use up the 60 lookups of a day and so delay genuine ones.
- A server that hands out wrong keys can still forge requests. Only an invitation reveals that.
- Keys change every 30 days and with each block. After a regular change the old delivery key works for 7
  more days, after a block it stops at once. Old envelope keys stay readable for 14 days.
- A phone that was offline for longer than the keys last finds its way back with one login.

## For the reviewers

- Is every way covered in which a message can make a phone believe that a key belongs to an account?
- Is it enough that the server vouches for the key of somebody who asks, until both check each other?
