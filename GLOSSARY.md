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
