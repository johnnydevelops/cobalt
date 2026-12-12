"""Pack a GGUF model into the Rojo place (place/model, not in git), then build:
    python3 make_place.py <model.gguf> && rojo build default.project.json -o chat.rbxl

Each chunk is an independent zstd frame, base64-encoded into a ModuleScript (M001...); the
server decodes them with EncodingService (Base64Decode, then DecompressBuffer). The format is
the one Platina's examples/llm uses."""
import base64, json, os, sys
import zstandard

CHUNK = 4 * 1024 * 1024
here = os.path.dirname(os.path.abspath(__file__))
out = os.path.join(here, "place", "model")
os.makedirs(out, exist_ok=True)
for f in os.listdir(out):
    os.remove(os.path.join(out, f))
cctx = zstandard.ZstdCompressor(level=19)
raw = open(sys.argv[1], "rb").read()
n = 0
for i in range(0, len(raw), CHUNK):
    z = cctx.compress(raw[i:i + CHUNK])
    name = f"M{i // CHUNK + 1:03d}"
    open(os.path.join(out, name + ".luau"), "w").write(f'return "{base64.b64encode(z).decode()}"\n')
    n += 1
json.dump({"className": "Folder", "attributes": {"ModelSize": len(raw), "ModelParts": n}},
          open(os.path.join(out, "init.meta.json"), "w"))
total = sum(os.path.getsize(os.path.join(out, f)) for f in os.listdir(out))
print(f"model {len(raw) / 1e6:.1f} MB in {n} parts; {total / 1e6:.1f} MB of modules")
