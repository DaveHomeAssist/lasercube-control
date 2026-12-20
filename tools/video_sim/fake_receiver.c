// Offline fixture only. No SDK, discovery, network or actual receiver.
// A small dynamic library checks the helper's C calls across a process boundary.
#include <stdbool.h>
#include <stdint.h>
#include <string.h>
#include <unistd.h>

typedef struct { const char *name, *address; } Source;
typedef struct {
    Source source;
    int32_t colour, bandwidth;
    bool fields;
    const char *name;
} Settings;
typedef struct {
    int32_t width, height;
    uint32_t fourcc;
    int32_t num, den;
    float aspect;
    int32_t kind;
    int64_t timecode;
    uint8_t *data;
    int32_t stride;
    const char *metadata;
    int64_t timestamp;
} Frame;
static Source sources[] = {{"Test Composition", "A"}, {"Test Composition", "B"}};
static uint8_t pixels[180][320][4];
static bool borrowed;
static int count;
const char *NDIlib_version(void) { return "6.0 mock"; }
bool NDIlib_initialize(void) { return true; }
void NDIlib_destroy(void) {}
void *NDIlib_find_create_v2(void *unused) { return sources; }
void NDIlib_find_destroy(void *f) {}
bool NDIlib_find_wait_for_sources(void *f, int32_t ms) {
    usleep(1000*ms);
    return true;
}
Source *NDIlib_find_get_current_sources(void *f, uint32_t *n) {
    *n = 2;
    return sources;
}
void *NDIlib_recv_create_v3(Settings *s) {
    if (s->colour || s->fields || s->bandwidth != 100 ||
        strcmp(s->source.name, sources[1].name) ||
        strcmp(s->source.address, sources[1].address))
        return NULL;
    return pixels;
}
int NDIlib_recv_capture_v3(void *rx, Frame *f, void *audio, void *metadata, int ms) {
    if (borrowed || audio || metadata || count == 12) return 4;
    usleep(40000);
    borrowed = true;
    memset(pixels, 0, sizeof pixels);
    for (int y=30; y<90; y++)
        for (int x=40+count; x<100+count; x++)
            pixels[y][x][2]=255;
    *f = (Frame){320,180,0x58524742,25,1,16.0f/9,1,0,&pixels[0][0][0],
                 320*4,NULL,++count};
    return 1;
}
void NDIlib_recv_free_video_v2(void *rx, Frame *f) { borrowed = false; }
void NDIlib_recv_destroy(void *rx) {}
