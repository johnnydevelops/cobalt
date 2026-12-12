/* In-memory file system, file descriptors, pipes, eventfd and poll. */
#include "kernel.h"
#include <sys/types.h>
#include "kstat.h"
#include <fcntl.h>
#include <poll.h>
#include <dirent.h>
#include <sys/stat.h>
#include <sys/uio.h>
#include <sys/ioctl.h>
#include <string.h>
#include <time.h>
#include <sys/epoll.h>

enum { N_DIR = 1, N_REG, N_CHR, N_PIPE, N_EVENT, N_EPOLL };
enum { DEV_NULL = 1, DEV_ZERO, DEV_RANDOM, DEV_CONSOLE };

struct node {
    int kind, dev;
    unsigned mode, nlink;
    long long ino, mtime;
    unsigned char *data;
    size_t size, cap;
    struct node *parent;
    struct dirent_k { char *name; struct node *node; } *ents;
    int nents, capents;
    /* pipes and eventfd */
    int readers, writers;
    size_t rpos;
    unsigned long long counter;
};

struct file {
    struct node *node;
    long long off;
    int flags, refs, console_fd;
    int dirpos;
};

#define MAXFD 1024
static struct file *fds[MAXFD];
static int cloexec[MAXFD];
static struct node *root, *cwd;
static long long next_ino = 1;

static char *k_strdup(const char *s) {
    size_t n = k_strlen(s) + 1;
    char *d = k_alloc(8, n);
    k_memcpy(d, s, n);
    return d;
}

static struct node *new_node(int kind, unsigned mode) {
    struct node *n = k_alloc(8, sizeof *n);
    k_memset(n, 0, sizeof *n);
    n->kind = kind;
    n->mode = mode;
    n->nlink = 1;
    n->ino = next_ino++;
    n->mtime = (long long)k_wall();
    return n;
}

static int grow(unsigned char **buf, size_t *cap, size_t need) {
    if (need <= *cap) return 0;
    size_t c = *cap ? *cap : 64;
    while (c < need) c *= 2;
    unsigned char *nb = k_alloc(8, c);
    if (!nb) return -ENOMEM;
    if (*buf) {
        k_memcpy(nb, *buf, *cap);
        k_free(*buf);
    }
    k_memset(nb + *cap, 0, c - *cap);
    *buf = nb;
    *cap = c;
    return 0;
}

static struct node *lookup_in(struct node *dir, const char *name, size_t len) {
    if (len == 1 && name[0] == '.') return dir;
    if (len == 2 && name[0] == '.' && name[1] == '.') return dir->parent ? dir->parent : dir;
    for (int i = 0; i < dir->nents; i++)
        if (dir->ents[i].name && k_strlen(dir->ents[i].name) == len && !memcmp(dir->ents[i].name, name, len)) return dir->ents[i].node;
    return 0;
}

static void link_in(struct node *dir, const char *name, size_t len, struct node *n) {
    if (dir->nents == dir->capents) {
        int nc = dir->capents ? dir->capents * 2 : 8;
        struct dirent_k *ne = k_alloc(8, nc * sizeof *ne);
        if (dir->ents) {
            k_memcpy(ne, dir->ents, dir->nents * sizeof *ne);
            k_free(dir->ents);
        }
        dir->ents = ne;
        dir->capents = nc;
    }
    char *nm = k_alloc(8, len + 1);
    k_memcpy(nm, name, len);
    nm[len] = 0;
    dir->ents[dir->nents].name = nm;
    dir->ents[dir->nents].node = n;
    dir->nents++;
    if (n->kind == N_DIR) n->parent = dir;
}

static int unlink_in(struct node *dir, struct node *n) {
    for (int i = 0; i < dir->nents; i++)
        if (dir->ents[i].node == n) {
            k_free(dir->ents[i].name);
            dir->ents[i] = dir->ents[dir->nents - 1];
            dir->nents--;
            n->nlink--;
            return 0;
        }
    return -ENOENT;
}

/* Files the host provides before the program starts: _G.COBALT_FILES, a table of
 * path -> contents (strings). Under Lune a runner can fill it from disk; in Roblox it can come
 * from ModuleScripts or assets. */
#define FILES_SORTED "local t = {} for k in _G.COBALT_FILES do table.insert(t, k) end table.sort(t) "
int k_nfiles(void) LUAU_IMPORT("function() if type(_G.COBALT_FILES) ~= 'table' then return 0 end " FILES_SORTED "return #t end");
int k_file_name(int i, char *p, int cap) LUAU_IMPORT(
    "function(i, p, cap) " FILES_SORTED "local s = t[i + 1] "
    "if #s < cap then buffer.writestring(MEM, p, s) buffer.writeu8(MEM, p + #s, 0) end return #s end");
int k_file_size(int i) LUAU_IMPORT("function(i) " FILES_SORTED "return #_G.COBALT_FILES[t[i + 1]] end");
void k_file_data(int i, void *p) LUAU_IMPORT("function(i, p) " FILES_SORTED "buffer.writestring(MEM, p, _G.COBALT_FILES[t[i + 1]]) end");

