// llama.cpp chatting in Roblox: SmolLM2-135M-Instruct (or another small GGUF chat model) on the
// server, replies streamed to a chat UI on each client. The place's only Luau is
// `require(LLM).server()` in a Script and `require(LLM).client()` in a LocalScript; this file
// does everything else, as Platina's examples/llm does in Rust: loading the weights from
// ServerStorage.Model (base64 of zstd frames, see make_place.py), the RemoteEvents,
// generation, and the chat UI. `cli()` is the same chat under Lune (run.luau).
#include <roblox.hpp>

#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <deque>
#include <memory>
#include <string>
#include <vector>

#include "llama.h"

using namespace rbx;

static const int CONTEXT = 1024; // tokens of conversation the model keeps
static const int BATCH = 8;      // prompt tokens read per step (a step must not hold the server long)

double os_clock() LUAU_IMPORT("os.clock");
int buf_len(int h) LUAU_IMPORT("function(h) return buffer.len(rt_hget(h)) end");
void buf_copy(int h, void *dst) LUAU_IMPORT("function(h, p) buffer.copy(MEM, p, rt_hget(h)) end");
// (cli) the model Lune read: _G.LLAMA_MODEL
int cli_model_len() LUAU_IMPORT("function() return buffer.len(_G.LLAMA_MODEL) end");
void cli_model_copy(void *dst) LUAU_IMPORT("function(p) buffer.copy(MEM, p, _G.LLAMA_MODEL) end");
int cli_prompts() LUAU_IMPORT("function() return #_G.LLAMA_PROMPTS end");
// (cli) a benchmark: _G.LLAMA_BENCH tokens per message, greedy, past the end of the answer
int cli_bench() LUAU_IMPORT("function() return _G.LLAMA_BENCH or 0 end");
int cli_prompt(int i, char *p, int cap) LUAU_IMPORT(
    "function(i, p, cap) local s = _G.LLAMA_PROMPTS[i] if #s < cap then buffer.writestring(MEM, p, s) end return #s end");

// ggml can load backends from shared libraries; there are none here (the CPU one is built in)
extern "C" {
void *dlopen(const char *, int) { return nullptr; }
void *dlsym(void *, const char *) { return nullptr; }
int dlclose(void *) { return 0; }
char *dlerror(void) { return (char *)"no dynamic loading"; }
}

// The model's bytes, filled by the host (patch_llama.py: llama.cpp opens "host:model" as them,
// and uses the weights in place)
static void *model_data;
static size_t model_size;
extern "C" int host_data(const char *name, void **ptr, size_t *size) {
    if (!model_data || strcmp(name, "model") != 0) return -1;
    *ptr = model_data;
    *size = model_size;
    return 0;
}
static void *alloc_model(size_t n) {
    model_size = n;
    model_data = aligned_alloc(4096, (n + 4095) & ~(size_t)4095); // (ggml wants aligned tensors)
    return model_data;
}

// A conversation: the chat template's messages, the context and the sampler.
struct Conversation {
    llama_model *model = nullptr;
    llama_context *ctx = nullptr;
    llama_sampler *smpl = nullptr;
    const llama_vocab *vocab = nullptr;
    std::vector<llama_chat_message> messages;
    std::vector<char> formatted;
    int prev_len = 0;
    std::vector<llama_token> pending; // prompt tokens not read yet
    int total = 0;
    std::string reply;
    int bench_left = 0;

    int bench = 0; // (cli) generate exactly this many tokens, greedily

    bool load(std::string &err) {
        llama_log_set([](ggml_log_level level, const char *text, void *) {
            if (level >= GGML_LOG_LEVEL_ERROR) fprintf(stderr, "%s", text);
        }, nullptr);
        llama_model_params mp = llama_model_default_params();
        mp.load_mode = LLAMA_LOAD_MODE_MMAP; // (the host's buffer, used in place)
        model = llama_model_load_from_file("host:model", mp);
        if (!model) return err = "could not load the model", false;
        vocab = llama_model_get_vocab(model);
        llama_context_params cp = llama_context_default_params();
        cp.n_ctx = CONTEXT;
        cp.n_batch = BATCH;
        cp.n_threads = cp.n_threads_batch = 1; // (threads take turns in Luau)
        // the KV cache in float32: fp16 is converted on every read (and the values' sums on
        // every write), which made attention an eighth of the time
#ifndef KV_F16
        cp.type_k = cp.type_v = GGML_TYPE_F32;
        cp.flash_attn_type = LLAMA_FLASH_ATTN_TYPE_DISABLED; // (it wants fp16 keys and values)
#endif
        ctx = llama_init_from_model(model, cp);
        if (!ctx) return err = "could not create the context", false;
        smpl = llama_sampler_chain_init(llama_sampler_chain_default_params());
        if (bench) {
            llama_sampler_chain_add(smpl, llama_sampler_init_greedy());
            formatted.resize(llama_n_ctx(ctx));
            return true;
        }
        llama_sampler_chain_add(smpl, llama_sampler_init_top_k(40));
        llama_sampler_chain_add(smpl, llama_sampler_init_temp(0.7f));
        llama_sampler_chain_add(smpl, llama_sampler_init_dist((uint32_t)(os_clock() * 1e6)));
        formatted.resize(llama_n_ctx(ctx));
        return true;
    }

