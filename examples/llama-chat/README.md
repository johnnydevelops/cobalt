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
- With the Q8_0 model: about 6 tokens/s for replies under Lune on a performance core, 4.8 on
  an efficiency core. Q4_0 is about half that (its 4-bit weights take more work to unpack than
  they save in reading).
- ggml is built with `-fassociative-math`, so Cobalt keeps float intermediates in double
  precision (no rounding to single precision between operations), and the KV cache is float32
  with flash attention off: llama.cpp's CPU flash attention wants fp16 keys and values, which
  Luau converts one at a time. Together: about a third faster.

## Build

```sh
./build.sh          # fetches llama.cpp (tag b13209), patches and builds it -> out/llama_chat/
```

## Get a model

```sh
curl -LO https://huggingface.co/bartowski/SmolLM2-135M-Instruct-GGUF/resolve/main/SmolLM2-135M-Instruct-Q8_0.gguf
```

## Run under Lune

```sh
lune run run.luau SmolLM2-135M-Instruct-Q8_0.gguf "What is the capital of France?" "Tell me a joke."
```

## Performance notes

Nearly all the time (95% of the work) is in one kernel, ggml's `ggml_vec_dot_q8_0_q8_0`: for
each row of each weight matrix, 32 int8 products per block. It compiles to two `buffer.readi8`s,
a multiply and an add per weight, which is about what Luau's native code can do: around 1.1
billion multiply-adds per second here. Four accumulators, addresses computed once per block,
or two rows per call (ggml's `nrc`) gain nothing measurable; packing two rows' weights into one
integer, so that one multiply gives two products, gains about 30% on the kernel at the cost of
twice the weight memory.

## Roblox place

```sh
python3 make_place.py SmolLM2-135M-Instruct-Q8_0.gguf   # zstd chunks -> place/model (~160 MB)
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