static void preload(void) {
    int n = k_nfiles();
    for (int i = 0; i < n; i++) {
        int len = k_file_name(i, 0, 0);
        char *path = k_alloc(8, (size_t)len + 1);
        k_file_name(i, path, len + 1);
        /* create the parent directories, then the file */
        struct node *dir = path[0] == '/' ? root : cwd;
        char *p = path;
        for (;;) {
            while (*p == '/') p++;
            char *e = p;
            while (*e && *e != '/') e++;
            if (!*e) break;
            struct node *c = lookup_in(dir, p, (size_t)(e - p));
            if (!c) {
                c = new_node(N_DIR, S_IFDIR | 0755);
                link_in(dir, p, (size_t)(e - p), c);
            }
            dir = c;
            p = e;
        }
        struct node *f = lookup_in(dir, p, k_strlen(p));
        if (!f) {
            f = new_node(N_REG, S_IFREG | 0644);
            link_in(dir, p, k_strlen(p), f);
        }
        size_t size = (size_t)k_file_size(i);
        f->size = 0;
        if (size && !grow(&f->data, &f->cap, size)) {
            k_file_data(i, f->data);
            f->size = size;
        }
        k_free(path);
    }
}

static void init_fs(void) {
    if (root) return;
    root = new_node(N_DIR, S_IFDIR | 0755);
    root->parent = root;
    cwd = root;
    struct node *tmp = new_node(N_DIR, S_IFDIR | 01777);
    link_in(root, "tmp", 3, tmp);
    struct node *dev = new_node(N_DIR, S_IFDIR | 0755);
    link_in(root, "dev", 3, dev);
    static const struct { const char *name; int dev; } devs[] = {{"null", DEV_NULL}, {"zero", DEV_ZERO}, {"urandom", DEV_RANDOM}, {"random", DEV_RANDOM}, {"tty", DEV_CONSOLE}};
    for (unsigned i = 0; i < sizeof devs / sizeof *devs; i++) {
        struct node *n = new_node(N_CHR, S_IFCHR | 0666);
        n->dev = devs[i].dev;
        link_in(dev, devs[i].name, k_strlen(devs[i].name), n);
    }
    link_in(root, "home", 4, new_node(N_DIR, S_IFDIR | 0755));
    for (int fd = 0; fd < 3; fd++) {
        struct file *f = k_alloc(8, sizeof *f);
        k_memset(f, 0, sizeof *f);
        struct node *n = new_node(N_CHR, S_IFCHR | 0620);
        n->dev = DEV_CONSOLE;
        f->node = n;
        f->refs = 1;
        f->console_fd = fd;
        f->flags = fd == 0 ? O_RDONLY : O_WRONLY;
        fds[fd] = f;
    }
    preload();
}

/* Resolve a path. With `parent`, returns the directory and leaves the last component in
 * (*last, *lastlen); the last component need not exist. */
static int resolve(int dirfd, const char *path, int parent, struct node **out, const char **last, size_t *lastlen) {
    init_fs();
    if (!path) return -EFAULT;
    if (!*path) return -ENOENT;
    struct node *n;
    if (path[0] == '/') n = root;
    else if (dirfd == AT_FDCWD) n = cwd;
    else {
        if (dirfd < 0 || dirfd >= MAXFD || !fds[dirfd]) return -EBADF;
        n = fds[dirfd]->node;
    }
    const char *p = path;
    for (;;) {
        while (*p == '/') p++;
        if (!*p) {
            if (parent) { *out = n; *last = "."; *lastlen = 1; return 0; }
            *out = n;
            return 0;
        }
        const char *e = p;
        while (*e && *e != '/') e++;
        const char *q = e;
        while (*q == '/') q++;
        if (n->kind != N_DIR) return -ENOTDIR;
        if (!*q && parent) {
            *out = n;
            *last = p;
            *lastlen = (size_t)(e - p);
            return 0;
        }
        struct node *c = lookup_in(n, p, (size_t)(e - p));
        if (!c) return -ENOENT;
        n = c;
        p = e;
    }
}

static int new_fd(struct file *f, int min) {
    for (int i = min; i < MAXFD; i++)
        if (!fds[i]) {
            fds[i] = f;
            cloexec[i] = 0;
            return i;
        }
    return -EMFILE;
}

static struct file *new_file(struct node *n, int flags) {
    struct file *f = k_alloc(8, sizeof *f);
    k_memset(f, 0, sizeof *f);
    f->node = n;
    f->flags = flags;
    f->refs = 1;
    f->console_fd = -1;
    return f;
}

static long do_open(int dirfd, const char *path, int flags, unsigned mode) {
    struct node *dir;
    const char *last;
    size_t len;
    int r = resolve(dirfd, path, 1, &dir, &last, &len);
    if (r) return r;
    struct node *n = lookup_in(dir, last, len);
    if (n && (flags & O_CREAT) && (flags & O_EXCL)) return -EEXIST;
    if (!n) {
        if (!(flags & O_CREAT)) return -ENOENT;
        n = new_node(N_REG, S_IFREG | (mode & 07777));
        link_in(dir, last, len, n);
    }
    if ((flags & O_DIRECTORY) && n->kind != N_DIR) return -ENOTDIR;
    if (n->kind == N_DIR && (flags & O_ACCMODE) != O_RDONLY) return -EISDIR;
    if ((flags & O_TRUNC) && n->kind == N_REG) n->size = 0;
    struct file *f = new_file(n, flags);
    if (n->kind == N_CHR && n->dev == DEV_CONSOLE) f->console_fd = 1;
    int fd = new_fd(f, 0);
    if (fd >= 0 && (flags & O_CLOEXEC)) cloexec[fd] = 1;
    return fd;
}

