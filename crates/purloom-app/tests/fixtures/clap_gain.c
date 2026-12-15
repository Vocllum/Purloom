#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

_Static_assert(sizeof(float) == 4, "gain preset requires binary32");

typedef struct { uint32_t major, minor, revision; } Version;
typedef struct {
    Version version;
    const char *id, *name, *vendor, *url, *manual, *support, *release, *description;
    const char *const *features;
} Descriptor;
typedef struct {
    uint32_t size, time;
    uint16_t space, type;
    uint32_t flags;
} Header;
typedef struct {
    Header header;
    uint32_t id;
    void *cookie;
    int32_t note;
    int16_t port, channel, key;
    double value;
} Param;
typedef struct Events Events;
struct Events {
    void *ctx;
    uint32_t (*size)(const Events *);
    const Header *(*get)(const Events *, uint32_t);
};
typedef struct {
    float **f32;
    double **f64;
    uint32_t channels, latency;
    uint64_t constant_mask;
} Buffer;
typedef struct {
    int64_t time;
    uint32_t frames;
    const void *transport;
    const Buffer *in;
    Buffer *out;
    uint32_t inputs, outputs;
    const Events *events;
    const void *output_events;
} Process;
typedef struct Input Input;
typedef struct Output Output;
struct Input { void *ctx; int64_t (*read)(const Input *, void *, uint64_t); };
struct Output { void *ctx; int64_t (*write)(const Output *, const void *, uint64_t); };
typedef struct Plugin Plugin;
struct Plugin {
    const Descriptor *descriptor;
    void *data;
    bool (*init)(const Plugin *);
    void (*destroy)(const Plugin *);
    bool (*activate)(const Plugin *, double, uint32_t, uint32_t);
    void (*deactivate)(const Plugin *);
    bool (*start)(const Plugin *);
    void (*stop)(const Plugin *);
    void (*reset)(const Plugin *);
    int32_t (*process)(const Plugin *, const Process *);
    const void *(*extension)(const Plugin *, const char *);
    void (*on_main_thread)(const Plugin *);
};
typedef struct Factory Factory;
struct Factory {
    uint32_t (*count)(const Factory *);
    const Descriptor *(*describe)(const Factory *, uint32_t);
    const Plugin *(*create)(const Factory *, const void *, const char *);
};

static const char *const features[] = {"audio-effect", "stereo", NULL};
static const Descriptor desc = {
    {1, 2, 0}, "org.purloom.fixture.stereo-gain", "Stereo Gain", "Purloom",
    "", "", "", "1.0.0", "Stereo Gain", features
};
typedef struct { Plugin api; float gain; } Gain;

static void trace(char op) {
    FILE *f = fopen(__FILE__ ".trace", "a");
    if (f) {
        fprintf(f, "%c %ld\n", op, (long)getpid());
        fclose(f);
    }
}

static bool save(const Plugin *p, const Output *out) {
    const Gain *g = p->data;
    if (out->write(out, "GAIN", 4) != 4) return false;
    if (access(__FILE__ ".fail", F_OK) == 0) {
        trace('F');
        return false;
    }
    trace('S');
    return out->write(out, &g->gain, 4) == 4;
}

static bool load(const Plugin *p, const Input *in) {
    if (access(__FILE__ ".reject", F_OK) == 0) {
        trace('R');
        return false;
    }
    char magic[4];
    float value;
    if (in->read(in, magic, 4) != 4 || memcmp(magic, "GAIN", 4) != 0 ||
        in->read(in, &value, 4) != 4 ||
        !(value >= 0 && value <= 1)) return false;
    ((Gain *)p->data)->gain = value;
    trace('L');
    return true;
}

static const void *extension(const Plugin *p, const char *id) {
    static const struct {
        bool (*save)(const Plugin *, const Output *);
        bool (*load)(const Plugin *, const Input *);
    } state = {save, load};
    (void)p;
    return strcmp(id, "clap.state") == 0 ? &state : NULL;
}

static int32_t process(const Plugin *p, const Process *b) {
    if (b->inputs != 1 || b->outputs != 1 || b->in->channels != 2 ||
        b->out->channels != 2 || !b->in->f32 || !b->out->f32) return 0;
    Gain *g = p->data;
    if (g->gain == 0.625f && access(__FILE__ ".crash", F_OK) == 0) {
        trace('X');
        _exit(73);
    }
    if (g->gain == 0.625f && access(__FILE__ ".bad", F_OK) == 0) {
        trace('E');
        return 0;
    }
    const Events *events = b->events;
    for (uint32_t i = 0; events && i < events->size(events); ++i) {
        const Header *h = events->get(events, i);
        if (!h || h->space || h->type != 5 || h->size != sizeof(Param)) continue;
        Param event;
        memcpy(&event, h, sizeof(event));
        if (event.header.time == 0 && event.id == 7 && event.value >= 0 && event.value <= 1)
            g->gain = (float)event.value;
    }
    for (uint32_t c = 0; c < 2; ++c)
        for (uint32_t i = 0; i < b->frames; ++i)
            b->out->f32[c][i] = g->gain * b->in->f32[c][i];
    return 1;
}

static bool ready(const Plugin *p) { return p != NULL; }
static void noop(const Plugin *p) { (void)p; }
static void destroy(const Plugin *p) { free(p->data); }
static bool activate(const Plugin *p, double rate, uint32_t min, uint32_t max) {
    return p && rate > 0 && min > 0 && min <= max;
}
static uint32_t count(const Factory *f) { return f ? 1 : 0; }
static const Descriptor *describe(const Factory *f, uint32_t index) {
    return f && index == 0 ? &desc : NULL;
}
static const Plugin *create(const Factory *f, const void *host, const char *id) {
    if (!f || !host || strcmp(id, desc.id) != 0) return NULL;
    Gain *g = calloc(1, sizeof(*g));
    if (!g) return NULL;
    g->api = (Plugin){&desc, g, ready, destroy, activate, noop, ready, noop,
                      noop, process, extension, noop};
    g->gain = 0.5f;
    return &g->api;
}
static bool init(const char *path) { trace('I'); return path != NULL; }
static void deinit(void) {}
static const void *factory(const char *id) {
    static const Factory api = {count, describe, create};
    return strcmp(id, "clap.plugin-factory") == 0 ? &api : NULL;
}
const struct {
    Version version;
    bool (*init)(const char *);
    void (*deinit)(void);
    const void *(*factory)(const char *);
} clap_entry = {{1, 2, 0}, init, deinit, factory};
