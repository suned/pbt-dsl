// Virtualization probe (see README.md). Built for static musl and dynamic glibc.
#include <arpa/inet.h>
#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/time.h>
#include <time.h>
#include <unistd.h>

static void connect_and_send(const char *ip, const char *port, const char *msg) {
    struct sockaddr_in addr = {.sin_family = AF_INET, .sin_port = htons(atoi(port))};
    int fd = socket(AF_INET, SOCK_STREAM, 0);
    struct timeval timeout = {.tv_sec = 5};
    setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &timeout, sizeof timeout);
    if (inet_pton(AF_INET, ip, &addr.sin_addr) != 1 || connect(fd, (struct sockaddr *)&addr, sizeof addr) != 0) {
        printf("error connect %s %s %s\n", ip, port, strerror(errno));
        close(fd);
        return;
    }
    write(fd, msg, strlen(msg));
    shutdown(fd, SHUT_WR);
    char reply[4096];
    size_t len = 0;
    ssize_t n;
    while (len < sizeof reply - 1 && (n = read(fd, reply + len, sizeof reply - 1 - len)) > 0) len += n;
    reply[len] = 0;
    printf("reply %s %s %s\n", ip, port, reply);
    close(fd);
}

static void serve(const char *port) {
    struct sockaddr_in addr = {.sin_family = AF_INET, .sin_port = htons(atoi(port))};
    int fd = socket(AF_INET, SOCK_STREAM, 0), one = 1;
    setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, &one, sizeof one);
    if (bind(fd, (struct sockaddr *)&addr, sizeof addr) != 0 || listen(fd, 16) != 0) {
        printf("error serve %s %s\n", port, strerror(errno));
        exit(1);
    }
    printf("listening on %s\n", port);
    fflush(stdout);
    for (;;) {
        int c = accept(fd, NULL, NULL);
        char buf[4096];
        ssize_t n;
        while ((n = read(c, buf, sizeof buf)) > 0) write(c, buf, n);
        close(c);
    }
}

int main(int argc, char **argv) {
    for (int i = 1; i < argc; i++) {
        const char *a = argv[i];
        if (!strcmp(a, "clock")) {
            struct timespec ts;
            clock_gettime(CLOCK_REALTIME, &ts);
            printf("clock %lld.%09ld\n", (long long)ts.tv_sec, ts.tv_nsec);
        } else if (!strcmp(a, "write") && i + 2 < argc) {
            FILE *f = fopen(argv[i + 1], "w");
            if (!f) return printf("error write %s %s\n", argv[i + 1], strerror(errno)), 1;
            fputs(argv[i + 2], f);
            fclose(f);
            printf("wrote %s\n", argv[i + 1]);
            i += 2;
        } else if (!strcmp(a, "rm") && i + 1 < argc) {
            if (unlink(argv[i + 1]) != 0) return printf("error rm %s %s\n", argv[i + 1], strerror(errno)), 1;
            printf("removed %s\n", argv[++i]);
        } else if (!strcmp(a, "connect") && i + 3 < argc) {
            connect_and_send(argv[i + 1], argv[i + 2], argv[i + 3]);
            i += 3;
        } else if (!strcmp(a, "alloc") && i + 1 < argc) {
            size_t bytes = (size_t)atoi(argv[i + 1]) << 20;
            char *p = malloc(bytes);
            for (size_t j = 0; p && j < bytes; j += 4096) p[j] = 1;
            printf("allocated %s\n", argv[++i]);
        } else if (!strcmp(a, "serve") && i + 1 < argc) {
            serve(argv[i + 1]);
        } else {
            return printf("error unknown action %s\n", a), 2;
        }
        fflush(stdout);
    }
    return 0;
}