static struct file *getf(long fd) {
    init_fs();
    if (fd < 0 || fd >= MAXFD) return 0;
    return fds[fd];
}

static void release(struct file *f) {
    if (--f->refs > 0) return;
    struct node *n = f->node;
    if (n->kind == N_PIPE) {
        if ((f->flags & O_ACCMODE) == O_RDONLY) n->readers--;
        else n->writers--;
    }
    k_free(f);
}

/* console input, buffered from the host */
static unsigned char con_in[4096];
static int con_pos, con_len, con_eof;

/* whether a console read would not block (data, or the end of the input) */
static int console_ready(void) {
    if (con_pos < con_len || con_eof) return 1;
    int r = k_console_read(con_in, (int)sizeof con_in);
    if (r == -2 || r == -1) return 0; /* nothing yet; or no host input: never readable */
    con_pos = 0;
    con_len = r > 0 ? r : 0;
    if (r == 0) con_eof = 1;
    return 1;
}

static long console_read(unsigned char *buf, size_t len) {
    if (!console_ready()) return k_has_input() ? -EAGAIN : 0;
    if (con_pos >= con_len) return 0;
    size_t n = (size_t)(con_len - con_pos);
    if (len < n) n = len;
    k_memcpy(buf, con_in + con_pos, n);
    con_pos += (int)n;
    return (long)n;
}

static long do_read(struct file *f, unsigned char *buf, size_t len, long long *offp) {
    struct node *n = f->node;
    long long off = offp ? *offp : f->off;
    switch (n->kind) {
    case N_DIR:
        return -EISDIR;
    case N_CHR:
        if (n->dev == DEV_ZERO) { k_memset(buf, 0, len); return (long)len; }
        if (n->dev == DEV_RANDOM) { for (size_t i = 0; i < len; i++) buf[i] = (unsigned char)(k_random() * 256); return (long)len; }
        if (n->dev == DEV_CONSOLE) return console_read(buf, len);
        return 0; /* null reads as end of file */
    case N_PIPE: {
        size_t avail = n->size - n->rpos;
        if (!avail) return n->writers ? -EAGAIN : 0;
        if (len > avail) len = avail;
        k_memcpy(buf, n->data + n->rpos, len);
        n->rpos += len;
        if (n->rpos == n->size) n->rpos = n->size = 0;
        return (long)len;
    }
    case N_EVENT:
        if (len < 8) return -EINVAL;
        if (!n->counter) return -EAGAIN;
        k_memcpy(buf, &n->counter, 8);
        n->counter = 0;
        return 8;
    default: {
        if (off >= (long long)n->size) return 0;
        size_t avail = n->size - (size_t)off;
        if (len > avail) len = avail;
        k_memcpy(buf, n->data + off, len);
        if (offp) *offp = off + (long long)len;
        else f->off = off + (long long)len;
        return (long)len;
    }
    }
}

static long do_write(struct file *f, const unsigned char *buf, size_t len, long long *offp) {
    struct node *n = f->node;
    if (f->console_fd >= 0) {
        k_console(f->console_fd == 2 ? 2 : 1, buf, (int)len);
        return (long)len;
    }
    switch (n->kind) {
    case N_DIR:
        return -EISDIR;
    case N_CHR:
        return (long)len;
    case N_PIPE:
        if (!n->readers) return -EPIPE;
        if (grow(&n->data, &n->cap, n->size + len)) return -ENOMEM;
        k_memcpy(n->data + n->size, buf, len);
        n->size += len;
        return (long)len;
    case N_EVENT: {
        unsigned long long v;
        if (len < 8) return -EINVAL;
        k_memcpy(&v, buf, 8);
        n->counter += v;
        return 8;
    }
    default: {
        long long off = offp ? *offp : ((f->flags & O_APPEND) ? (long long)n->size : f->off);
        if (grow(&n->data, &n->cap, (size_t)off + len)) return -ENOMEM;
        k_memcpy(n->data + off, buf, len);
        if ((size_t)off + len > n->size) n->size = (size_t)off + len;
        n->mtime = (long long)k_wall();
        if (offp) *offp = off + (long long)len;
        else f->off = off + (long long)len;
        return (long)len;
    }
    }
}

static void fill_stat(struct node *n, struct kstat *st) {
    k_memset(st, 0, sizeof *st);
    st->st_dev = 1;
    st->st_ino = n->ino;
    st->st_mode = n->mode;
    st->st_nlink = n->nlink;
    st->st_size = n->kind == N_REG ? (long long)n->size : 0;
    st->st_blksize = 4096;
    st->st_blocks = (st->st_size + 511) / 512;
    st->st_atime_sec = st->st_mtime_sec = st->st_ctime_sec = n->mtime;
    if (n->kind == N_CHR) st->st_rdev = n->dev;
}

static int epoll_any_ready(struct node *ep);

