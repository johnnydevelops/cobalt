#ifndef _UNISTD_H
#define _UNISTD_H
#include <_cobalt_defs.h>
#define __need_size_t
#define __need_NULL
#include <stddef.h>
_COBALT_BEGIN
typedef long ssize_t;
typedef long off_t;
typedef int pid_t;
#define _POSIX_TIMERS 200809L
#define _POSIX_MONOTONIC_CLOCK 200809L
#define STDIN_FILENO 0
#define STDOUT_FILENO 1
#define STDERR_FILENO 2
ssize_t write(int, const void *, size_t);
ssize_t read(int, void *, size_t);
int close(int);
int isatty(int);
int usleep(unsigned);
unsigned sleep(unsigned);
pid_t getpid(void);
int access(const char *, int);
char *getcwd(char *, size_t);
int unlink(const char *);
long sysconf(int);
#define F_OK 0
#define R_OK 4
#define W_OK 2
#define X_OK 1
_COBALT_END
#endif
