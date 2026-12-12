#!/bin/sh
# Builds out/llama_chat.luau (a folder module: init.luau and its chunks): llama.cpp, fetched and
# patched (patch_llama.py), with ggml's CPU backend and its generic code, and chat.cpp, all in
# Cobalt's POSIX mode.
set -e
cd "$(dirname "$0")"
TAG=b13209
CB=$(cd "${COBALT_BIN:-../../target/release}" && pwd)
[ -d llama.cpp ] || git clone -q --depth 1 --branch $TAG https://github.com/ggml-org/llama.cpp llama.cpp
python3 patch_llama.py llama.cpp
# float intermediates may stay in double precision (Cobalt rounds them to single precision
# only where stored then: about 10% here); not -ffast-math, as attention masks with -INFINITY
FM="-fassociative-math -fno-signed-zeros -fno-trapping-math"
mkdir -p build out
cd build
# (an unknown processor: ggml's generic code, no SIMD intrinsics)
[ -f Makefile ] || cmake ../llama.cpp -G "Unix Makefiles" -DCMAKE_SYSTEM_NAME=Linux -DCMAKE_SYSTEM_PROCESSOR=cobalt \
    -DCMAKE_C_COMPILER=$CB/cobalt-cc -DCMAKE_CXX_COMPILER=$CB/cobalt-cxx \
    -DCMAKE_C_FLAGS="--posix -O2 $FM" -DCMAKE_CXX_FLAGS="--posix -O2 $FM" \
    -DCMAKE_TRY_COMPILE_TARGET_TYPE=STATIC_LIBRARY -DCMAKE_BUILD_TYPE=Release -DBUILD_SHARED_LIBS=OFF \
    -DGGML_NATIVE=OFF -DGGML_OPENMP=OFF -DGGML_BACKEND_DL=OFF -DGGML_CPU_ALL_VARIANTS=OFF -DGGML_LLAMAFILE=OFF \
    -DLLAMA_CURL=OFF -DLLAMA_OPENSSL=OFF -DLLAMA_BUILD_TESTS=OFF -DLLAMA_BUILD_EXAMPLES=OFF \
    -DLLAMA_BUILD_TOOLS=OFF -DLLAMA_BUILD_SERVER=OFF > cmake.log 2>&1 || { tail -20 cmake.log; exit 1; }
make -j"$(nproc)" llama > make.log 2>&1 || { grep -n " error:" make.log | head; exit 1; }
cd ..
$CB/cobalt-cxx --posix -O2 $FM -Illama.cpp/include -Illama.cpp/ggml/include -o out/llama_chat.luau chat.cpp \
    build/src/libllama.a $(find build/ggml -name 'libggml*.a' | sort)
