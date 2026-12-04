#!/bin/sh
# Downloads third-party programs used as end-to-end tests into tests/programs/src (not committed).
set -e
cd "$(dirname "$0")"
mkdir -p src
if [ ! -d src/lua-5.4.7 ]; then
    curl -fsSL https://www.lua.org/ftp/lua-5.4.7.tar.gz -o src/lua.tar.gz
    echo "9fbf5e28ef86c69858f6d3d34eccc32e911c1a28b4120ff3e84aaa70cfbf1e30  src/lua.tar.gz" | sha256sum -c -
    tar -xzf src/lua.tar.gz -C src
    rm src/lua.tar.gz
fi