static long do_poll(struct pollfd *p, unsigned long nfds) {
    long ready = 0;
    for (unsigned long i = 0; i < nfds; i++) {
        p[i].revents = 0;
        struct file *f = getf(p[i].fd);
        if (p[i].fd < 0) continue;
        if (!f) { p[i].revents = POLLNVAL; ready++; continue; }
        struct node *n = f->node;
        short ev = 0;
        if (n->kind == N_PIPE) {
            if (n->size > n->rpos) ev |= POLLIN;
            if (!n->writers && (f->flags & O_ACCMODE) == O_RDONLY) ev |= POLLHUP;
            if (n->readers) ev |= POLLOUT;
        } else if (n->kind == N_EPOLL) {
            if (epoll_any_ready(n)) ev |= POLLIN;
        } else if (n->kind == N_EVENT) {
            if (n->counter) ev |= POLLIN;
            ev |= POLLOUT;
        } else if (f->console_fd == 0 || (n->kind == N_CHR && n->dev == DEV_CONSOLE)) {
            if (console_ready()) ev |= POLLIN;
            ev |= POLLOUT;
        } else {
            ev |= POLLIN | POLLOUT;
        }
        p[i].revents = ev & (p[i].events | POLLHUP | POLLERR | POLLNVAL);
        if (p[i].revents) ready++;
    }
    return ready;
}

static long do_getdents(struct file *f, unsigned char *buf, size_t len) {
    struct node *n = f->node;
    if (n->kind != N_DIR) return -ENOTDIR;
    size_t used = 0;
    for (;;) {
        int i = f->dirpos;
        const char *name;
        struct node *c;
        if (i == 0) { name = "."; c = n; }
        else if (i == 1) { name = ".."; c = n->parent ? n->parent : n; }
        else if (i - 2 < n->nents) { name = n->ents[i - 2].name; c = n->ents[i - 2].node; }
        else break;
        size_t nl = k_strlen(name);
        size_t reclen = (19 + nl + 1 + 7) & ~(size_t)7;
        if (used + reclen > len) {
            if (!used) return -EINVAL;
            break;
        }
        struct dirent *d = (struct dirent *)(buf + used);
        d->d_ino = c->ino;
        d->d_off = i + 1;
        d->d_reclen = (unsigned short)reclen;
        d->d_type = c->kind == N_DIR ? DT_DIR : c->kind == N_REG ? DT_REG : c->kind == N_PIPE ? DT_FIFO : DT_CHR;
        k_memcpy(d->d_name, name, nl + 1);
        used += reclen;
        f->dirpos++;
    }
    return (long)used;
}

static long do_pipe(int *out, int flags, int kind) {
    init_fs();
    struct node *n = new_node(kind, kind == N_PIPE ? S_IFIFO | 0600 : S_IFREG | 0600);
    if (kind == N_EVENT) {
        struct file *f = new_file(n, O_RDWR | (flags & O_NONBLOCK));
        int fd = new_fd(f, 0);
        if (fd >= 0 && (flags & O_CLOEXEC)) cloexec[fd] = 1;
        return fd;
    }
    struct file *r = new_file(n, O_RDONLY | (flags & O_NONBLOCK));
    struct file *w = new_file(n, O_WRONLY | (flags & O_NONBLOCK));
    n->readers = n->writers = 1;
    int a = new_fd(r, 0);
    if (a < 0) return a;
    int b = new_fd(w, 0);
    if (b < 0) { fds[a] = 0; return b; }
    out[0] = a;
    out[1] = b;
    if (flags & O_CLOEXEC) cloexec[a] = cloexec[b] = 1;
    return 0;
}

/* ---- blocking waits ---- */

/* deadline for a timeout in milliseconds (negative: none) */
static double ms_deadline(long ms) {
    if (ms < 0) return 0;
    double d = k_clock() + ms / 1000.0;
    return d > 0 ? d : 1e-9;
}

/* deadline for a timespec timeout (old {long, long} or time64 {long long, long long}) */
static double ts_deadline(const void *ts, int time64) {
    if (!ts) return 0;
    double t = time64 ? (double)((const long long *)ts)[0] + (double)((const long long *)ts)[1] * 1e-9
                      : (double)((const long *)ts)[0] + (double)((const long *)ts)[1] * 1e-9;
    double d = k_clock() + t;
    return d > 0 ? d : 1e-9;
}

struct pollwait { struct pollfd *p; unsigned long n; long ready; };
static int poll_ready(void *a) {
    struct pollwait *w = a;
    w->ready = do_poll(w->p, w->n);
    return w->ready != 0;
}

/* poll, blocking (letting other threads run) until something is ready or the deadline;
 * `nonblocking`: a zero timeout */
static long poll_wait(struct pollfd *p, unsigned long n, double deadline, int nonblocking) {
    struct pollwait w = {p, n, 0};
    if (poll_ready(&w) || nonblocking) return w.ready;
    long r = k_block(poll_ready, &w, deadline);
    if (w.ready > 0) return w.ready;
    long again = do_poll(p, n);
    return again == 0 && r == -EINTR ? -EINTR : again;
}

