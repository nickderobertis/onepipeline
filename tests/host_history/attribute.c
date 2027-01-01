/* Which call paths read the bytes, hold the memory and use the processor of one program.
 *
 * Preloaded into a build that kept its symbols, it adds up what each `read` returned by the
 * stack that asked, samples the heap by the stack that allocated it, one sample per SAMPLE
 * bytes, and its processor time by the stack that was running, every TICK microseconds of it.
 *
 * HOST_HISTORY_ATTRIBUTE names a directory and HOST_HISTORY_PROGRAM the program. Each process
 * of it writes `<pid>` there once a second and as it exits, a line a stack: `R bytes frames...`
 * for reads, `H bytes frames...` for the heap at its largest and `C microseconds frames...` for
 * processor time. Each child it starts is a line of `<pid>.children`, `S pid frames...`, and
 * one that ran another program writes all it read to `<its pid>.child` as it exits. A frame
 * is an offset in the program, and attribute.rs names it from the symbols; one in a library is
 * left out. A file named `reset` in the directory starts the reads and the processor time again
 * from nothing, once a process. */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <execinfo.h>
#include <fcntl.h>
#include <link.h>
#include <malloc.h>
#include <pthread.h>
#include <signal.h>
#include <spawn.h>
#include <sys/time.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/uio.h>
#include <unistd.h>

enum { DEPTH = 60, STACKS = 1 << 15, LIVE = 1 << 20, SAMPLE = 32768, TICK = 5000 };
struct stack { uint64_t hash; long read, live, peak, ticks; int depth; void *frames[DEPTH]; };
struct held { _Atomic(void *) at; int stack; long bytes; };
static struct stack *stacks;
static struct held *held;
static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
static long live_all, peak_all, sampled_all;
static atomic_int on;
static uintptr_t base, limit;
static char into[512];
static int child;
/* In the block every thread starts with: reached otherwise, a thread's first use allocates. */
#define OWN static __thread __attribute__((tls_model("initial-exec")))
OWN int inside;
OWN long owed;

static void *(*real_malloc)(size_t);
static void *(*real_calloc)(size_t, size_t);
static void *(*real_realloc)(void *, size_t);
static void (*real_free)(void *);
static int (*real_memalign)(void **, size_t, size_t);
static ssize_t (*real_read)(int, void *, size_t);
static ssize_t (*real_pread)(int, void *, size_t, off_t);
static char early[65536];
static size_t early_at;

static void resolve(void) {
    if (real_free) return;
    real_malloc = dlsym(RTLD_NEXT, "malloc");
    real_calloc = dlsym(RTLD_NEXT, "calloc");
    real_realloc = dlsym(RTLD_NEXT, "realloc");
    real_memalign = dlsym(RTLD_NEXT, "posix_memalign");
    real_read = dlsym(RTLD_NEXT, "read");
    real_pread = dlsym(RTLD_NEXT, "pread64");
    real_free = dlsym(RTLD_NEXT, "free");
}

/* The slot of this stack; the lock is held. */
static int slot(void **frames, int depth) {
    uint64_t hash = 1469598103934665603u;
    for (int i = 0; i < depth; i++) hash = (hash ^ (uintptr_t)frames[i]) * 1099511628211u;
    for (int at = hash % STACKS, n = 0; n < STACKS; at = (at + 1) % STACKS, n++) {
        if (!stacks[at].depth) {
            stacks[at].hash = hash; stacks[at].depth = depth;
            memcpy(stacks[at].frames, frames, depth * sizeof *frames);
            return at;
        }
        if (stacks[at].hash == hash) return at;
    }
    return 0;
}

/* Unwinds into a process that may hold any lock, so it only tries this one, and skips a thread in here. */
static void ticked(int signal) {
    (void)signal;
    if (!atomic_load(&on) || inside) return;
    inside = 1;
    void *frames[DEPTH];
    int depth = backtrace(frames, DEPTH);
    if (!pthread_mutex_trylock(&lock)) {
        stacks[slot(frames, depth)].ticks++;
        pthread_mutex_unlock(&lock);
    }
    inside = 0;
}

static void took(ssize_t got) {
    if (got <= 0 || !atomic_load(&on) || inside) return;
    inside = 1;
    void *frames[DEPTH];
    int depth = backtrace(frames, DEPTH);
    pthread_mutex_lock(&lock);
    struct stack *s = &stacks[slot(frames, depth)];
    s->read += got;
    pthread_mutex_unlock(&lock);
    inside = 0;
}

