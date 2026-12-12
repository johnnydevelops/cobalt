#!/usr/bin/env python3
"""Patches llama.cpp (idempotent) so that a model can come from memory the host filled: a path
"host:<name>" is the buffer host_data() gives (chat.cpp). ggml_fopen reads it through fmemopen,
and llama_mmap "maps" it as the buffer itself, so the weights are used where they are."""
import sys

D = sys.argv[1]
DECL = """
/* (Cobalt example) model data the host keeps in memory: "host:<name>" paths */
#ifdef __cplusplus
extern "C"
#endif
int host_data(const char * name, void ** ptr, size_t * size);
"""


def patch(path, subs):
    p = D + "/" + path
    s = open(p).read()
    if "host_data(" in s:
        return
    for old, new in subs:
        assert s.count(old) == 1, (path, old)
        s = s.replace(old, new)
    open(p, "w").write(s)


patch("ggml/src/ggml.c", [
    ("""FILE * ggml_fopen(const char * fname, const char * mode) {
#ifdef _WIN32""", DECL + """
FILE * ggml_fopen(const char * fname, const char * mode) {
    if (strncmp(fname, "host:", 5) == 0) {
        void * p;
        size_t n;
        if (host_data(fname + 5, &p, &n) != 0) {
            errno = ENOENT;
            return NULL;
        }
        return fmemopen(p, n, "rb");
    }
#ifdef _WIN32"""),
])

patch("src/llama-mmap.cpp", [
    ("""struct llama_file::impl {""", DECL + """
struct llama_file::impl {"""),
    ("""    impl(struct llama_file * file, size_t prefetch, bool numa, const llama_mmap::ranges & lazy_ranges) {
        size = file->size();
        int fd = file->file_id();""", """    bool host = false; // the host's data: the buffer itself, never unmapped

    impl(struct llama_file * file, size_t prefetch, bool numa, const llama_mmap::ranges & lazy_ranges) {
        if (strncmp(file->path(), "host:", 5) == 0) {
            if (host_data(file->path() + 5, &addr, &size) != 0) {
                throw std::runtime_error(format("%s: the host has no such data", file->path()));
            }
            host = true;
            return;
        }
        size = file->size();
        int fd = file->file_id();"""),
    ("""    void unmap_fragment(size_t first, size_t last) {
        int page_size = sysconf(_SC_PAGESIZE);""", """    void unmap_fragment(size_t first, size_t last) {
        if (host) {
            return;
        }
        int page_size = sysconf(_SC_PAGESIZE);"""),
])
