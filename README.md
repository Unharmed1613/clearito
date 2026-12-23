# clearito

A plain messenger for Android.

**Status:** early prototype, not safe for real chats. There is nothing to install yet. Two test apps can exchange encrypted messages through a server on the same computer.

## Layout

| Folder | Content |
| --- | --- |
| `kern` | Rust core: encrypted database, MLS behind one interface, chat protocol, Kotlin bindings |
| `server` | Test server that logs what a server can see. It only listens on the local machine |
| `app` | Android test app |
| `docs/adr` | Technical decisions |
| `tools/build-android.sh` | Builds the core for Android. Run it on Linux or WSL before Gradle |

## License

The source code is public so that anyone can read and review it. It is **not open source**: using, running, building, copying, modifying or distributing it requires written permission from the rights holder, Timo Genzen. Third-party code keeps its own license. See [LICENSE](LICENSE).
