/* mapping a file (a private copy on Cobalt), as GLib's GMappedFile does */
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <unistd.h>
int main(void) {
    char path[64];
    snprintf(path, sizeof path, "/tmp/cobalt_mmap_%d", (int)getpid());
    int fd = open(path, O_CREAT | O_RDWR | O_TRUNC, 0644);
    for (int i = 0; i < 2000; i++) dprintf(fd, "%04d,", i);
    struct stat st;
    fstat(fd, &st);
    char *m = mmap(0, st.st_size, PROT_READ, MAP_PRIVATE, fd, 0);
    if (m == MAP_FAILED) { perror("mmap"); return 1; }
    printf("size=%lld start=%.8s end=%.8s\n", (long long)st.st_size, m, m + st.st_size - 8);
    char *m2 = mmap(0, 4096, PROT_READ, MAP_PRIVATE, fd, 4096);
    printf("at 4096: %.12s\n", m2);
    munmap(m, st.st_size);
    munmap(m2, 4096);
    close(fd);
    unlink(path);
    return 0;
}
