#include <stddef.h>
#include <stdint.h>
#include <elf.h>
/* Program entry: musl's __libc_start_main expects argv, the environment and the auxiliary
 * vector laid out one after another, as the Linux kernel leaves them on the initial stack. */
int __libc_start_main(int (*)(int, char **, char **), int, char **, void (*)(void), void (*)(void), void (*)(void));

/* the thread-local image, from Cobalt's linker */
extern char __cobalt_tls_start[], __cobalt_tls_end[], __cobalt_tls_align[];
/* thread-local address = @g + __cobalt_tls_k + thread pointer (0 before startup: the image) */
uintptr_t __cobalt_tls_k;

static Elf32_Phdr phdrs[1];
static unsigned char random_bytes[16];
static char prog[] = "program";
static char *initial[] = {
    prog, 0, /* argv */
    0, /* environment */
    (char *)AT_PHDR, (char *)phdrs, (char *)AT_PHNUM, (char *)1, (char *)AT_PHENT, (char *)sizeof(Elf32_Phdr),
    (char *)AT_PAGESZ, (char *)4096, (char *)AT_RANDOM, (char *)random_bytes, 0, 0};

int __cobalt_start_main(int (*main)(int, char **, char **)) {
    uintptr_t image = (uintptr_t)__cobalt_tls_start, size = (uintptr_t)(__cobalt_tls_end - __cobalt_tls_start);
    uintptr_t align = (uintptr_t)__cobalt_tls_align;
    phdrs[0] = (Elf32_Phdr){.p_type = PT_TLS, .p_vaddr = image, .p_filesz = size, .p_memsz = size, .p_align = align};
    /* musl puts the copy for each thread at tp - offset (TLS below the thread pointer) */
    uintptr_t offset = size + ((-size - image) & (align - 1));
    __cobalt_tls_k = (uintptr_t)0 - offset - image;
    for (int i = 0; i < 16; i++) random_bytes[i] = (unsigned char)(i * 73 + 41);
    return __libc_start_main(main, 1, initial, 0, 0, 0);
}
