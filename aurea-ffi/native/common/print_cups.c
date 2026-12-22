#include "common/print.h"
#include "common/errors.h"
#include <errno.h>
#include <spawn.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <unistd.h>

extern char** environ;

char* ng_print_cups_target(const char* output, int* temp) {
    *temp = 0;
    if (output && *output) return strdup(output);
    const char* dir = getenv("TMPDIR");
    if (!dir || !*dir) dir = "/tmp";
    size_t cap = strlen(dir) + 32;
    char* path = (char*)malloc(cap);
    if (!path) return NULL;
    snprintf(path, cap, "%s/aurea-print-XXXXXX.pdf", dir);
    int fd = mkstemps(path, 4);
    if (fd < 0) {
        free(path);
        return NULL;
    }
    close(fd);
    *temp = 1;
    return path;
}

static int run_lp(char* const argv[], int* os_error) {
    pid_t pid = 0;
    int spawned = posix_spawnp(&pid, "lp", NULL, NULL, argv, environ);
    if (spawned != 0) {
        *os_error = spawned;
        return NG_ERROR_PLATFORM_SPECIFIC;
    }
    int state = 0;
    while (waitpid(pid, &state, 0) < 0) {
        if (errno != EINTR) {
            *os_error = errno;
            return NG_ERROR_PLATFORM_SPECIFIC;
        }
    }
    if (WIFEXITED(state) && WEXITSTATUS(state) == 0) return 0;
    *os_error = WIFEXITED(state) ? WEXITSTATUS(state) : -1;
    return NG_ERROR_PLATFORM_SPECIFIC;
}

int ng_print_cups_send(const NGPrintInfo* info, const char* path, const char* title, int* os_error) {
    char copies[16];
    snprintf(copies, sizeof copies, "%d", info->copies > 0 ? info->copies : 1);
    char* argv[16];
    int n = 0;
    argv[n++] = "lp";
    if (info->printer[0]) {
        argv[n++] = "-d";
        argv[n++] = (char*)info->printer;
    }
    argv[n++] = "-n";
    argv[n++] = copies;
    argv[n++] = "-o";
    argv[n++] = "fit-to-page";
    if (title && *title) {
        argv[n++] = "-t";
        argv[n++] = (char*)title;
    }
    argv[n++] = "--";
    argv[n++] = (char*)path;
    argv[n] = NULL;
    return run_lp(argv, os_error);
}

int ng_print_cups_pdf(const char* path, int* os_error) {
    char* argv[] = {"lp", "--", (char*)path, NULL};
    return run_lp(argv, os_error);
}