static void made(void *at, size_t bytes) {
    if (!at || !atomic_load(&on) || inside) return;
    owed += bytes;
    if (owed < SAMPLE) return;
    long weight = owed; owed = 0;
    inside = 1;
    void *frames[DEPTH];
    int depth = backtrace(frames, DEPTH);
    pthread_mutex_lock(&lock);
    int of = slot(frames, depth);
    for (uint32_t i = ((uintptr_t)at >> 4) * 2654435761u % LIVE, n = 0; n < 64; i = (i + 1) % LIVE, n++) {
        void *was = atomic_load(&held[i].at);
        if (was && was != (void *)1) continue;
        held[i].stack = of; held[i].bytes = weight;
        atomic_store(&held[i].at, at);
        stacks[of].live += weight; live_all += weight;
        break;
    }
    if (live_all > peak_all) {
        peak_all = live_all;
        if (peak_all > sampled_all + sampled_all / 50 + 262144) {
            sampled_all = peak_all;
            for (int i = 0; i < STACKS; i++) stacks[i].peak = stacks[i].live;
        }
    }
    pthread_mutex_unlock(&lock);
    inside = 0;
}

static void gone(void *at) {
    if (!at || !atomic_load(&on)) return;
    for (uint32_t i = ((uintptr_t)at >> 4) * 2654435761u % LIVE, n = 0; n < 64; i = (i + 1) % LIVE, n++) {
        void *was = atomic_load(&held[i].at);
        if (!was) return;
        if (was != at) continue;
        int mine = !inside; inside = 1;
        pthread_mutex_lock(&lock);
        stacks[held[i].stack].live -= held[i].bytes; live_all -= held[i].bytes;
        atomic_store(&held[i].at, (void *)1);
        pthread_mutex_unlock(&lock);
        if (mine) inside = 0;
        return;
    }
}

void *malloc(size_t n) { resolve(); void *p = real_malloc(n); made(p, n); return p; }
void *calloc(size_t n, size_t m) {
    if (!real_calloc) { void *p = early + early_at; early_at += (n * m + 15) & ~15ul; return p; }
    void *p = real_calloc(n, m); made(p, n * m); return p;
}
void *realloc(void *was, size_t n) {
    resolve();
    if ((char *)was >= early && (char *)was < early + sizeof early) { void *p = real_malloc(n); memcpy(p, was, n); return p; }
    gone(was); void *p = real_realloc(was, n); made(p, n); return p;
}
void free(void *p) { if ((char *)p >= early && (char *)p < early + sizeof early) return; resolve(); gone(p); real_free(p); }
int posix_memalign(void **p, size_t a, size_t n) { resolve(); int r = real_memalign(p, a, n); if (!r) made(*p, n); return r; }
ssize_t read(int fd, void *to, size_t n) { resolve(); ssize_t got = real_read(fd, to, n); took(got); return got; }
ssize_t pread64(int fd, void *to, size_t n, off_t at) { resolve(); ssize_t got = real_pread(fd, to, n, at); took(got); return got; }

static void frames_to(FILE *out, void **frames, int depth) {
    for (int f = 0; f < depth; f++) {
        uintptr_t at = (uintptr_t)frames[f];
        if (at >= base && at < limit) fprintf(out, " %lx", at - base);
    }
    fputc('\n', out);
}

/* A child's stack, kept in order: few enough that a line each is no cost. */
static FILE *children;
static void started(pid_t pid) {
    if (!atomic_load(&on) || pid <= 0) return;
    int was = inside; inside = 1;
    void *frames[DEPTH];
    int depth = backtrace(frames, DEPTH);
    pthread_mutex_lock(&lock);
    if (!children) { char name[600]; snprintf(name, sizeof name, "%s/%d.children", into, getpid()); children = fopen(name, "w"); }
    if (children) {
        fprintf(children, "S %d", pid);
        frames_to(children, frames, depth);
        fflush(children);
    }
    pthread_mutex_unlock(&lock);
    inside = was;
}
typedef int spawns(pid_t *, const char *, const posix_spawn_file_actions_t *, const posix_spawnattr_t *, char *const[], char *const[]);
int posix_spawnp(pid_t *pid, const char *p, const posix_spawn_file_actions_t *a, const posix_spawnattr_t *t, char *const v[], char *const e[]) {
    static spawns *real; if (!real) real = dlsym(RTLD_NEXT, "posix_spawnp");
    int r = real(pid, p, a, t, v, e); if (!r) started(*pid); return r;
}
int posix_spawn(pid_t *pid, const char *p, const posix_spawn_file_actions_t *a, const posix_spawnattr_t *t, char *const v[], char *const e[]) {
    static spawns *real; if (!real) real = dlsym(RTLD_NEXT, "posix_spawn");
    int r = real(pid, p, a, t, v, e); if (!r) started(*pid); return r;
}
pid_t fork(void) {
    static pid_t (*real)(void); if (!real) real = dlsym(RTLD_NEXT, "fork");
    pid_t pid = real(); if (pid > 0) started(pid); return pid;
}

