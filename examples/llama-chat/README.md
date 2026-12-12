# llama.cpp in Roblox

[llama.cpp](https://github.com/ggml-org/llama.cpp) (C and C++) compiled to Luau by Cobalt,
chatting in Roblox with
**[SmolLM2-135M-Instruct](https://huggingface.co/HuggingFaceTB/SmolLM2-135M-Instruct)**
(Apache-2.0) or another small GGUF chat model. The model runs on the server and replies stream
to a chat UI on each client. The UI is a port of Platina's `examples/llm`.

- llama.cpp is unmodified apart from `patch_llama.py`: a model path `host:<name>` is a buffer
  the host filled, read through `fmemopen` and "mapped" as the buffer itself, so the weights
  are used in place.
- ggml's CPU backend runs its generic code (no SIMD) on one thread, in Cobalt's POSIX mode.
- About 3.4 tokens/s for replies under Lune with the Q4_0 model.

## Build

```sh
./build.sh          # fetches llama.cpp (tag b13209), patches and builds it -> out/llama_chat/
```

## Get a model

```sh
curl -LO https://huggingface.co/bartowski/SmolLM2-135M-Instruct-GGUF/resolve/main/SmolLM2-135M-Instruct-Q4_0.gguf
```

## Run under Lune

```sh
lune run run.luau SmolLM2-135M-Instruct-Q4_0.gguf "What is the capital of France?" "Tell me a joke."
```

## Roblox place

```sh
python3 make_place.py SmolLM2-135M-Instruct-Q4_0.gguf   # zstd chunks -> place/model (~115 MB)
rojo build default.project.json -o chat.rbxl
```

The place's only Luau is `require(LLM).server()` in a Script and `require(LLM).client()` in a
LocalScript. Everything else is C++, in [`chat.cpp`](chat.cpp), using `<roblox.hpp>`:

- On startup, the server decodes the chunks with `EncodingService` (`Base64Decode`, then zstd
  `DecompressBuffer`), loads the model and creates the RemoteEvents. The weights stay in
  `ServerStorage`.
- A message is read eight tokens at a time, and the server yields between steps, so it never
  holds the server for long.
- Each token of the reply goes to every client as it's generated.

Open `chat.rbxl` in Studio, press Play, and type a message.