    int format(bool add_assistant) {
        const char *tmpl = llama_model_chat_template(model, nullptr);
        int n = llama_chat_apply_template(tmpl, messages.data(), messages.size(), add_assistant, formatted.data(), formatted.size());
        if (n > (int)formatted.size()) {
            formatted.resize(n);
            n = llama_chat_apply_template(tmpl, messages.data(), messages.size(), add_assistant, formatted.data(), formatted.size());
        }
        return n;
    }

    void reset() {
        llama_memory_clear(llama_get_memory(ctx), true);
        for (auto &m : messages) free(const_cast<char *>(m.content));
        messages.clear();
        prev_len = 0;
        pending.clear();
    }

    // a user's message: its prompt tokens are read by the next steps
    bool user(const std::string &text) {
        messages.push_back({"user", strdup(text.c_str())});
        int n = format(true);
        if (n < 0) return false;
        std::string prompt(formatted.begin() + prev_len, formatted.begin() + n);
        bool first = llama_memory_seq_pos_max(llama_get_memory(ctx), 0) == -1;
        int k = -llama_tokenize(vocab, prompt.c_str(), prompt.size(), nullptr, 0, first, true);
        pending.resize(k);
        if (llama_tokenize(vocab, prompt.c_str(), prompt.size(), pending.data(), k, first, true) < 0) return false;
        total = k;
        reply.clear();
        bench_left = bench;
        return true;
    }

    int used() { return llama_memory_seq_pos_max(llama_get_memory(ctx), 0) + 1; }

    // One step: a batch of the prompt, or one token of the reply. 1: more to come, 0: the
    // reply is done, -1: the context is full (the conversation is reset), -2: an error.
    int step(std::string *piece) {
        if (!pending.empty()) {
            int n = pending.size() < (size_t)BATCH ? (int)pending.size() : BATCH;
            if (used() + n > CONTEXT) return reset(), -1;
            if (llama_decode(ctx, llama_batch_get_one(pending.data(), n))) return -2;
            pending.erase(pending.begin(), pending.begin() + n);
            if (!pending.empty()) return 1;
        }
        llama_token t = llama_sampler_sample(smpl, ctx, -1);
        if (bench ? bench_left-- <= 0 : llama_vocab_is_eog(vocab, t)) {
            messages.push_back({"assistant", strdup(reply.c_str())});
            prev_len = format(false);
            return 0;
        }
        char buf[256];
        int n = llama_token_to_piece(vocab, t, buf, sizeof buf, 0, true);
        if (n < 0) return -2;
        piece->assign(buf, n);
        reply += *piece;
        if (used() + 1 > CONTEXT) return reset(), -1;
        if (llama_decode(ctx, llama_batch_get_one(&t, 1))) return -2;
        return 1;
    }
};

// The model's chunk modules `M001..` (base64 of zstd frames) into one buffer.
static bool load_chunks(Instance folder, int parts, size_t size, const std::function<void(const std::string &)> &status) {
    char *bytes = (char *)alloc_model(size);
    if (!bytes) return false;
    EncodingService enc = EncodingService::Get();
    Value fromstring = Value::Global("buffer").Get("fromstring");
    Value require = Value::Global("require");
    size_t at = 0;
    double t0 = os_clock();
    for (int i = 1; i <= parts; i++) {
        char name[16];
        snprintf(name, sizeof name, "M%03d", i);
        Instance module = folder.WaitForChild(name, 60);
        if (module.IsNil()) return false;
        // (a throwaway copy: require() would keep each chunk's base64 alive)
        Instance copy = module.Clone();
        Value b64 = require.Call(copy)[1];
        copy.Destroy();
        Value packed = enc.Base64Decode(fromstring.Call(b64)[1]);
        Value raw = enc.DecompressBuffer(packed, Enum::CompressionAlgorithm::Zstd);
        size_t n = (size_t)buf_len(raw.handle());
        if (at + n > size) return false;
        buf_copy(raw.handle(), bytes + at);
        at += n;
        char s[80];
        snprintf(s, sizeof s, "loading the model %d/%d (%.0fs)", i, parts, os_clock() - t0);
        status(s);
        task::wait(0);
    }
    return at == size;
}

