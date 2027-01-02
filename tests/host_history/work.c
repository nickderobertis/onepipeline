/* A program that does a stated amount of work, for journeys.rs to hold a record against.
 *
 *   work spend DIR         read, wait, hold, spin, ask and start children, as SPEND below says
 *   work nothing DIR       nothing but write its own peak memory to DIR/peak
 *   work fail              say why on stderr and end with 3
 *   work adopt RUN         a driver: read a file as it starts, and others once it is cued
 *   work stop RUN --force  end that driver
 */
#include <arpa/inet.h>
#include <fcntl.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/resource.h>
#include <sys/socket.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

enum { HELD = 80 << 20, REQUESTS = 3 };
static char dir[4096];

static void need(int held, const char *what) {
    if (!held) { perror(what); exit(9); }
}

static const char *in(const char *name) {
    static char path[4200];
    snprintf(path, sizeof path, "%s/%s", dir, name);
    return path;
}

void reads_known_file(const char *name) {
    static char page[1 << 16];
    int fd = open(in(name), O_RDONLY);
    need(fd >= 0, name);
    while (read(fd, page, sizeof page) > 0) {}
    close(fd);
}

char *holds_known_block(void) {
    char *block = malloc(HELD);
    need(block != 0, "malloc");
    memset(block, 1, HELD);
    return block;
}

static double spent(int who) {
    struct rusage used;
    getrusage(who, &used);
    return used.ru_utime.tv_sec + used.ru_stime.tv_sec + (used.ru_utime.tv_usec + used.ru_stime.tv_usec) / 1e6;
}

void runs_known_loop(double seconds) {
    volatile unsigned long turns = 0;
    for (double until = spent(RUSAGE_SELF) + seconds; spent(RUSAGE_SELF) < until;)
        for (int i = 0; i < 100000; i++) turns += i;
}

static void waits(double seconds) {
    struct timespec left = {(time_t)seconds, (long)((seconds - (time_t)seconds) * 1e9)};
    while (nanosleep(&left, &left)) {}
}

static void asks(void) {
    const char *github = getenv("HOST_HISTORY_GITHUB");
    int port = 0;
    need(github && sscanf(github, "http://127.0.0.1:%d", &port) == 1, "HOST_HISTORY_GITHUB");
    struct sockaddr_in at = {.sin_family = AF_INET, .sin_port = htons(port), .sin_addr.s_addr = htonl(INADDR_LOOPBACK)};
    const char *ask = "GET /repos/synthetic/r0 HTTP/1.0\r\n\r\n";
    char answer[4096];
    int fd = socket(AF_INET, SOCK_STREAM, 0);
    need(!connect(fd, (struct sockaddr *)&at, sizeof at), "connect");
    need(send(fd, ask, strlen(ask), 0) > 0, "send");
    need(recv(fd, answer, sizeof answer, 0) > 0, "recv");
    while (recv(fd, answer, sizeof answer, 0) > 0) {}
    close(fd);
}

static void note(const char *name, double value) {
    FILE *out = fopen(in(name), "a");
    need(out != 0, name);
    fprintf(out, "%f\n", value);
    fclose(out);
}

/* A tenth or so of each kind of work, by another path, for the larger to stand above. */
char *does_a_little(void) {
    reads_known_file("once");
    runs_known_loop(0.1);
    char *block = malloc(HELD / 10);
    need(block != 0, "malloc");
    memset(block, 1, HELD / 10);
    return block;
}

/* More than the block below in all, and a quarter of it at once: an attribution that lost
 * sight of a free would put this first. Never written to, so it is no resident memory. */
void gives_back_blocks(void) {
    for (int i = 0; i < 8; i++) {
        char *volatile block = malloc(HELD / 4);
        need(block != 0, "malloc");
        free(block);
    }
}

static void spend(void) {
    for (int i = 0; i < 3; i++) reads_known_file("known");
    char *little = does_a_little();
    pid_t waited = fork();
    if (!waited) {
        char from[4300];
        snprintf(from, sizeof from, "if=%s", in("child"));
        execlp("dd", "dd", from, "of=/dev/null", "bs=64k", "status=none", (char *)0);
        _exit(9);
    }
    need(waitpid(waited, 0, 0) == waited, "waitpid");
    int done[2];
    need(!pipe(done), "pipe");
    if (!fork()) {
        reads_known_file("left");
        close(done[0]); close(done[1]);
        close(1); close(2);
        waits(1);
        _exit(0);
    }
    close(done[1]);
    char end;
    while (read(done[0], &end, 1) > 0) {}
    for (int i = 0; i < REQUESTS; i++) asks();
    gives_back_blocks();
    char *block = holds_known_block();
    runs_known_loop(1);
    waits(0.7);
    block[0] = little[0] = 2;
    note("cpu", spent(RUSAGE_SELF) + spent(RUSAGE_CHILDREN));
}

static double peak(void) {
    char line[256];
    FILE *status = fopen("/proc/self/status", "r");
    long kb = 0;
    while (fgets(line, sizeof line, status) && !sscanf(line, "VmHWM: %ld", &kb)) {}
    fclose(status);
    return kb * 1024.0;
}

/* Twice, because saying it the first time is what brings in most of the C library it says it
 * with: the second figure is of a process that has done all but end. */
static void nothing(void) {
    note("before", peak());
    note("peak", peak());
}

static void drive(void) {
    FILE *sweep = fopen(in("maintenance.json"), "w");
    need(sweep != 0, "maintenance.json");
    fclose(sweep);
    note("pid", getpid());
    for (int i = 0; i < 5; i++) reads_known_file("events.jsonl");
    reads_known_file("launch.json");
    runs_known_loop(0.5);
    unlink(in("maintenance.json"));
    while (access(in("cue"), F_OK)) waits(0.01);
    reads_known_file("known");
    reads_known_file("known");
    reads_known_file("launch.json");
    runs_known_loop(0.5);
    for (;;) pause();
}

static void stop(void) {
    double pid = 0;
    FILE *held = fopen(in("pid"), "r");
    need(held && fscanf(held, "%lf", &pid) == 1 && pid > 1, "pid");
    need(!kill((pid_t)pid, SIGTERM), "kill");
    while (!kill((pid_t)pid, 0)) waits(0.01);
}

int main(int argc, char **argv) {
    const char *verb = argc > 1 ? argv[1] : "", *runs = getenv("ONEPIPELINE_RUNS_DIR");
    int drives = !strcmp(verb, "adopt") || !strcmp(verb, "stop");
    snprintf(dir, sizeof dir, drives ? "%s/%s" : "%s%s", drives && runs ? runs : "", argc > 2 ? argv[2] : "");
    if (!strcmp(verb, "spend")) spend();
    else if (!strcmp(verb, "nothing")) nothing();
    else if (!strcmp(verb, "adopt")) drive();
    else if (!strcmp(verb, "stop")) stop();
    else { fputs("work: it was asked to fail\n", stderr); return 3; }
    return 0;
}
