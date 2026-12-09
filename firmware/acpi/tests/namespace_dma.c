/* Hardware-free runtime boundary fixture. No interpreter initialization. */
#include <assert.h>
#include <string.h>
#include "../runtime.c"
struct uacpi_namespace_node {
    struct uacpi_namespace_node *parent;
    int dma, cca, no_crs, scope;
    uint64_t value;
    uacpi_status dma_status, cca_status;
    struct native_window window;
};
uacpi_namespace_node *uacpi_namespace_node_parent(uacpi_namespace_node *n) { return n->parent; }
uacpi_object_name uacpi_namespace_node_name(const uacpi_namespace_node *n) { (void)n; return (uacpi_object_name){.text={'T','E','S','T'}}; }
uacpi_status uacpi_namespace_node_is(const uacpi_namespace_node *n, uacpi_object_type t, uacpi_bool *out) { (void)n; *out=t==UACPI_OBJECT_DEVICE && !n->scope; return UACPI_STATUS_OK; }
uacpi_status uacpi_namespace_node_find(uacpi_namespace_node *n, const char *name, uacpi_namespace_node **out) {
    *out=n;
    if (!strcmp(name,"_CRS")) return n->no_crs ? UACPI_STATUS_NOT_FOUND : UACPI_STATUS_OK;
    return (strcmp(name,"_DMA")==0 ? n->dma : n->cca) ? UACPI_STATUS_OK : UACPI_STATUS_NOT_FOUND;
}
uacpi_status uacpi_eval_simple_integer(uacpi_namespace_node *n, const char *name, uint64_t *out) {
    if (strcmp(name,"_CCA")) { *out=0; return UACPI_STATUS_OK; }
    if (!n->cca) return UACPI_STATUS_NOT_FOUND;
    *out=n->value; return n->cca_status;
}
uacpi_status uacpi_for_each_device_resource(uacpi_namespace_node *n, const char *name, uacpi_resource_iteration_callback cb, void *user) {
    if (!strcmp(name,"_CRS")) return UACPI_STATUS_OK;
    if (!n->dma) return UACPI_STATUS_NOT_FOUND;
    if (n->dma_status) return n->dma_status;
    uacpi_resource r={.type=UACPI_RESOURCE_TYPE_ADDRESS64};
    r.address64.common.type=n->window.kind;
    r.address64.common.fixed_min_address=1; r.address64.common.fixed_max_address=1;
    r.address64.minimum=n->window.minimum; r.address64.maximum=n->window.maximum;
    r.address64.translation_offset=n->window.translation; r.address64.address_length=n->window.length;
    cb(user,&r); return UACPI_STATUS_OK;
}
static struct native_window w(uint64_t start, uint64_t len, uint64_t offset) {
    return (struct native_window){.minimum=start,.maximum=start+len-1,.length=len,.translation=offset};
}
static struct native_root output;
static struct root_diagnostic diagnostic;
static uacpi_status extract(uacpi_namespace_node *n) {
    struct roots_context ctx={&output,1,0,UACPI_STATUS_OK,&diagnostic};
    uacpi_iteration_decision decision = root(&ctx,n,0);
    if (ctx.status == UACPI_STATUS_OK) assert(decision == UACPI_ITERATION_DECISION_NEXT_PEER);
    else assert(decision == UACPI_ITERATION_DECISION_BREAK);
    return ctx.status;
}
int main(void) {
    uacpi_namespace_node parent={.cca=1,.value=0};
    uacpi_namespace_node child={.parent=&parent,.cca=1,.value=1};
    assert(extract(&child)==UACPI_STATUS_OK);
    /* Descendant _CCA must not override inherited ancestor policy. */
    assert(output.cca_present && output.cca==0);
    child.cca_status=UACPI_STATUS_NOT_FOUND; /* ignored overridden method */
    assert(extract(&child)==UACPI_STATUS_OK);
    parent.cca_status=UACPI_STATUS_NOT_FOUND;
    assert(extract(&child)==UACPI_STATUS_NOT_FOUND && diagnostic.stage==ROOT_CCA);
    parent.cca_status=UACPI_STATUS_OK; child.cca=0; parent.cca=0;
    child.dma=1; child.dma_status=UACPI_STATUS_NOT_FOUND;
    assert(extract(&child)==UACPI_STATUS_NOT_FOUND && diagnostic.stage==ROOT_DMA);
    child.dma_status=UACPI_STATUS_OK; child.window=w(0x1000,0x1000,0x10000);
    parent.dma=1; parent.window=w(0x11000,0x1000,0x100000);
    assert(extract(&child)==UACPI_STATUS_OK);
#ifdef EXPECT_NAMESPACE_EVIDENCE
    assert(output.namespace_nodes==2 && output.dma_definitions==2);
    assert(output.effective_count==1 && output.effective[0].translation==0x110000);
    assert(output.dma[0].translation==0x10000); /* local API preserved */
    parent.window=w(0x11001,0xfff,0x100000); /* partial coverage rejected */
    assert(extract(&child)!=UACPI_STATUS_OK);
    parent.window=w(0x11000,0x1000,UINT64_MAX);
    assert(extract(&child)!=UACPI_STATUS_OK);
    parent.window=w(0x11000,0x1000,0); parent.window.kind=1;
    assert(extract(&child)!=UACPI_STATUS_OK);
    child.dma=0; parent.dma=0;
    assert(extract(&child)==UACPI_STATUS_OK);
    assert(output.dma_definitions==0 && output.effective_count==0 && !output.cca_present);
    parent.dma=1; parent.window=w(0x1000,0x1000,0x10000);
    assert(extract(&child)==UACPI_STATUS_OK && !output.dma_present && output.dma_definitions==1);
    parent.no_crs=1;
    assert(extract(&child)==UACPI_STATUS_NOT_FOUND);
    parent.no_crs=0; parent.scope=1;
    assert(extract(&child)==UACPI_STATUS_OK && output.dma_definitions==0);
    parent.scope=0; parent.cca=1; parent.value=2;
    assert(extract(&child)==UACPI_STATUS_INVALID_ARGUMENT);
    parent.cca=0;
    struct native_root r={0};
    struct native_window pair[]={w(0,16,32),w(16,16,64)};
    assert(compose_dma(&r,pair,2)==UACPI_STATUS_OK);
    struct native_window covering=w(32,64,128);
    assert(compose_dma(&r,&covering,1)==UACPI_STATUS_OK);
    assert(r.effective[0].translation==160 && r.effective[1].translation==192);
    pair[1]=w(15,16,64); r=(struct native_root){0};
    assert(compose_dma(&r,pair,2)!=UACPI_STATUS_OK);
    pair[1]=w(16,16,16); /* translated overlap */
    assert(compose_dma(&r,pair,2)!=UACPI_STATUS_OK);
    assert(compose_dma(&r,pair,0)!=UACPI_STATUS_OK);
    covering=w(UINT64_MAX-15,16,0);
    assert(compose_dma(&r,&covering,1)!=UACPI_STATUS_OK);
    child.parent=&child; /* bounded traversal */
    assert(extract(&child)==UACPI_STATUS_OUT_OF_MEMORY);
#endif
    return 0;
}
