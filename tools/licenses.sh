#!/usr/bin/env bash
# Writes the list of foreign components that the app shows. Run it on Linux or WSL after changing
# dependencies. The Android components come from a file that Gradle writes first:
#   gradlew -q :app:dependencies --configuration releaseRuntimeClasspath > <file>
set -euo pipefail
gradle="$(realpath "$1")"
cd "$(dirname "${BASH_SOURCE[0]}")/../kern"
mkdir -p ../app/src/main/assets
{
    # Everything from Google and JetBrains is Apache-2.0. Anything else needs a line here.
    tr -d '\r' < "$gradle" | grep -oE '[a-zA-Z0-9_.-]+:[a-zA-Z0-9_.-]+:[^ ]+( -> [^ ]+)?' |
        sed -E 's/^([^:]+:[^:]+):.* -> (.*)$/\1 \2/; s/^([^:]+:[^:]+):/\1 /' | sort -u |
        while read -r name version; do
            case "$name" in
                androidx.*|com.google.*|org.jetbrains*|org.jspecify:*|jakarta.inject:*|javax.inject:*) license="Apache-2.0" ;;
                org.checkerframework:*) license="MIT" ;;
                net.java.dev.jna:*) license="Apache-2.0 OR LGPL-2.1-or-later" ;;
                *) echo "error: license of $name unknown" >&2; exit 1 ;;
            esac
            echo "$name $version: $license"
        done
    # Only what ends up in the library, for the phones it is built for.
    cargo tree --locked -p clearito-ffi -e normal --target aarch64-linux-android --prefix none --format '{p}: {l}' |
        sed -E 's/ \(\*\)$//; s/ \(proc-macro\)//' | grep -v '^clearito-' | sed -E 's/ v([0-9])/ \1/' | sort -u
    echo "SQLite: public domain"
    echo "SQLCipher: BSD-3-Clause"
    echo "LibTomCrypt: public domain"
} > ../app/src/main/assets/licenses.txt
wc -l ../app/src/main/assets/licenses.txt
