/* Pinned uACPI structs and C callback ABI stay inside firmware. */
#include <uacpi/kernel_api.h>
#include <uacpi/uacpi.h>
#include <uacpi/utilities.h>
#include <uacpi/resources.h>
#include <uacpi/namespace.h>
#include <uacpi/acpi.h>
#include <stdint.h>
extern int aluminos_pci_open(uint16_t, uint8_t, uint8_t, uint8_t, void **);
uacpi_status uacpi_kernel_pci_device_open(uacpi_pci_address a, uacpi_handle *out)
{ return aluminos_pci_open(a.segment, a.bus, a.device, a.function, out); }
int aluminos_uacpi_start(void)
{
    uacpi_status s = uacpi_initialize(UACPI_FLAG_BAD_CSUM_FATAL |
        UACPI_FLAG_BAD_TBL_SIGNATURE_FATAL | UACPI_FLAG_PROACTIVE_TBL_CSUM);
    if (s != UACPI_STATUS_OK) return s;
    s = uacpi_namespace_load();
    if (s != UACPI_STATUS_OK) return s;
    return uacpi_namespace_initialize();
}

#define WINDOW_LIMIT 16
/* Only normalized scalar records cross into Rust. No upstream ABI types. */
struct native_window {
    uint64_t minimum, maximum, translation, length;
    uint8_t kind;
    uint8_t reserved[7];
};
struct native_root {
    uint64_t segment, base_bus, cca;
    uint32_t crs_count, dma_count, dma_present, cca_present;
    struct native_window crs[WINDOW_LIMIT], dma[WINDOW_LIMIT];
};
struct resource_context {
    struct native_window *windows;
    uint32_t *count;
    uacpi_status status;
    int dma;
};
static uacpi_iteration_decision resource(void *user, uacpi_resource *r)
{
    struct resource_context *ctx = user;
    uacpi_resource_address_common *c;
    struct native_window w = {0};
    uacpi_resource_source *source;
#define ADDRESS(bits) \
    c = &r->address##bits.common; source = &r->address##bits.source; \
    w.minimum = r->address##bits.minimum; w.maximum = r->address##bits.maximum; \
    w.translation = r->address##bits.translation_offset; \
    w.length = r->address##bits.address_length
    switch (r->type) {
    case UACPI_RESOURCE_TYPE_END_TAG: return UACPI_ITERATION_DECISION_CONTINUE;
    /* Fixed SystemIO consumer reservations are not PCI translation windows. */
    case UACPI_RESOURCE_TYPE_IO:
    case UACPI_RESOURCE_TYPE_FIXED_IO:
        if (ctx->dma) { ctx->status = UACPI_STATUS_UNIMPLEMENTED; goto stop; }
        return UACPI_ITERATION_DECISION_CONTINUE;
    case UACPI_RESOURCE_TYPE_ADDRESS16: ADDRESS(16); break;
    case UACPI_RESOURCE_TYPE_ADDRESS32: ADDRESS(32); break;
    case UACPI_RESOURCE_TYPE_ADDRESS64: ADDRESS(64); break;
    default: ctx->status = UACPI_STATUS_UNIMPLEMENTED; goto stop;
    }
#undef ADDRESS
    if (c->direction == UACPI_CONSUMER && !ctx->dma) return UACPI_ITERATION_DECISION_CONTINUE;
    if (source->length || c->decode_type != UACPI_POSITIVE_DECODE ||
        !c->fixed_min_address || !c->fixed_max_address || c->type > UACPI_RANGE_BUS ||
        (c->type == UACPI_RANGE_IO && (c->attribute.io.translation || c->attribute.io.translation_type)) ||
        (c->type == UACPI_RANGE_MEMORY && c->attribute.memory.translation)) {
        ctx->status = UACPI_STATUS_UNIMPLEMENTED; goto stop;
    }
    if (!w.length) return UACPI_ITERATION_DECISION_CONTINUE;
    if (*ctx->count == WINDOW_LIMIT) { ctx->status = UACPI_STATUS_OUT_OF_MEMORY; goto stop; }
    w.kind = c->type;
    ctx->windows[(*ctx->count)++] = w;
    return UACPI_ITERATION_DECISION_CONTINUE;
stop:
    return UACPI_ITERATION_DECISION_BREAK;
}
static uacpi_status resources(uacpi_namespace_node *node, const char *method,
                             struct native_window *windows, uint32_t *count)
{
    struct resource_context ctx = {windows, count, UACPI_STATUS_OK, method[1] == 'D'};
    uacpi_status s = uacpi_for_each_device_resource(node, method, resource, &ctx);
    return s == UACPI_STATUS_OK ? ctx.status : s;
}
static uacpi_status optional_integer(uacpi_namespace_node *node, const char *name,
                                     uint64_t *out)
{
    uacpi_status s = uacpi_eval_simple_integer(node, name, out);
    if (s == UACPI_STATUS_NOT_FOUND) { *out = 0; return UACPI_STATUS_OK; }
    return s;
}
/* Stable numeric diagnostic ABI: no namespace pointers escape. */
enum root_stage { ROOT_WALK = 1, ROOT_HID, ROOT_CID, ROOT_STA,
    ROOT_CAPACITY, ROOT_SEG, ROOT_BBN, ROOT_CRS, ROOT_CCA, ROOT_DMA };