static void say(void) {
    char name[600], part[620];
    snprintf(name, sizeof name, "%s/%d", into, getpid());
    snprintf(part, sizeof part, "%s.part", name);
    FILE *out = fopen(part, "w");
    if (!out) return;
    pthread_mutex_lock(&lock);
    for (int i = 0; i < STACKS; i++) {
        struct stack *s = &stacks[i];
        for (int kind = 0; kind < 3; kind++) {
            long amount = kind == 2 ? s->ticks * TICK : kind ? s->peak : s->read;
            if (!s->depth || amount <= 0) continue;
            fprintf(out, "%c %ld", "RHC"[kind], amount);
            frames_to(out, s->frames, s->depth);
        }
    }
    pthread_mutex_unlock(&lock);
    fclose(out);
    rename(part, name);
}
static void *saying(void *_) {
    (void)_; inside = 1;
    char reset[600]; snprintf(reset, sizeof reset, "%s/reset", into);
    for (int done = 0;;) {
        sleep(1);
        if (!done && !access(reset, F_OK)) {
            done = 1;
            pthread_mutex_lock(&lock);
            for (int i = 0; i < STACKS; i++) stacks[i].read = stacks[i].ticks = 0;
            pthread_mutex_unlock(&lock);
        }
        say();
    }
    return 0;
}
/* The program itself comes first: where it was loaded, and where it ends. */
static int first(struct dl_phdr_info *info, size_t size, void *_) {
    (void)size; (void)_;
    base = info->dlpi_addr;
    for (int i = 0; i < info->dlpi_phnum; i++) {
        uintptr_t end = base + info->dlpi_phdr[i].p_vaddr + info->dlpi_phdr[i].p_memsz;
        if (info->dlpi_phdr[i].p_type == PT_LOAD && end > limit) limit = end;
    }
    return 1;
}

__attribute__((constructor)) static void begin(void) {
    resolve();
    const char *dir = getenv("HOST_HISTORY_ATTRIBUTE"), *program = getenv("HOST_HISTORY_PROGRAM");
    char exe[512]; ssize_t n = readlink("/proc/self/exe", exe, sizeof exe - 1);
    if (!dir || !program || n < 0) return;
    exe[n] = 0;
    snprintf(into, sizeof into, "%s", dir);
    if (strcmp(exe, program)) { child = 1; return; }
    stacks = real_calloc(STACKS, sizeof *stacks);
    held = real_calloc(LIVE, sizeof *held);
    void *warm[4]; backtrace(warm, 4);
    dl_iterate_phdr(first, 0);
    pthread_t t; inside = 1; pthread_create(&t, 0, saying, 0); inside = 0;
    atomic_store(&on, 1);
    struct sigaction act = {.sa_handler = ticked, .sa_flags = SA_RESTART};
    sigaction(SIGPROF, &act, 0);
    struct itimerval every = {{0, TICK}, {0, TICK}};
    setitimer(ITIMER_PROF, &every, 0);
}
__attribute__((destructor)) static void end(void) {
    char name[600], line[128]; long got = 0;
    FILE *io = child ? fopen("/proc/self/io", "r") : 0;
    while (io && fgets(line, sizeof line, io)) if (sscanf(line, "rchar: %ld", &got) == 1) break;
    snprintf(name, sizeof name, "%s/%d.child", into, getpid());
    FILE *out = child ? fopen(name, "w") : 0;
    if (out) { fprintf(out, "%ld\n", got); fclose(out); }
    if (atomic_load(&on)) { atomic_store(&on, 0); say(); }
}
