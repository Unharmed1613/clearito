# Glossary

| Term | Meaning |
| --- | --- |
| Chat | A conversation between exactly two devices. Technically an MLS group with two members. |
| Round | The period in which one set of group keys is valid. MLS calls it an epoch. |
| Renewal | The step that replaces the group keys and starts the next round. MLS calls it a commit. |
| Key package | Public keys a device leaves on the server so that others can start a chat with it. Used once. |
| Last-resort package | A key package that is handed out repeatedly when all others are used up. |
| Packet | What a device puts into the other device's queue: a message, plus the welcome and the renewal while they are unconfirmed. |
| Welcome | The data that lets the other device join a new chat. |
| Account | What a person has: a random id, bound to one phone number. The server only knows a keyed checksum of the number. |
| Account key | Signs the device records of an account. This is what people verify. |
| Device record | Proof that a device belongs to an account: the device key, signed with the account key. |
| Login key | Proves to the server that a request comes from the device. Protects no messages. |
| Contact | Another account the user has dealt with: asked, was asked by, accepted or blocked. |
| Request | The first message to somebody: asks to become a contact and starts a chat. |
| Card | What a contact has to know to reach somebody: name, delivery key and envelope key. |
| Envelope | The outermost layer around a packet. Has one of four sizes and does not say who sent it. |
| Envelope key | Envelopes for a device are encrypted with it. Signed with the account key. |
| Delivery key | A secret that contacts share. Whoever has it can deliver envelopes without a login. |
| Address | The envelope key and the checksum of the delivery key, as the server knows them. |
| Task | Something that has to go to the server. Stored until it is done. |
| Invitation | A QR code or a link. Contains the account, the checksum of the account key and a secret that works once. |