struct root_diagnostic { uint32_t stage; uint8_t node[4]; };
struct roots_context {
    struct native_root *out;
    size_t capacity, count;
    uacpi_status status;
    struct root_diagnostic *diagnostic;
};
static void root_stage(struct roots_context *ctx, uint32_t stage,
                       uacpi_namespace_node *node)
{
    ctx->diagnostic->stage = stage;
    uacpi_object_name name = uacpi_namespace_node_name(node);
    for (unsigned i = 0; i < 4; i++) ctx->diagnostic->node[i] = name.text[i];
}
static uacpi_iteration_decision root(void *user, uacpi_namespace_node *node, uint32_t depth)
{
    (void)depth;
    struct roots_context *ctx = user;
    root_stage(ctx, ROOT_CAPACITY, node);
    if (ctx->count == ctx->capacity) { ctx->status = UACPI_STATUS_OUT_OF_MEMORY; goto stop; }
    struct native_root *r = &ctx->out[ctx->count];
    *r = (struct native_root){0};
#define CHECK(expr) do { ctx->status = (expr); if (ctx->status != UACPI_STATUS_OK) goto stop; } while (0)
    root_stage(ctx, ROOT_SEG, node);
    CHECK(optional_integer(node, "_SEG", &r->segment));
    root_stage(ctx, ROOT_BBN, node);
    CHECK(optional_integer(node, "_BBN", &r->base_bus));
    root_stage(ctx, ROOT_CRS, node);
    CHECK(resources(node, "_CRS", r->crs, &r->crs_count));
    /* _CCA is inherited from the nearest ancestor that defines it. */
    for (uacpi_namespace_node *p = node; p; p = uacpi_namespace_node_parent(p)) {
        root_stage(ctx, ROOT_CCA, p);
        ctx->status = uacpi_eval_simple_integer(p, "_CCA", &r->cca);
        if (ctx->status == UACPI_STATUS_NOT_FOUND) continue;
        if (ctx->status != UACPI_STATUS_OK) goto stop;
        r->cca_present = 1;
        break;
    }
    root_stage(ctx, ROOT_DMA, node);
    ctx->status = resources(node, "_DMA", r->dma, &r->dma_count);
    if (ctx->status == UACPI_STATUS_OK) r->dma_present = 1;
    else if (ctx->status != UACPI_STATUS_NOT_FOUND) goto stop;
    ctx->status = UACPI_STATUS_OK;
    ctx->count++;
    return UACPI_ITERATION_DECISION_CONTINUE;
stop:
    return UACPI_ITERATION_DECISION_BREAK;
#undef CHECK
}
/* Unlike the convenience find-devices helper, propagate malformed _HID/_CID
 * and _STA errors instead of silently treating them as missing devices. */
