# clearito

A plain messenger for Android.

**Status:** early prototype, not safe for real chats. There is nothing to install yet. The app can create, recover, protect and delete an account on a server on the same computer, and add contacts by QR code, link or address book. Chats exist in the core, but not in the app yet.

## Layout

| Folder | Content |
| --- | --- |
| `kern` | Rust core: encrypted database, MLS behind one interface, chat protocol, Kotlin bindings |
| `server` | Accounts, SMS codes, PIN, key packages, number matching, queues and the page for invitation links. It only listens on the local machine |
| `app` | Android app |
| `docs/adr` | Technical decisions |
| `GLOSSARY.md` | What the words in the code mean |
| `tools/build-android.sh` | Builds the core for Android. Run it on Linux or WSL before Gradle |
| `tools/licenses.sh` | Updates the list of foreign components that the app shows |

## Test server

There is no SMS service yet. With the feature `test-endpoints` the server prints every code instead of sending it, and time can be moved forward. Never use this feature for real numbers.

```sh
cd kern
cargo build -p clearito-server --features test-endpoints
clearito-server init-secrets secrets   # once
clearito-server data secrets           # listens on 127.0.0.1:8080
```

| Request | Effect |
| --- | --- |
| `GET /v1/test/codes/{number}` | Last code for the number, for example `%2B491713920000` |
| `POST /v1/test/advance` with `{"seconds": 604800}` | Moves the clock of the server forward and cleans up |

The debug app reaches it after `adb reverse tcp:8080 tcp:8080`. It only compares the test numbers `+4917139200xx` from the address book. The build type `debug2` installs a second app next to it that serves as another phone.

## License

The source code is public so that anyone can read and review it. It is **not open source**: using, running, building, copying, modifying or distributing it requires written permission from the rights holder, Timo Genzen. Third-party code keeps its own license. See [LICENSE](LICENSE).
