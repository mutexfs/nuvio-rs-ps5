/* Opens Nuvio RS once it is closed. A program of its own that streambuf.c carries inside and gives to
 * the ELF loader: when the helper itself loaded the system's libraries for this, the loader stopped it
 * and its port stayed taken until the console was restarted. */
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <time.h>

typedef struct {
    uint32_t size, user, opt;
    uint64_t crash_report;
    uint32_t check_flag;
} Launch;

int sceUserServiceInitialize(void *);
int sceUserServiceGetForegroundUser(uint32_t *);
int sceSystemServiceLaunchApp(const char *title, char **argv, Launch *);
int sceSystemServiceGetAppIdOfRunningBigApp(void);
int sceSystemServiceGetAppTitleId(int app, char *title);

static const char ID[] = "PPSA98787";

static void say(const char *what, unsigned code) {
    FILE *f = fopen("/data/streambuf/streambuf.log", "a");
    if (!f) return;
    fprintf(f, "relaunch: %s 0x%x\n", what, code);
    fclose(f);
}

int main(void) {
    /* It may still be closing. Something else that was opened meanwhile is left alone. */
    for (int i = 0;; i++) {
        char id[32] = {0};
        int app = sceSystemServiceGetAppIdOfRunningBigApp();
        if (app <= 0) break;
        (void)sceSystemServiceGetAppTitleId(app, id);
        if (strcmp(id, ID) != 0 || i >= 20) { say("something is open", (unsigned)app); return 1; }
        struct timespec w = { 0, 500000000L };
        nanosleep(&w, NULL);
    }
    Launch c;
    memset(&c, 0, sizeof(c));
    c.size = sizeof(c);
    (void)sceUserServiceInitialize(NULL);
    int rc = sceUserServiceGetForegroundUser(&c.user);
    if (rc != 0) { say("no user", (unsigned)rc); return 1; }
    char *argv[] = { NULL };
    rc = sceSystemServiceLaunchApp(ID, argv, &c);
    say("opened", (unsigned)rc);
    return rc < 0;
}
