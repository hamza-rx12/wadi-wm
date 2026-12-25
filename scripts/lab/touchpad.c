// Guest-only multi-touch touchpad, 100 x 70 mm. Reads one gesture per line.
//   move FINGERS DX DY MS   parallel fingers, in mm
//   pinch DISTANCE MS       two fingers from 20 mm apart, wider by DISTANCE
//   rest FINGERS MS         still fingers
//   tap                     one finger, briefly
#include <fcntl.h>
#include <linux/uinput.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <unistd.h>

enum { UNITS = 40, WIDTH = 100, HEIGHT = 70, STEP_MS = 10 };
static int fd;

static void emit(int type, int code, int value) {
    struct input_event event = {.type = type, .code = code, .value = value};
    if (write(fd, &event, sizeof event) != sizeof event)
        exit(3);
}

static void tools(int fingers) {
    static const int codes[] = {BTN_TOOL_FINGER, BTN_TOOL_DOUBLETAP, BTN_TOOL_TRIPLETAP,
                                BTN_TOOL_QUADTAP, BTN_TOOL_QUINTTAP};
    for (int i = 0; i < 5; ++i)
        emit(EV_KEY, codes[i], fingers == i + 1);
    emit(EV_KEY, BTN_TOUCH, fingers > 0);
}

static void place(int slot, double x, double y) {
    emit(EV_ABS, ABS_MT_SLOT, slot);
    emit(EV_ABS, ABS_MT_POSITION_X, x * UNITS);
    emit(EV_ABS, ABS_MT_POSITION_Y, y * UNITS);
    if (slot == 0) {
        emit(EV_ABS, ABS_X, x * UNITS);
        emit(EV_ABS, ABS_Y, y * UNITS);
    }
}

// Fingers sit beside each other. The gap between them changes by `spread`.
static void play(int fingers, double gap, double spread, double dx, double dy, int ms) {
    static int tracking;
    int steps = ms / STEP_MS;
    for (int step = 0; step <= steps; ++step) {
        double done = steps ? (double)step / steps : 0;
        for (int i = 0; i < fingers; ++i) {
            double offset = (i - (fingers - 1) / 2.) * (gap + spread * done);
            if (step == 0) {
                emit(EV_ABS, ABS_MT_SLOT, i);
                emit(EV_ABS, ABS_MT_TRACKING_ID, tracking++ & 0xffff);
            }
            place(i, WIDTH / 2. + offset + dx * (done - .5), HEIGHT / 2. + dy * (done - .5));
        }
        if (step == 0)
            tools(fingers);
        emit(EV_SYN, SYN_REPORT, 0);
        usleep(STEP_MS * 1000);
    }
    for (int i = 0; i < fingers; ++i) {
        emit(EV_ABS, ABS_MT_SLOT, i);
        emit(EV_ABS, ABS_MT_TRACKING_ID, -1);
    }
    tools(0);
    emit(EV_SYN, SYN_REPORT, 0);
}

static void axis(int code, int max, int resolution) {
    struct uinput_abs_setup setup = {
        .code = code, .absinfo = {.maximum = max, .resolution = resolution}};
    if (ioctl(fd, UI_ABS_SETUP, &setup))
        exit(2);
}

int main(void) {
    char line[128];
    FILE *cmdline = fopen("/proc/cmdline", "r");
    char flags[4096];
    if (!cmdline || !fgets(flags, sizeof flags, cmdline) || !strstr(flags, "wadi.lab=1"))
        return 1;
    fclose(cmdline);
    fd = open("/dev/uinput", O_WRONLY | O_CLOEXEC);
    if (fd < 0)
        return 2;
    static const int keys[] = {BTN_LEFT, BTN_TOUCH, BTN_TOOL_FINGER, BTN_TOOL_DOUBLETAP,
                               BTN_TOOL_TRIPLETAP, BTN_TOOL_QUADTAP, BTN_TOOL_QUINTTAP};
    ioctl(fd, UI_SET_EVBIT, EV_KEY);
    ioctl(fd, UI_SET_EVBIT, EV_ABS);
    for (size_t i = 0; i < sizeof keys / sizeof *keys; ++i)
        ioctl(fd, UI_SET_KEYBIT, keys[i]);
    ioctl(fd, UI_SET_PROPBIT, INPUT_PROP_POINTER);
    ioctl(fd, UI_SET_PROPBIT, INPUT_PROP_BUTTONPAD);
    axis(ABS_X, WIDTH * UNITS, UNITS);
    axis(ABS_Y, HEIGHT * UNITS, UNITS);
    axis(ABS_MT_SLOT, 4, 0);
    axis(ABS_MT_TRACKING_ID, 0xffff, 0);
    axis(ABS_MT_POSITION_X, WIDTH * UNITS, UNITS);
    axis(ABS_MT_POSITION_Y, HEIGHT * UNITS, UNITS);
    struct uinput_setup setup = {.id = {.bustype = BUS_VIRTUAL}, .name = "Wadi Lab Touchpad"};
    if (ioctl(fd, UI_DEV_SETUP, &setup) || ioctl(fd, UI_DEV_CREATE))
        return 2;
    setvbuf(stdout, NULL, _IOLBF, 0);
    puts("touchpad ready");
    while (fgets(line, sizeof line, stdin)) {
        int fingers, ms;
        double x, y;
        if (sscanf(line, "move %d %lf %lf %d", &fingers, &x, &y, &ms) == 4)
            play(fingers, 14, 0, x, y, ms);
        else if (sscanf(line, "pinch %lf %d", &x, &ms) == 2)
            play(2, 20, x, 0, 0, ms);
        else if (sscanf(line, "rest %d %d", &fingers, &ms) == 2)
            play(fingers, 14, 0, 0, 0, ms);
        else if (!strncmp(line, "tap", 3))
            play(1, 0, 0, 0, 0, 40);
        else
            break;
        puts("done");
    }
    ioctl(fd, UI_DEV_DESTROY);
    return 0;
}
