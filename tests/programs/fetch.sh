#!/bin/sh
# Downloads third-party programs used as end-to-end tests and benchmarks into
# tests/programs/src (not committed). Each download is checked against a pinned SHA-256.
set -e
cd "$(dirname "$0")"
mkdir -p src

fetch() { # url file sha256
    curl -fsSL "$1" -o "src/$2"
    echo "$3  src/$2" | sha256sum -c -
}

if [ ! -d src/lua-5.4.7 ]; then
    fetch https://www.lua.org/ftp/lua-5.4.7.tar.gz lua.tar.gz 9fbf5e28ef86c69858f6d3d34eccc32e911c1a28b4120ff3e84aaa70cfbf1e30
    tar -xzf src/lua.tar.gz -C src && rm src/lua.tar.gz
fi
if [ ! -d src/sqlite-amalgamation-3540100 ]; then
    fetch https://www.sqlite.org/2026/sqlite-amalgamation-3540100.zip sqlite.zip 0a9c8e34352dad46006aa82836d5383bff9dc6bc9ce5a60553c05aa30e6ad1f9
    (cd src && unzip -q sqlite.zip) && rm src/sqlite.zip
fi
if [ ! -d src/quickjs-2026-06-04 ]; then
    fetch https://bellard.org/quickjs/quickjs-2026-06-04.tar.xz quickjs.tar.xz b376e839b322978313d929fd20663b11ba58b75df5a46c126dd19ea2fa70ad2a
    tar -xJf src/quickjs.tar.xz -C src && rm src/quickjs.tar.xz
fi
