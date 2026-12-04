/* POSIX file APIs on Cobalt's in-memory file system (built with --posix: musl + kernel) */
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>
#include <poll.h>

static int cmp(const void *a, const void *b) { return strcmp(*(char *const *)a, *(char *const *)b); }

int main(void) {
    char dir[64];
    snprintf(dir, sizeof dir, "/tmp/cobalt_posix_%d", (int)getpid());
    if (mkdir(dir, 0755)) { printf("mkdir failed %d\n", errno); return 1; }
    char path[128];
    snprintf(path, sizeof path, "%s/a.txt", dir);
    int fd = open(path, O_CREAT | O_WRONLY | O_TRUNC, 0644);
    dprintf(fd, "line %d\nsecond %s\n", 42, "line");
    printf("lseek end=%ld\n", (long)lseek(fd, 0, SEEK_END));
    close(fd);
    FILE *f = fopen(path, "r");
    char buf[64];
    while (fgets(buf, sizeof buf, f)) printf("read: %s", buf);
    fclose(f);
    struct stat st;
    stat(path, &st);
    printf("size=%lld isreg=%d isdir=%d\n", (long long)st.st_size, S_ISREG(st.st_mode), S_ISDIR(st.st_mode));
    f = fopen(path, "a");
    fputs("appended\n", f);
    fclose(f);
    fd = open(path, O_RDONLY);
    char all[128] = {0};
    ssize_t n = read(fd, all, sizeof all - 1);
    printf("read %zd bytes, pread: ", n);
    char part[8] = {0};
    pread(fd, part, 6, 5);
    printf("[%s]\n", part);
    close(fd);
    for (int i = 0; i < 3; i++) {
        char p[160];
        snprintf(p, sizeof p, "%s/f%d", dir, i);
        close(open(p, O_CREAT | O_WRONLY, 0644));
    }
    char sub[128];
    snprintf(sub, sizeof sub, "%s/sub", dir);
    mkdir(sub, 0755);
    DIR *d = opendir(dir);
    char *names[16];
    int count = 0;
    struct dirent *e;
    while ((e = readdir(d)))
        if (e->d_name[0] != '.') names[count++] = strdup(e->d_name);
    closedir(d);
    qsort(names, count, sizeof *names, cmp);
    for (int i = 0; i < count; i++) { printf("entry %s\n", names[i]); free(names[i]); }
    char renamed[160];
    snprintf(renamed, sizeof renamed, "%s/b.txt", dir);
    printf("rename=%d exists_old=%d exists_new=%d\n", rename(path, renamed), access(path, F_OK) == 0, access(renamed, F_OK) == 0);
    printf("open missing: %d errno=%d\n", open("/definitely/missing", O_RDONLY), errno == ENOENT);
    printf("rmdir nonempty: %d errno=%d\n", rmdir(dir), errno == ENOTEMPTY);
    int p[2];
    pipe(p);
    write(p[1], "through a pipe", 14);
    struct pollfd pfd = {p[0], POLLIN, 0};
    printf("poll=%d revents_in=%d\n", poll(&pfd, 1, 0), (pfd.revents & POLLIN) != 0);
    char pb[32] = {0};
    read(p[0], pb, sizeof pb - 1);
    printf("pipe: %s\n", pb);
    close(p[0]);
    close(p[1]);
    fflush(stdout);
    int dupfd = dup(1);
    dprintf(dupfd, "via dup\n");
    close(dupfd);
    /* clean up (natively this ran on the real /tmp) */
    for (int i = 0; i < 3; i++) { char q[160]; snprintf(q, sizeof q, "%s/f%d", dir, i); unlink(q); }
    unlink(renamed);
    rmdir(sub);
    printf("rmdir=%d\n", rmdir(dir));
    return 0;
}
