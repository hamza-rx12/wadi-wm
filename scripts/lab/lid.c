// A lid switch for the disposable guest. Reads one state per line, 1 is closed.
#include <fcntl.h>
#include <linux/uinput.h>
#include <stdio.h>
#include <string.h>
#include <sys/ioctl.h>
#include <unistd.h>

int main(void) {
    char line[16], flags[4096];
    FILE *cmdline = fopen("/proc/cmdline", "r");
    if (!cmdline || !fgets(flags, sizeof flags, cmdline) || !strstr(flags, "wadi.lab=1"))
        return 1;
    fclose(cmdline);
    int fd = open("/dev/uinput", O_WRONLY | O_CLOEXEC);
    struct uinput_setup setup = {.id = {.bustype = BUS_VIRTUAL}, .name = "Wadi Lab Lid"};
    if (fd < 0 || ioctl(fd, UI_SET_EVBIT, EV_SW) || ioctl(fd, UI_SET_SWBIT, SW_LID) ||
        ioctl(fd, UI_DEV_SETUP, &setup) || ioctl(fd, UI_DEV_CREATE))
        return 2;
    setvbuf(stdout, NULL, _IOLBF, 0);
    puts("lid ready");
    while (fgets(line, sizeof line, stdin)) {
        struct input_event events[2] = {{.type = EV_SW, .code = SW_LID, .value = line[0] == '1'},
                                        {.type = EV_SYN, .code = SYN_REPORT}};
        if (write(fd, events, sizeof events) != sizeof events)
            return 3;
    }
    return 0;
}