static Value message(const char *kind, const std::string &text) {
    Value t = Value::Table();
    t.SetIndex(1, kind);
    t.SetIndex(2, text);
    return t;
}

extern "C" COBALT_EXPORT(server) void server() {
    Folder remotes = Folder::New();
    remotes.Name("ChatRemotes");
    RemoteEvent ask = RemoteEvent::New();
    ask.Name("Ask");
    ask.Parent(remotes);
    RemoteEvent token = RemoteEvent::New(); // {kind, text}: "text" | "status" | "done" | "user"
    token.Name("Token");
    token.Parent(remotes);
    remotes.Parent(ReplicatedStorage::Get());
    auto fire = [token](const char *kind, const std::string &text) { token.FireAllClients(message(kind, text)); };
    auto status = [fire](const std::string &s) {
        printf("[chat] %s\n", s.c_str());
        fire("status", s);
    };

    task::wait(5); // (let the first-load hitch settle)
    Instance folder = ServerStorage::Get().WaitForChild("Model", 60);
    if (folder.IsNil()) return status("no ServerStorage.Model (make_place.py)");
    int parts = (int)folder.GetAttribute("ModelParts").AsNumber();
    size_t size = (size_t)folder.GetAttribute("ModelSize").AsNumber();
    if (!load_chunks(folder, parts, size, status)) return status("the model's chunks didn't load");
    static Conversation chat;
    std::string err;
    if (!chat.load(err)) return status(err);
    status("ready: ask me something");

    static std::deque<std::pair<std::string, std::string>> queue;
    ask.OnServerEvent().Connect([](Player player, Value text) {
        std::string s = text.AsString();
        if (!s.empty() && s.size() <= 500) queue.emplace_back(player.IsNil() ? "" : player.DisplayName(), s);
    });
    for (;;) {
        if (queue.empty()) {
            task::wait(0.1);
            continue;
        }
        auto [name, text] = queue.front();
        queue.pop_front();
        fire("user", name + ": " + text);
        if (!chat.user(text)) {
            status("the message didn't fit the chat template");
            continue;
        }
        double t0 = os_clock();
        int n = 0, r;
        std::string piece;
        while ((r = chat.step(&piece)) == 1) {
            if (!chat.pending.empty()) {
                status("reading the prompt " + std::to_string(chat.total - (int)chat.pending.size()) + "/" + std::to_string(chat.total));
            } else if (!piece.empty()) {
                n++;
                fire("text", chat.reply);
                piece.clear();
            }
            task::wait(0);
        }
        fire("done", "");
        if (r == -1) {
            status("context full: conversation reset");
            continue;
        }
        if (r == -2) {
            status("generation failed");
            continue;
        }
        double dt = os_clock() - t0;
        char s[120];
        snprintf(s, sizeof s, "%d tokens in %.0fs (%.2f tok/s), context %d/%d", n, dt, n / (dt > 0 ? dt : 1), chat.used(), CONTEXT);
        status(s);
    }
}