static int root_id(const uacpi_id_string *id)
{
    if (id->size != 8) return 0;
    const char *a = "PNP0A08", *b = "PNP0A03";
    unsigned same_a = 1, same_b = 1;
    for (unsigned i = 0; i < 8; i++) {
        same_a &= id->value[i] == a[i]; same_b &= id->value[i] == b[i];
    }
    return same_a || same_b;
}
static uacpi_iteration_decision candidate(void *user, uacpi_namespace_node *node, uint32_t depth)
{
    struct roots_context *ctx = user;
    uacpi_id_string *hid = UACPI_NULL;
    uacpi_pnp_id_list *cid = UACPI_NULL;
    int match = 0;
    root_stage(ctx, ROOT_HID, node);
    uacpi_status s = uacpi_eval_hid(node, &hid);
    if (s == UACPI_STATUS_OK) { match = root_id(hid); uacpi_free_id_string(hid); }
    else if (s != UACPI_STATUS_NOT_FOUND) goto error;
    if (!match) {
        root_stage(ctx, ROOT_CID, node);
        s = uacpi_eval_cid(node, &cid);
        if (s == UACPI_STATUS_OK) {
            for (uint32_t i = 0; i < cid->num_ids; i++) match |= root_id(&cid->ids[i]);
            uacpi_free_pnp_id_list(cid);
        } else if (s != UACPI_STATUS_NOT_FOUND) goto error;
    }
    if (!match) return UACPI_ITERATION_DECISION_CONTINUE;
    uint32_t sta;
    root_stage(ctx, ROOT_STA, node);
    s = uacpi_eval_sta(node, &sta);
    if (s != UACPI_STATUS_OK) goto error;
    if (!(sta & ACPI_STA_RESULT_DEVICE_PRESENT)) return UACPI_ITERATION_DECISION_NEXT_PEER;
    return root(user, node, depth);
error:
    ctx->status = s;
    return UACPI_ITERATION_DECISION_BREAK;
}
int aluminos_uacpi_roots(struct native_root *out, size_t capacity, size_t *count,
                        struct root_diagnostic *diagnostic)
{
    *diagnostic = (struct root_diagnostic){ROOT_WALK, {0}};
    struct roots_context ctx = {out, capacity, 0, UACPI_STATUS_OK, diagnostic};
    uacpi_status s = uacpi_namespace_for_each_child(uacpi_namespace_root(),
        candidate, UACPI_NULL, UACPI_OBJECT_DEVICE_BIT, UACPI_MAX_DEPTH_ANY, &ctx);
    if (s != UACPI_STATUS_OK)
        *diagnostic = (struct root_diagnostic){ROOT_WALK, {0}};
    *count = ctx.count;
    return s == UACPI_STATUS_OK ? ctx.status : s;
}

_Static_assert(sizeof(struct root_diagnostic) == 8, "root diagnostic ABI");
_Static_assert(sizeof(struct native_window) == 40, "native window ABI");
_Static_assert(sizeof(struct native_root) == 1320, "native root ABI");
#ifdef ALUMINOS_HOST_FIXTURES
/* Actual pinned resource decoding, with a bounded byte fixture, never AML execution. */
int aluminos_resource_fixture(void)
{
    uint8_t bytes[46] = {0x8a, 43, 0, 0, 12, 0};
    /* granularity 0; minimum 0x1000; maximum 0x1fff; translation 0x10000; length 0x1000 */
    bytes[15] = 0x10;
    bytes[22] = 0xff; bytes[23] = 0x1f;
    bytes[32] = 1;
    bytes[39] = 0x10;
    uacpi_data_view view = {.bytes=bytes, .length=sizeof(bytes)};
    uacpi_resource *r = UACPI_NULL;
    uacpi_status s = uacpi_get_resource_from_buffer(view, &r);
    if (s != UACPI_STATUS_OK) return s;
    struct native_window windows[WINDOW_LIMIT] = {0};
    uint32_t count=0;
    struct resource_context ctx = {windows, &count, UACPI_STATUS_OK, 0};
    resource(&ctx, r);
    int result = !(ctx.status == UACPI_STATUS_OK && count == 1 &&
        windows[0].minimum == 0x1000 && windows[0].maximum == 0x1fff &&
        windows[0].translation == 0x10000 && windows[0].length == 0x1000);
    count=WINDOW_LIMIT; resource(&ctx,r);
    result |= ctx.status != UACPI_STATUS_OUT_OF_MEMORY;
    ctx.status=UACPI_STATUS_OK; count=0;
    r->address64.common.decode_type=UACPI_SUBTRACTIVE_DECODE;
    resource(&ctx,r); result |= ctx.status != UACPI_STATUS_UNIMPLEMENTED;
    uacpi_free_resource(r);
    view.length=4;
    result |= uacpi_get_resource_from_buffer(view,&r) == UACPI_STATUS_OK;
    return result;
}
#endif
