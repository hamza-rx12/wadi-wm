// Guest-only fbdev smoke test. No modesets, DRM master or input handling.
#include <EGL/egl.h>
#include <GLES2/gl2.h>
#include <linux/fb.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>

int main(int argc, char **argv) {
    FILE *cmdline = fopen("/proc/cmdline", "r");
    char flags[4096];
    if (!cmdline || !fgets(flags, sizeof flags, cmdline) || !strstr(flags, "wadi.lab=1"))
        return 1;
    fclose(cmdline);
    FILE *fb = fopen("/dev/fb0", "r+b");
    struct fb_var_screeninfo v;
    struct fb_fix_screeninfo f;
    if (!fb || ioctl(fileno(fb), FBIOGET_VSCREENINFO, &v) ||
        ioctl(fileno(fb), FBIOGET_FSCREENINFO, &f) || v.bits_per_pixel != 32 ||
        v.red.offset != 16 || v.green.offset != 8 || v.blue.offset != 0 ||
        v.xres != 800 || v.yres != 600 || f.line_length != v.xres * 4)
        return 2;

    EGLDisplay display = eglGetDisplay(EGL_DEFAULT_DISPLAY);
    EGLConfig config;
    EGLint count;
    const EGLint attrs[] = {EGL_SURFACE_TYPE, EGL_PBUFFER_BIT, EGL_RENDERABLE_TYPE,
                            EGL_OPENGL_ES2_BIT, EGL_NONE};
    if (!eglInitialize(display, NULL, NULL) ||
        !eglChooseConfig(display, attrs, &config, 1, &count) || count != 1)
        return 3;
    const EGLint context[] = {EGL_CONTEXT_CLIENT_VERSION, 2, EGL_NONE};
    const EGLint size[] = {EGL_WIDTH, 800, EGL_HEIGHT, 600, EGL_NONE};
    EGLContext ctx = eglCreateContext(display, config, EGL_NO_CONTEXT, context);
    EGLSurface surface = eglCreatePbufferSurface(display, config, size);
    if (!eglMakeCurrent(display, surface, surface, ctx))
        return 4;
    printf("LAB RENDERER %s\n", glGetString(GL_RENDERER));
    glClearColor(0, 0, 0, 1);
    glClear(GL_COLOR_BUFFER_BIT);
    if (argc == 1) {
        glEnable(GL_SCISSOR_TEST);
        for (int i = 0; i < 2; ++i) {
            glScissor(400 * i, 0, 400, 600);
            glClearColor(i, 0, 1 - i, 1);
            glClear(GL_COLOR_BUFFER_BIT);
        }
    } else if (argc != 2 || strcmp(argv[1], "blank")) {
        return 5;
    }
    // RGBA bytes map to BGRX on this little-endian guest. Red left, blue right.
    static unsigned char pixels[600][800][4];
    glReadPixels(0, 0, 800, 600, GL_RGBA, GL_UNSIGNED_BYTE, pixels);
    if (glGetError() != GL_NO_ERROR || fwrite(pixels, sizeof pixels, 1, fb) != 1 || fclose(fb))
        return 6;
    eglMakeCurrent(display, EGL_NO_SURFACE, EGL_NO_SURFACE, EGL_NO_CONTEXT);
    eglDestroySurface(display, surface);
    eglDestroyContext(display, ctx);
    eglTerminate(display);
    return 0;
}