/* select, as poll on the descriptors in the sets (which then hold the ready ones) */
static long select_wait(int n, unsigned long *r, unsigned long *w, unsigned long *x, double deadline, int now) {
    const int bits = 8 * sizeof(unsigned long);
    if (n < 0 || n > 1024) return -EINVAL;
    struct pollfd *p = k_alloc(8, sizeof *p * (size_t)(n ? n : 1));
    if (!p) return -ENOMEM;
    int k = 0;
    for (int fd = 0; fd < n; fd++) {
        unsigned long m = 1ul << (fd % bits);
        short ev = 0;
        if (r && (r[fd / bits] & m)) ev |= POLLIN;
        if (w && (w[fd / bits] & m)) ev |= POLLOUT;
        if (x && (x[fd / bits] & m)) ev |= POLLPRI;
        if (ev) p[k++] = (struct pollfd){fd, ev, 0};
    }
    long ret = poll_wait(p, (unsigned long)k, deadline, now);
    if (ret >= 0) {
        int words = (n + bits - 1) / bits;
        for (int i = 0; i < words; i++) {
            if (r) r[i] = 0;
            if (w) w[i] = 0;
            if (x) x[i] = 0;
        }
        ret = 0;
        for (int i = 0; i < k; i++) {
            int fd = p[i].fd;
            unsigned long m = 1ul << (fd % bits);
            short re = p[i].revents;
            if (re & POLLNVAL) { ret = -EBADF; break; }
            if (r && (re & (POLLIN | POLLHUP | POLLERR))) { r[fd / bits] |= m; ret++; }
            if (w && (re & (POLLOUT | POLLERR))) { w[fd / bits] |= m; ret++; }
            if (x && (re & POLLPRI)) { x[fd / bits] |= m; ret++; }
        }
    }
    k_free(p);
    return ret;
}

/* ---- epoll: an interest list polled on demand (level-triggered) ---- */
struct epitem { int fd; unsigned events; unsigned long long data; };

static long epoll_ctl_(struct file *ep, int op, int fd, struct epoll_event *ev) {
    struct node *n = ep->node;
    struct epitem *items = (struct epitem *)n->data;
    size_t count = n->size / sizeof *items;
    size_t i = 0;
    while (i < count && items[i].fd != fd) i++;
    switch (op) {
    case EPOLL_CTL_ADD:
        if (i < count) return -EEXIST;
        if (!getf(fd)) return -EBADF;
        if (grow(&n->data, &n->cap, n->size + sizeof *items)) return -ENOMEM;
        items = (struct epitem *)n->data;
        items[count] = (struct epitem){fd, ev->events, ev->data.u64};
        n->size += sizeof *items;
        return 0;
    case EPOLL_CTL_MOD:
        if (i == count) return -ENOENT;
        items[i].events = ev->events;
        items[i].data = ev->data.u64;
        return 0;
    case EPOLL_CTL_DEL:
        if (i == count) return -ENOENT;
        items[i] = items[count - 1];
        n->size -= sizeof *items;
        return 0;
    }
    return -EINVAL;
}

struct epwait { struct node *ep; struct epoll_event *out; int max; long ready; };
static int epoll_ready(void *a) {
    struct epwait *w = a;
    struct epitem *items = (struct epitem *)w->ep->data;
    size_t count = w->ep->size / sizeof *items;
    long r = 0;
    for (size_t i = 0; i < count && r < w->max; i++) {
        struct pollfd p = {items[i].fd, (short)(items[i].events & 0xffff), 0};
        if (do_poll(&p, 1) && p.revents) {
            w->out[r].events = (unsigned)p.revents & (items[i].events | EPOLLERR | EPOLLHUP);
            w->out[r].data.u64 = items[i].data;
            if (w->out[r].events) r++;
        }
    }
    w->ready = r;
    return r != 0;
}

/* a read that would block waits for the file to become readable, unless it is non-blocking */
static int fd_readable(void *a) {
    struct pollfd p = {(int)(long)a, POLLIN, 0};
    return do_poll(&p, 1) && p.revents;
}

static long read_wait(int fd, struct file *f, unsigned char *buf, size_t len, long long *offp) {
    for (;;) {
        long r = do_read(f, buf, len, offp);
        if (r != -EAGAIN || (f->flags & O_NONBLOCK)) return r;
        if (k_block(fd_readable, (void *)(long)fd, 0) == -EINTR) return -EINTR;
    }
}

static int epoll_any_ready(struct node *ep) {
    struct epoll_event one;
    struct epwait w = {ep, &one, 1, 0};
    return epoll_ready(&w);
}

static long epoll_wait_(struct file *ep, struct epoll_event *out, int max, double deadline, int nonblocking) {
    if (max <= 0) return -EINVAL;
    struct epwait w = {ep->node, out, max, 0};
    if (epoll_ready(&w) || nonblocking) return w.ready;
    long r = k_block(epoll_ready, &w, deadline);
    if (!w.ready) epoll_ready(&w);
    return w.ready == 0 && r == -EINTR ? -EINTR : w.ready;
}

long k_fs_pread(int fd, void *buf, size_t len, long long off) {
    struct file *fl = getf(fd);
    if (!fl) return -EBADF;
    if (fl->node->kind != N_REG) return -ENODEV;
    return do_read(fl, buf, len, &off);
}

