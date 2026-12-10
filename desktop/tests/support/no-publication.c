#include <errno.h>
#include <spawn.h>
#include <stdlib.h>
#include <sys/socket.h>
#include <unistd.h>

#define INTERPOSE(replacement, original)                                       \
    __attribute__((used, section("__DATA,__interpose")))                       \
    static const struct {                                                      \
        __typeof__(&replacement) replace;                                      \
        __typeof__(&original) target;                                           \
    } replacement##_##original = {replacement, original}

#define RECORD_ATTEMPT(kind)                                                   \
    ((void)write(STDERR_FILENO, "desktop publication attempt: " kind "\n",       \
                 sizeof("desktop publication attempt: " kind "\n") - 1))

__attribute__((constructor))
static void mark_guard_active(void) {
    setenv("DESKTOP_TEST_CREATE_WORKFLOW_GUARD", "active", 1);
}

static int guarded_socket(int domain, int type, int protocol) {
    if (domain == AF_INET || domain == AF_INET6) {
        RECORD_ATTEMPT("IP socket (S3 or remote deployment)");
        errno = EPERM;
        return -1;
    }
    return socket(domain, type, protocol);
}

static int blocked_spawn(pid_t *pid, const char *path,
                         const posix_spawn_file_actions_t *actions,
                         const posix_spawnattr_t *attrs,
                         char *const argv[], char *const envp[]) {
    RECORD_ATTEMPT("launch subprocess (deployment)");
    return EPERM;
}

static pid_t blocked_fork(void) {
    RECORD_ATTEMPT("fork subprocess (deployment)");
    errno = EPERM;
    return -1;
}

static int blocked_execve(const char *path, char *const argv[], char *const envp[]) {
    RECORD_ATTEMPT("execute program (deployment)");
    errno = EPERM;
    return -1;
}

INTERPOSE(guarded_socket, socket);
INTERPOSE(blocked_spawn, posix_spawn);
INTERPOSE(blocked_spawn, posix_spawnp);
INTERPOSE(blocked_fork, fork);
INTERPOSE(blocked_execve, execve);
