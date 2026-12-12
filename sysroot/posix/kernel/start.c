#include <stddef.h>
#include <stdint.h>
#include <elf.h>
#include <stdlib.h>
#include <string.h>
#include <cobalt.h>
/* Program entry: musl's __libc_start_main expects argv, the environment and the auxiliary
 * vector laid out one after another, as the Linux kernel leaves them on the initial stack. */
int __libc_start_main(int (*)(int, char **, char **), int, char **, void (*)(void), void (*)(void), void (*)(void));

/* the thread-local image, from Cobalt's linker */
extern char __cobalt_tls_start[], __cobalt_tls_end[], __cobalt_tls_align[];
/* thread-local address = @g + __cobalt_tls_k + thread pointer (0 before startup: the image) */
uintptr_t __cobalt_tls_k;

static Elf32_Phdr phdrs[2];
static unsigned char random_bytes[16];
static char prog[] = "program";

/* the command line: _G.COBALT_ARGS, a table of strings, if the caller set one */
int k_nargs(void) LUAU_IMPORT("function() local a = _G.COBALT_ARGS return if type(a) == 'table' then #a else 0 end");
int k_arg(int i, char *p, int cap) LUAU_IMPORT(
    "function(i, p, cap) local s = tostring(_G.COBALT_ARGS[i + 1]) "
    "if #s < cap then buffer.writestring(MEM, p, s) buffer.writeu8(MEM, p + #s, 0) end return #s end");

/* argv, the environment and the auxiliary vector, as the Linux kernel leaves them */
static int start_vector(char ***out) {
    uintptr_t image = (uintptr_t)__cobalt_tls_start, size = (uintptr_t)(__cobalt_tls_end - __cobalt_tls_start);
    uintptr_t align = (uintptr_t)__cobalt_tls_align;
    phdrs[0] = (Elf32_Phdr){.p_type = PT_TLS, .p_vaddr = image, .p_filesz = size, .p_memsz = size, .p_align = align};
    /* thread stacks default to 1 MiB, like the main shadow stack (musl's default is 128 KiB,
     * and Cobalt frames can be larger than native ones) */
    phdrs[1] = (Elf32_Phdr){.p_type = PT_GNU_STACK, .p_memsz = 8 << 20, .p_flags = PF_R | PF_W};
    /* musl puts the copy for each thread at tp - offset (TLS below the thread pointer) */
    uintptr_t offset = size + ((-size - image) & (align - 1));
    __cobalt_tls_k = (uintptr_t)0 - offset - image;
    for (int i = 0; i < 16; i++) random_bytes[i] = (unsigned char)(i * 73 + 41);
    int argc = k_nargs();
    if (argc < 1) argc = 1;
    /* argv, NULL, envp (empty), NULL, auxv pairs, AT_NULL: as on the initial stack */
    char **v = malloc(sizeof(char *) * (argc + 16));
    for (int i = 0; i < argc; i++) {
        int n = k_nargs() ? k_arg(i, 0, 0) : 7;
        v[i] = malloc(n + 1);
        if (k_nargs()) k_arg(i, v[i], n + 1);
        else memcpy(v[i], prog, sizeof prog);
    }
    char **p = v + argc;
    *p++ = 0; /* end of argv */
    *p++ = 0; /* empty environment */
    size_t aux[] = {AT_PHDR, (size_t)phdrs, AT_PHNUM, 2, AT_PHENT, sizeof(Elf32_Phdr), AT_PAGESZ, 4096, AT_RANDOM, (size_t)random_bytes, 0, 0};
    memcpy(p, aux, sizeof aux);
    *out = v;
    return argc;
}

int __cobalt_start_main(int (*main)(int, char **, char **)) {
    char **v;
    int argc = start_vector(&v);
    return __libc_start_main(main, argc, v, 0, 0, 0);
}

/* A program without main, used through its exports: the module runs this when it loads, to
 * set up the C library and run the constructors as musl's startup does before main. */
void __init_libc(char **envp, char *pn);
void __libc_start_init(void);
void __cobalt_start_exports(void) {
    char **v;
    int argc = start_vector(&v);
    __init_libc(v + argc + 1, v[0]);
    __libc_start_init();
}

/* Static constructors run from musl's startup (after the C library is ready), not when the
 * module loads: musl calls _init, and __cobalt_ctors is the linker's constructor list. */
void __cobalt_ctors(void);
void _init(void) { __cobalt_ctors(); }

/* C++ static destructors register with __cxa_atexit against this (a program is one module) */
void *__dso_handle = &__dso_handle;