extern "C" COBALT_EXPORT(client) void client() {
    Player player = Players::Get().LocalPlayer();
    ScreenGui gui = ScreenGui::New();
    gui.Name("LLMChat");
    gui.ResetOnSpawn(false);
    gui.IgnoreGuiInset(true);
    Frame bg = Frame::New();
    bg.Size(UDim2::fromScale(1, 1));
    bg.BackgroundColor3(Color3::fromRGB(24, 24, 28));
    bg.Parent(gui);

    static TextLabel status = TextLabel::New();
    status.Size(UDim2(1, -32, 0, 28));
    status.Position(UDim2::fromOffset(16, 8));
    status.BackgroundTransparency(1);
    status.TextColor3(Color3::fromRGB(150, 150, 160));
    status.Font(Enum::Font::Code);
    status.TextSize(16);
    status.TextXAlignment(Enum::TextXAlignment::Left);
    status.Text("waiting for the server...");
    status.Parent(bg);

    static ScrollingFrame log = ScrollingFrame::New();
    log.Size(UDim2(1, -32, 1, -100));
    log.Position(UDim2::fromOffset(16, 40));
    log.BackgroundTransparency(1);
    log.BorderSizePixel(0);
    log.ScrollBarThickness(6);
    log.AutomaticCanvasSize(Enum::AutomaticSize::Y);
    log.CanvasSize(UDim2());
    log.Parent(bg);
    UIListLayout layout = UIListLayout::New();
    layout.Padding(UDim(0, 10));
    layout.SortOrder(Enum::SortOrder::LayoutOrder);
    layout.Parent(log);

    static TextBox input = TextBox::New();
    input.Size(UDim2(1, -32, 0, 40));
    input.Position(UDim2(0, 16, 1, -52));
    input.BackgroundColor3(Color3::fromRGB(40, 40, 48));
    input.TextColor3(Color3(1, 1, 1));
    input.PlaceholderText("Message SmolLM (Enter to send)");
    input.PlaceholderColor3(Color3::fromRGB(120, 120, 130));
    input.Font(Enum::Font::Gotham);
    input.TextSize(18);
    input.ClearTextOnFocus(false);
    input.Text("");
    input.TextXAlignment(Enum::TextXAlignment::Left);
    input.Parent(bg);
    UICorner::New().Parent(input);
    UIPadding pad = UIPadding::New();
    pad.PaddingLeft(UDim(0, 10));
    pad.Parent(input);

    gui.Parent(player.WaitForChild("PlayerGui", 60));

    // the log: one TextLabel per message; the reply grows as it streams in
    static int order = 0;
    auto bubble = [](const std::string &text, bool user) {
        TextLabel t = TextLabel::New();
        t.LayoutOrder(++order);
        t.Size(UDim2(1, -12, 0, 0));
        t.AutomaticSize(Enum::AutomaticSize::Y);
        t.BackgroundTransparency(1);
        t.TextWrapped(true);
        t.RichText(false);
        t.Font(Enum::Font::Gotham);
        t.TextSize(18);
        t.TextXAlignment(Enum::TextXAlignment::Left);
        t.TextColor3(user ? Color3::fromRGB(130, 180, 255) : Color3::fromRGB(235, 235, 240));
        t.Text(text);
        t.Parent(log);
        return t;
    };

    Instance remotes = ReplicatedStorage::Get().WaitForChild("ChatRemotes", 120);
    static RemoteEvent ask = remotes.WaitForChild("Ask", 60).Cast<RemoteEvent>();
    RemoteEvent token = remotes.WaitForChild("Token", 60).Cast<RemoteEvent>();

    static TextLabel current;
    token.OnClientEvent().Connect([bubble](Value m) {
        std::string kind = m[1].AsString(), text = m[2].AsString();
        if (kind == "status") {
            status.Text(text);
        } else if (kind == "user") {
            bubble(text, true);
            current = bubble("SmolLM: ...", false);
        } else if (kind == "text" && !current.IsNil()) {
            current.Text("SmolLM: " + text);
            log.CanvasPosition(Vector2(0, 1e9));
        } else if (kind == "done") {
            current = TextLabel();
        }
    });
    input.FocusLost().Connect([](bool enter, InputObject) {
        std::string text = input.Text();
        if (enter && !text.empty()) {
            ask.FireServer(Value(text));
            input.Text("");
        }
    });
}

// The same chat under Lune (run.luau): the model in _G.LLAMA_MODEL, the messages in
// _G.LLAMA_PROMPTS; the reply streams to standard output.
extern "C" COBALT_EXPORT(cli) void cli() {
    size_t n = (size_t)cli_model_len();
    void *p = alloc_model(n);
    if (!p) return (void)fprintf(stderr, "out of memory\n");
    cli_model_copy(p);
    Conversation chat;
    chat.bench = cli_bench();
    std::string err;
    if (!chat.load(err)) return (void)fprintf(stderr, "%s\n", err.c_str());
    for (int i = 1; i <= cli_prompts(); i++) {
        std::string text(cli_prompt(i, nullptr, 0), '\0');
        cli_prompt(i, text.data(), (int)text.size() + 1);
        printf("> %s\n", text.c_str());
        fflush(stdout);
        if (!chat.user(text)) return (void)fprintf(stderr, "template failed\n");
        double t0 = os_clock(), tp = 0;
        int tokens = 0, r, prompt = chat.total;
        std::string piece;
        while ((r = chat.step(&piece)) == 1) {
            if (tp == 0 && chat.pending.empty()) tp = os_clock();
            if (!piece.empty()) {
                tokens++;
                fputs(piece.c_str(), stdout);
                fflush(stdout);
                piece.clear();
            }
        }
        double dt = os_clock() - t0, dg = os_clock() - (tp ? tp : t0);
        printf("\n[%d tokens in %.1fs: %.2f tok/s; prompt %d tokens in %.1fs%s]\n", tokens, dg, tokens / (dg > 0 ? dg : 1),
               prompt, dt - dg, r == -1 ? ", context full" : r == -2 ? ", failed" : "");
        fflush(stdout);
    }
}