long k_fs_syscall(long n, long a, long b, long c, long d, long e, long f, int *handled) {
    (void)e; (void)f;
    *handled = 1;
    struct file *fl;
    switch (n) {
#ifdef SYS_open
    case SYS_open:
        return do_open(AT_FDCWD, (const char *)a, (int)b, (unsigned)c);
#endif
    case SYS_openat:
        return do_open((int)a, (const char *)b, (int)c, (unsigned)d);
    case SYS_close:
        if (!(fl = getf(a))) return -EBADF;
        fds[a] = 0;
        release(fl);
        return 0;
    case SYS_read:
        if (!(fl = getf(a))) return -EBADF;
        return read_wait((int)a, fl, (unsigned char *)b, (size_t)c, 0);
    case SYS_write:
        if (!(fl = getf(a))) return -EBADF;
        return do_write(fl, (const unsigned char *)b, (size_t)c, 0);
    case SYS_readv:
    case SYS_writev: {
        if (!(fl = getf(a))) return -EBADF;
        const struct iovec *iov = (const struct iovec *)b;
        long total = 0;
        for (long i = 0; i < c; i++) {
            if (!iov[i].iov_len) continue;
            /* a blocking read waits for the first bytes, as read does */
            long r = n == SYS_readv ? (total ? do_read(fl, iov[i].iov_base, iov[i].iov_len, 0)
                                             : read_wait((int)a, fl, iov[i].iov_base, iov[i].iov_len, 0))
                                    : do_write(fl, iov[i].iov_base, iov[i].iov_len, 0);
            if (r < 0) return total ? total : r;
            total += r;
            if ((size_t)r < iov[i].iov_len) break;
        }
        return total;
    }
    case SYS_pread64:
    case SYS_pwrite64: {
        if (!(fl = getf(a))) return -EBADF;
        long long off = (long long)(unsigned long)d | ((long long)e << 32);
        return n == SYS_pread64 ? do_read(fl, (unsigned char *)b, (size_t)c, &off) : do_write(fl, (const unsigned char *)b, (size_t)c, &off);
    }
#ifdef SYS__llseek
    case SYS__llseek: {
        if (!(fl = getf(a))) return -EBADF;
        long long off = ((long long)b << 32) | (unsigned long)c;
        long long base = e == SEEK_SET ? 0 : e == SEEK_CUR ? fl->off : (long long)fl->node->size;
        if (fl->node->kind == N_PIPE || fl->console_fd >= 0) return -ESPIPE;
        if (base + off < 0) return -EINVAL;
        fl->off = base + off;
        *(long long *)d = fl->off;
        return 0;
    }
#endif
    case SYS_lseek: {
        if (!(fl = getf(a))) return -EBADF;
        if (fl->node->kind == N_PIPE || fl->console_fd >= 0) return -ESPIPE;
        long long base = c == SEEK_SET ? 0 : c == SEEK_CUR ? fl->off : (long long)fl->node->size;
        if (base + b < 0) return -EINVAL;
        fl->off = base + b;
        return (long)fl->off;
    }
#ifdef SYS_fstat64
    case SYS_fstat64:
#endif
    case SYS_fstat:
        if (!(fl = getf(a))) return -EBADF;
        fill_stat(fl->node, (struct kstat *)b);
        return 0;
#ifdef SYS_stat64
    case SYS_stat64:
    case SYS_lstat64:
#endif
    case SYS_stat:
    case SYS_lstat: {
        struct node *nd;
        int r = resolve(AT_FDCWD, (const char *)a, 0, &nd, 0, 0);
        if (r) return r;
        fill_stat(nd, (struct kstat *)b);
        return 0;
    }
#ifdef SYS_fstatat64
    case SYS_fstatat64: {
        struct node *nd;
        if ((d & AT_EMPTY_PATH) && !*(const char *)b) {
            if (!(fl = getf(a))) return -EBADF;
            nd = fl->node;
        } else {
            int r = resolve((int)a, (const char *)b, 0, &nd, 0, 0);
            if (r) return r;
        }
        fill_stat(nd, (struct kstat *)c);
        return 0;
    }
#endif
    case SYS_access:
    case SYS_faccessat:
#ifdef SYS_faccessat2
    case SYS_faccessat2:
#endif
    {
        struct node *nd;
        return n == SYS_access ? resolve(AT_FDCWD, (const char *)a, 0, &nd, 0, 0) : resolve((int)a, (const char *)b, 0, &nd, 0, 0);
    }
    case SYS_mkdir:
    case SYS_mkdirat: {
        const char *path = n == SYS_mkdir ? (const char *)a : (const char *)b;
        int dirfd = n == SYS_mkdir ? AT_FDCWD : (int)a;
        unsigned mode = (unsigned)(n == SYS_mkdir ? b : c);
        struct node *dir;
        const char *last;
        size_t len;
        int r = resolve(dirfd, path, 1, &dir, &last, &len);
        if (r) return r;
        if (lookup_in(dir, last, len)) return -EEXIST;
        link_in(dir, last, len, new_node(N_DIR, S_IFDIR | (mode & 07777)));
        return 0;
    }
    case SYS_rmdir:
    case SYS_unlink:
    case SYS_unlinkat: {
        const char *path = n == SYS_unlinkat ? (const char *)b : (const char *)a;
        int dirfd = n == SYS_unlinkat ? (int)a : AT_FDCWD;
        int want_dir = n == SYS_rmdir || (n == SYS_unlinkat && (c & AT_REMOVEDIR));
        struct node *dir;
        const char *last;
        size_t len;
        int r = resolve(dirfd, path, 1, &dir, &last, &len);
        if (r) return r;
        struct node *t = lookup_in(dir, last, len);
        if (!t) return -ENOENT;
        if (want_dir && t->kind != N_DIR) return -ENOTDIR;
        if (!want_dir && t->kind == N_DIR) return -EISDIR;
        if (want_dir && t->nents) return -ENOTEMPTY;
        return unlink_in(dir, t);
    }
    case SYS_rename:
    case SYS_renameat:
#ifdef SYS_renameat2
    case SYS_renameat2:
#endif
    {
        const char *from = n == SYS_rename ? (const char *)a : (const char *)b;
        const char *to = n == SYS_rename ? (const char *)b : (const char *)d;
        int fdf = n == SYS_rename ? AT_FDCWD : (int)a, fdt = n == SYS_rename ? AT_FDCWD : (int)c;
        struct node *d1, *d2;
        const char *l1, *l2;
        size_t n1, n2;
        int r = resolve(fdf, from, 1, &d1, &l1, &n1);
        if (r) return r;
        r = resolve(fdt, to, 1, &d2, &l2, &n2);
        if (r) return r;
        struct node *t = lookup_in(d1, l1, n1);
        if (!t) return -ENOENT;
        struct node *old = lookup_in(d2, l2, n2);
        if (old == t) return 0;
        if (old) unlink_in(d2, old);
        unlink_in(d1, t);
        t->nlink++;
        link_in(d2, l2, n2, t);
        return 0;
    }
    case SYS_getdents64:
        if (!(fl = getf(a))) return -EBADF;
        return do_getdents(fl, (unsigned char *)b, (size_t)c);
    case SYS_getcwd: {
        init_fs();
        char tmp[1024];
        int pos = (int)sizeof tmp - 1;
        tmp[pos] = 0;
        for (struct node *x = cwd; x != root;) {
            struct node *p = x->parent;
            const char *nm = "?";
            for (int i = 0; i < p->nents; i++)
                if (p->ents[i].node == x) nm = p->ents[i].name;
            size_t l = k_strlen(nm);
            if (pos < (int)l + 1) return -ENAMETOOLONG;
            pos -= (int)l;
            k_memcpy(tmp + pos, nm, l);
            tmp[--pos] = '/';
            x = p;
        }
        if (tmp[pos] == 0) tmp[--pos] = '/';
        size_t l = sizeof tmp - (size_t)pos;
        if (l > (size_t)b) return -ERANGE;
        k_memcpy((void *)a, tmp + pos, l);
        return (long)l;
    }
    case SYS_chdir:
    case SYS_fchdir: {
        struct node *nd;
        if (n == SYS_fchdir) {
            if (!(fl = getf(a))) return -EBADF;
            nd = fl->node;
        } else {
            int r = resolve(AT_FDCWD, (const char *)a, 0, &nd, 0, 0);
            if (r) return r;
        }
        if (nd->kind != N_DIR) return -ENOTDIR;
        cwd = nd;
        return 0;
    }
#ifdef SYS_fcntl64
    case SYS_fcntl64:
#endif
    case SYS_fcntl:
        if (!(fl = getf(a))) return -EBADF;
        switch (b) {
        case F_GETFD: return cloexec[a] ? FD_CLOEXEC : 0;
        case F_SETFD: cloexec[a] = (c & FD_CLOEXEC) != 0; return 0;
        case F_GETFL: return fl->flags;
        case F_SETFL: fl->flags = (fl->flags & O_ACCMODE) | ((int)c & ~O_ACCMODE); return 0;
        case F_DUPFD:
        case F_DUPFD_CLOEXEC: {
            int fd = new_fd(fl, (int)c);
            if (fd < 0) return fd;
            fl->refs++;
            if (b == F_DUPFD_CLOEXEC) cloexec[fd] = 1;
            return fd;
        }
        case F_GETLK: case F_SETLK: case F_SETLKW:
            return 0;
        default:
            return -EINVAL;
        }
    case SYS_dup:
        if (!(fl = getf(a))) return -EBADF;
        { int fd = new_fd(fl, 0); if (fd >= 0) fl->refs++; return fd; }
    case SYS_dup2:
    case SYS_dup3:
        if (!(fl = getf(a))) return -EBADF;
        if (b < 0 || b >= MAXFD) return -EBADF;
        if (a == b) return n == SYS_dup3 ? -EINVAL : b;
        if (fds[b]) release(fds[b]);
        fds[b] = fl;
        fl->refs++;
        cloexec[b] = n == SYS_dup3 && (c & O_CLOEXEC);
        return b;
    case SYS_pipe:
        return do_pipe((int *)a, 0, N_PIPE);
    case SYS_pipe2:
        return do_pipe((int *)a, (int)b, N_PIPE);
    case SYS_eventfd2: {
        long fd = do_pipe(0, (int)b, N_EVENT);
        if (fd >= 0) fds[fd]->node->counter = (unsigned)a;
        return fd;
    }
    case SYS_poll:
        init_fs();
        return poll_wait((struct pollfd *)a, (unsigned long)b, ms_deadline(c), c == 0);
#ifdef SYS__newselect
    case SYS__newselect: { /* timeout: struct timeval (32-bit) */
        init_fs();
        const long *tv = (const long *)e;
        double ms = tv ? (double)tv[0] * 1000 + (double)tv[1] / 1000 : -1;
        return select_wait((int)a, (unsigned long *)b, (unsigned long *)c, (unsigned long *)d,
                           tv ? ms_deadline((long)ms) : 0, tv && !tv[0] && !tv[1]);
    }
#endif
#ifdef SYS_pselect6_time64
    case SYS_pselect6_time64:
        init_fs();
        return select_wait((int)a, (unsigned long *)b, (unsigned long *)c, (unsigned long *)d,
                           ts_deadline((const void *)e, 1), e && !((const long long *)e)[0] && !((const long long *)e)[1]);
#endif
#ifdef SYS_pselect6
    case SYS_pselect6:
        init_fs();
        return select_wait((int)a, (unsigned long *)b, (unsigned long *)c, (unsigned long *)d,
                           ts_deadline((const void *)e, 0), e && !((const long *)e)[0] && !((const long *)e)[1]);
#endif
#ifdef SYS_ppoll_time64
    case SYS_ppoll_time64:
        init_fs();
        return poll_wait((struct pollfd *)a, (unsigned long)b, ts_deadline((const void *)c, 1),
                         c && !((const long long *)c)[0] && !((const long long *)c)[1]);
#endif
    case SYS_ppoll:
        init_fs();
        return poll_wait((struct pollfd *)a, (unsigned long)b, ts_deadline((const void *)c, 0),
                         c && !((const long *)c)[0] && !((const long *)c)[1]);
#ifdef SYS_epoll_create
    case SYS_epoll_create:
#endif
    case SYS_epoll_create1: {
        init_fs();
        struct node *nd = new_node(N_EPOLL, S_IFREG | 0600);
        struct file *ep = new_file(nd, O_RDWR);
        int fd = new_fd(ep, 0);
        if (fd >= 0 && n == SYS_epoll_create1 && (a & EPOLL_CLOEXEC)) cloexec[fd] = 1;
        return fd;
    }
    case SYS_epoll_ctl:
        if (!(fl = getf(a)) || fl->node->kind != N_EPOLL) return -EBADF;
        return epoll_ctl_(fl, (int)b, (int)c, (struct epoll_event *)d);
#ifdef SYS_epoll_wait
    case SYS_epoll_wait:
#endif
    case SYS_epoll_pwait:
        if (!(fl = getf(a)) || fl->node->kind != N_EPOLL) return -EBADF;
        return epoll_wait_(fl, (struct epoll_event *)b, (int)c, ms_deadline(d), d == 0);
#ifdef SYS_epoll_pwait2
    case SYS_epoll_pwait2:
        if (!(fl = getf(a)) || fl->node->kind != N_EPOLL) return -EBADF;
        return epoll_wait_(fl, (struct epoll_event *)b, (int)c, ts_deadline((const void *)d, 1),
                           d && !((const long long *)d)[0] && !((const long long *)d)[1]);
#endif
    /* no host signals reach a Luau program: a signalfd that never becomes readable */
#ifdef SYS_signalfd
    case SYS_signalfd:
#endif
    case SYS_signalfd4: {
        if (a != -1) return (fl = getf(a)) ? a : -EBADF;
        long fd = do_pipe(0, n == SYS_signalfd4 ? (int)d : 0, N_EVENT);
        return fd;
    }
#ifdef SYS_memfd_create
    case SYS_memfd_create: {
        /* an anonymous in-memory file */
        init_fs();
        struct file *mf = new_file(new_node(N_REG, S_IFREG | 0600), O_RDWR);
        int fd = new_fd(mf, 0);
        if (fd >= 0 && (b & 1 /* MFD_CLOEXEC */)) cloexec[fd] = 1;
        return fd;
    }
#endif
    case SYS_ioctl:
        if (!(fl = getf(a))) return -EBADF;
        if (b == FIONBIO) { if (*(int *)c) fl->flags |= O_NONBLOCK; else fl->flags &= ~O_NONBLOCK; return 0; }
        /* the console is a terminal (80x24): musl keeps standard output line-buffered then, so
         * each line reaches the host as it's written (a program used through its exports never
         * exits, which would flush a fully buffered stream) */
        if (b == 0x5413 /* TIOCGWINSZ */ && fl->console_fd >= 0) {
            unsigned short *ws = (unsigned short *)c;
            ws[0] = 24, ws[1] = 80, ws[2] = 0, ws[3] = 0;
            return 0;
        }
        return -ENOTTY;
#ifdef SYS_ftruncate64
    case SYS_ftruncate64:
#endif
    case SYS_ftruncate: {
        if (!(fl = getf(a))) return -EBADF;
        size_t len = (size_t)b;
        if (fl->node->kind != N_REG) return -EINVAL;
        if (grow(&fl->node->data, &fl->node->cap, len)) return -ENOMEM;
        if (len > fl->node->size) k_memset(fl->node->data + fl->node->size, 0, len - fl->node->size);
        fl->node->size = len;
        return 0;
    }
    case SYS_fsync:
    case SYS_fdatasync:
    case SYS_umask:
    case SYS_chmod:
    case SYS_fchmod:
    case SYS_fchmodat:
    case SYS_fchown32:
#ifdef SYS_utimensat_time64
    case SYS_utimensat_time64:
#endif
    case SYS_utimensat:
        return 0;
    case SYS_readlink:
    case SYS_readlinkat:
        return -EINVAL;
    case SYS_symlink:
    case SYS_symlinkat:
    case SYS_link:
    case SYS_linkat:
        return -EPERM;
    default:
        *handled = 0;
        return 0;
    }
}
