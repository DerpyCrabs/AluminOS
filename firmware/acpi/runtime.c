/* Pinned uACPI structs and C callback ABI stay inside firmware. */
#include <uacpi/kernel_api.h>
#include <uacpi/uacpi.h>
#include <uacpi/utilities.h>
#include <uacpi/resources.h>
#include <uacpi/event.h>
#include <uacpi/tables.h>
#include <uacpi/namespace.h>
#include <uacpi/opregion.h>
#include <uacpi/acpi.h>
#include <stdint.h>
extern int aluminos_pci_open(uint16_t, uint8_t, uint8_t, uint8_t, void **);
uacpi_status uacpi_kernel_pci_device_open(uacpi_pci_address a, uacpi_handle *out)
{ return aluminos_pci_open(a.segment, a.bus, a.device, a.function, out); }
/* Each sensor is optional. Unknown firmware fields stay UINT32_MAX. */
struct native_power {
    uint32_t ac_online, battery_flags, battery_mv, temperature_dk, fixed_button_latched, percent;
    uint32_t battery_power_unit, battery_present_rate, battery_remaining_capacity;
    uint32_t battery_full_capacity, battery_design_capacity, battery_design_mv, battery_cycle_count;
    uint32_t ec_attached, ec_reads, ec_errors;
};
_Static_assert(sizeof(struct native_power) == 64, "native power ABI");

/* Bounded polled ACPI 1.0 Embedded Controller (ports 0x62/0x66 or ECDT/_CRS). */
#define EC_STATUS_OBF     0x01u
#define EC_STATUS_IBF     0x02u
#define EC_STATUS_SCI_EVT 0x20u
#define EC_CMD_READ       0x80u
#define EC_CMD_WRITE      0x81u
#define EC_CMD_QUERY      0x84u
#define EC_TIMEOUT_NS     20000000ULL
#define EC_QUERY_TIMEOUT_NS 2000000ULL

struct ec_state {
    uacpi_handle data_io;
    uacpi_handle cmd_io;
    volatile uint32_t lock;
    volatile uint32_t attached; /* 0 = none, 1 = ECDT, 2 = PNP0C09 */
    uint32_t reads;
    uint32_t writes;
    uint32_t errors;
};
static struct ec_state g_ec;

static int ec_trylock(struct ec_state *ec)
{
    return __atomic_exchange_n(&ec->lock, 1u, __ATOMIC_ACQUIRE) == 0u;
}

static int ec_lock(struct ec_state *ec)
{
    uint64_t start = uacpi_kernel_get_nanoseconds_since_boot();
    while (!ec_trylock(ec)) {
        if (uacpi_kernel_get_nanoseconds_since_boot() - start >= EC_TIMEOUT_NS) return 0;
        uacpi_kernel_stall(10);
    }
    return 1;
}

static void ec_unlock(struct ec_state *ec)
{
    __atomic_store_n(&ec->lock, 0u, __ATOMIC_RELEASE);
}

static int ec_wait_ibf_clear(struct ec_state *ec)
{
    uint64_t start = uacpi_kernel_get_nanoseconds_since_boot();
    for (;;) {
        uint8_t status = 0xff;
        if (uacpi_kernel_io_read8(ec->cmd_io, 0, &status) != UACPI_STATUS_OK) return 0;
        if ((status & EC_STATUS_IBF) == 0) return 1;
        if (uacpi_kernel_get_nanoseconds_since_boot() - start >= EC_TIMEOUT_NS) return 0;
        uacpi_kernel_stall(10);
    }
}

static int ec_wait_obf_set(struct ec_state *ec)
{
    uint64_t start = uacpi_kernel_get_nanoseconds_since_boot();
    for (;;) {
        uint8_t status = 0;
        if (uacpi_kernel_io_read8(ec->cmd_io, 0, &status) != UACPI_STATUS_OK) return 0;
        if ((status & EC_STATUS_OBF) != 0) return 1;
        if (uacpi_kernel_get_nanoseconds_since_boot() - start >= EC_TIMEOUT_NS) return 0;
        uacpi_kernel_stall(10);
    }
}

static void ec_drain_obf(struct ec_state *ec)
{
    for (unsigned i = 0; i < 16; i++) {
        uint8_t status = 0, dummy = 0;
        if (uacpi_kernel_io_read8(ec->cmd_io, 0, &status) != UACPI_STATUS_OK) break;
        if ((status & EC_STATUS_OBF) == 0) break;
        if (uacpi_kernel_io_read8(ec->data_io, 0, &dummy) != UACPI_STATUS_OK) break;
    }
}

static uacpi_status ec_read_byte(struct ec_state *ec, uint8_t reg, uint8_t *out)
{
    ec_drain_obf(ec);
    if (!ec_wait_ibf_clear(ec)) return UACPI_STATUS_TIMEOUT;
    if (uacpi_kernel_io_write8(ec->cmd_io, 0, EC_CMD_READ) != UACPI_STATUS_OK) return UACPI_STATUS_HARDWARE_TIMEOUT;
    if (!ec_wait_ibf_clear(ec)) return UACPI_STATUS_TIMEOUT;
    if (uacpi_kernel_io_write8(ec->data_io, 0, reg) != UACPI_STATUS_OK) return UACPI_STATUS_HARDWARE_TIMEOUT;
    if (!ec_wait_obf_set(ec)) return UACPI_STATUS_TIMEOUT;
    if (uacpi_kernel_io_read8(ec->data_io, 0, out) != UACPI_STATUS_OK) return UACPI_STATUS_HARDWARE_TIMEOUT;
    ec->reads++;
    return UACPI_STATUS_OK;
}

static uacpi_status ec_write_byte(struct ec_state *ec, uint8_t reg, uint8_t value)
{
    ec_drain_obf(ec);
    if (!ec_wait_ibf_clear(ec)) return UACPI_STATUS_TIMEOUT;
    if (uacpi_kernel_io_write8(ec->cmd_io, 0, EC_CMD_WRITE) != UACPI_STATUS_OK) return UACPI_STATUS_HARDWARE_TIMEOUT;
    if (!ec_wait_ibf_clear(ec)) return UACPI_STATUS_TIMEOUT;
    if (uacpi_kernel_io_write8(ec->data_io, 0, reg) != UACPI_STATUS_OK) return UACPI_STATUS_HARDWARE_TIMEOUT;
    if (!ec_wait_ibf_clear(ec)) return UACPI_STATUS_TIMEOUT;
    if (uacpi_kernel_io_write8(ec->data_io, 0, value) != UACPI_STATUS_OK) return UACPI_STATUS_HARDWARE_TIMEOUT;
    ec->writes++;
    return UACPI_STATUS_OK;
}

static uacpi_status ec_region_handler(uacpi_region_op op, uacpi_handle op_data)
{
    if (op == UACPI_REGION_OP_ATTACH || op == UACPI_REGION_OP_DETACH)
        return UACPI_STATUS_OK;
    if (op != UACPI_REGION_OP_READ && op != UACPI_REGION_OP_WRITE)
        return UACPI_STATUS_UNIMPLEMENTED;
    uacpi_region_rw_data *rw = op_data;
    struct ec_state *ec = rw->handler_context;
    if (!ec || !__atomic_load_n(&ec->attached, __ATOMIC_ACQUIRE) || rw->byte_width == 0 || rw->byte_width > 8 ||
        rw->offset > 255 || rw->offset + rw->byte_width > 256)
        return UACPI_STATUS_INVALID_ARGUMENT;
    if (!ec_lock(ec)) { ec->errors++; return UACPI_STATUS_TIMEOUT; }
    if (op == UACPI_REGION_OP_READ) {
        uint64_t value = 0;
        for (unsigned i = 0; i < rw->byte_width; i++) {
            uint8_t b = 0;
            uacpi_status s = ec_read_byte(ec, (uint8_t)(rw->offset + i), &b);
            if (s != UACPI_STATUS_OK) { ec->errors++; ec_unlock(ec); return s; }
            value |= ((uint64_t)b) << (i * 8);
        }
        rw->value = value;
        ec_unlock(ec);
        return UACPI_STATUS_OK;
    }
    for (unsigned i = 0; i < rw->byte_width; i++) {
        uint8_t b = (uint8_t)((rw->value >> (i * 8)) & 0xffu);
        uacpi_status s = ec_write_byte(ec, (uint8_t)(rw->offset + i), b);
        if (s != UACPI_STATUS_OK) { ec->errors++; ec_unlock(ec); return s; }
    }
    ec_unlock(ec);
    return UACPI_STATUS_OK;
}

uint32_t aluminos_uacpi_ec_status(void)
{
    if (!__atomic_load_n(&g_ec.attached, __ATOMIC_ACQUIRE))
        return 0u;
    if (!ec_trylock(&g_ec))
        return 0x100u;
    uint8_t status = 0xffu;
    uacpi_status s = uacpi_kernel_io_read8(g_ec.cmd_io, 0, &status);
    ec_unlock(&g_ec);
    if (s != UACPI_STATUS_OK)
        return 0x100u;
    return 0x100u | (uint32_t)status;
}

int32_t aluminos_uacpi_poll_ec_query(void)
{
    if (!__atomic_load_n(&g_ec.attached, __ATOMIC_ACQUIRE))
        return -1;
    if (!ec_trylock(&g_ec))
        return -1;
    uint8_t st = 0xffu;
    if (uacpi_kernel_io_read8(g_ec.cmd_io, 0, &st) != UACPI_STATUS_OK ||
        st == 0xffu || (st & EC_STATUS_SCI_EVT) == 0u || (st & EC_STATUS_IBF) != 0u) {
        ec_unlock(&g_ec);
        return -1;
    }
    if ((st & EC_STATUS_OBF) != 0u)
        ec_drain_obf(&g_ec);
    if (!ec_wait_ibf_clear(&g_ec) ||
        uacpi_kernel_io_write8(g_ec.cmd_io, 0, EC_CMD_QUERY) != UACPI_STATUS_OK) {
        ec_unlock(&g_ec);
        return -1;
    }
    uint64_t start = uacpi_kernel_get_nanoseconds_since_boot();
    int32_t result = -1;
    for (;;) {
        uint8_t cur = 0xffu;
        if (uacpi_kernel_io_read8(g_ec.cmd_io, 0, &cur) != UACPI_STATUS_OK || cur == 0xffu)
            break;
        if ((cur & EC_STATUS_OBF) != 0u) {
            uint8_t q = 0u;
            if (uacpi_kernel_io_read8(g_ec.data_io, 0, &q) == UACPI_STATUS_OK && q != 0u)
                result = (int32_t)q;
            break;
        }
        if (uacpi_kernel_get_nanoseconds_since_boot() - start >= EC_QUERY_TIMEOUT_NS)
            break;
        uacpi_kernel_stall(10);
    }
    ec_unlock(&g_ec);
    return result;
}

static int ec_attach(uacpi_namespace_node *node, uint64_t data_port, uint64_t cmd_port, uint32_t source)
{
    if (g_ec.attached || !data_port || !cmd_port || data_port == cmd_port ||
        data_port > 0xffff || cmd_port > 0xffff)
        return 0;
    uacpi_handle data_io = UACPI_NULL, cmd_io = UACPI_NULL;
    if (uacpi_kernel_io_map(data_port, 1, &data_io) != UACPI_STATUS_OK)
        return 0;
    if (uacpi_kernel_io_map(cmd_port, 1, &cmd_io) != UACPI_STATUS_OK) {
        uacpi_kernel_io_unmap(data_io);
        return 0;
    }
    g_ec.data_io = data_io;
    g_ec.cmd_io = cmd_io;
    __atomic_store_n(&g_ec.attached, source, __ATOMIC_RELEASE);
    uacpi_namespace_node *target = node ? node : uacpi_namespace_root();
    if (uacpi_install_address_space_handler(
            target, UACPI_ADDRESS_SPACE_EMBEDDED_CONTROLLER, ec_region_handler, &g_ec) != UACPI_STATUS_OK) {
        __atomic_store_n(&g_ec.attached, 0u, __ATOMIC_RELEASE);
        g_ec.data_io = UACPI_NULL;
        g_ec.cmd_io = UACPI_NULL;
        uacpi_kernel_io_unmap(cmd_io);
        uacpi_kernel_io_unmap(data_io);
        return 0;
    }
    (void)uacpi_reg_all_opregions(target, UACPI_ADDRESS_SPACE_EMBEDDED_CONTROLLER);
    return 1;
}

struct ec_ports_ctx {
    uint16_t ports[2];
    unsigned count;
};

static uacpi_iteration_decision ec_crs_port(void *user, uacpi_resource *r)
{
    struct ec_ports_ctx *ctx = user;
    if (ctx->count >= 2) return UACPI_ITERATION_DECISION_BREAK;
    if (r->type == UACPI_RESOURCE_TYPE_IO && r->io.minimum)
        ctx->ports[ctx->count++] = r->io.minimum;
    else if (r->type == UACPI_RESOURCE_TYPE_FIXED_IO && r->fixed_io.address)
        ctx->ports[ctx->count++] = r->fixed_io.address;
    return ctx->count >= 2 ? UACPI_ITERATION_DECISION_BREAK : UACPI_ITERATION_DECISION_CONTINUE;
}

static uacpi_iteration_decision discover_ec_device(void *user, uacpi_namespace_node *node, uacpi_u32 depth)
{
    (void)user; (void)depth;
    if (g_ec.attached) return UACPI_ITERATION_DECISION_BREAK;
    struct ec_ports_ctx ctx = {{0, 0}, 0};
    if (uacpi_for_each_device_resource(node, "_CRS", ec_crs_port, &ctx) == UACPI_STATUS_OK && ctx.count == 2) {
        if (ec_attach(node, ctx.ports[0], ctx.ports[1], 2))
            return UACPI_ITERATION_DECISION_BREAK;
    }
    return UACPI_ITERATION_DECISION_CONTINUE;
}

static void init_embedded_controller(void)
{
    uacpi_table tbl;
    if (uacpi_table_find_by_signature(ACPI_ECDT_SIGNATURE, &tbl) == UACPI_STATUS_OK) {
        const struct acpi_ecdt *ecdt = tbl.ptr;
        if (ecdt && ecdt->hdr.length >= sizeof(struct acpi_ecdt) &&
            ecdt->ec_data.address_space_id == ACPI_AS_ID_SYS_IO &&
            ecdt->ec_control.address_space_id == ACPI_AS_ID_SYS_IO) {
            uacpi_namespace_node *node = UACPI_NULL;
            if (ecdt->hdr.length > sizeof(struct acpi_ecdt) && ecdt->ec_id[0]) {
                (void)uacpi_namespace_node_find(UACPI_NULL, ecdt->ec_id, &node);
            }
            (void)ec_attach(node, ecdt->ec_data.address, ecdt->ec_control.address, 1);
        }
        uacpi_table_unref(&tbl);
    }
    if (!g_ec.attached) {
        uacpi_find_devices("PNP0C09", discover_ec_device, UACPI_NULL);
    }
}

static uacpi_iteration_decision read_adapter(void *user, uacpi_namespace_node *node, uacpi_u32 depth)
{
    (void)depth;
    struct native_power *out = user;
    uacpi_u64 value;
    if (uacpi_eval_simple_integer(node, "_PSR", &value) == UACPI_STATUS_OK && value <= 1) {
        out->ac_online = (uint32_t)value;
        if (value) return UACPI_ITERATION_DECISION_BREAK;
    }
    return UACPI_ITERATION_DECISION_CONTINUE;
}

static uint32_t pkg_u32(const uacpi_object_array *fields, unsigned index)
{
    uacpi_u64 val = 0;
    if (fields->count <= index) return UINT32_MAX;
    if (uacpi_object_get_integer(fields->objects[index], &val) != UACPI_STATUS_OK || val >= UINT32_MAX)
        return UINT32_MAX;
    return (uint32_t)val;
}

static void read_battery_info(uacpi_namespace_node *node, struct native_power *out)
{
    uacpi_object *info = UACPI_NULL;
    uacpi_object_array fields;
    if (uacpi_eval_simple_package(node, "_BIX", &info) == UACPI_STATUS_OK) {
        if (uacpi_object_get_package(info, &fields) == UACPI_STATUS_OK && fields.count >= 9) {
            out->battery_power_unit = pkg_u32(&fields, 1);
            out->battery_design_capacity = pkg_u32(&fields, 2);
            out->battery_full_capacity = pkg_u32(&fields, 3);
            out->battery_design_mv = pkg_u32(&fields, 5);
            out->battery_cycle_count = pkg_u32(&fields, 8);
            uacpi_object_unref(info);
            return;
        }
        uacpi_object_unref(info);
    }
    info = UACPI_NULL;
    if (uacpi_eval_simple_package(node, "_BIF", &info) == UACPI_STATUS_OK) {
        if (uacpi_object_get_package(info, &fields) == UACPI_STATUS_OK && fields.count >= 5) {
            out->battery_power_unit = pkg_u32(&fields, 0);
            out->battery_design_capacity = pkg_u32(&fields, 1);
            out->battery_full_capacity = pkg_u32(&fields, 2);
            out->battery_design_mv = pkg_u32(&fields, 4);
        }
        uacpi_object_unref(info);
    }
}

static uacpi_iteration_decision read_battery(void *user, uacpi_namespace_node *node, uacpi_u32 depth)
{
    (void)depth;
    struct native_power *out = user;
    uint32_t sta = 0;
    if (uacpi_eval_sta(node, &sta) == UACPI_STATUS_OK &&
        (sta & ACPI_STA_RESULT_DEVICE_BATTERY_PRESENT) == 0)
        return UACPI_ITERATION_DECISION_CONTINUE;
    uacpi_object *bst = UACPI_NULL;
    if (uacpi_eval_simple_package(node, "_BST", &bst) != UACPI_STATUS_OK)
        return UACPI_ITERATION_DECISION_CONTINUE;
    uacpi_object_array fields;
    if (uacpi_object_get_package(bst, &fields) == UACPI_STATUS_OK && fields.count >= 4) {
        uint32_t state = pkg_u32(&fields, 0);
        if (state != UINT32_MAX) {
            out->battery_flags = state;
            out->battery_present_rate = pkg_u32(&fields, 1);
            out->battery_remaining_capacity = pkg_u32(&fields, 2);
            out->battery_mv = pkg_u32(&fields, 3);
            read_battery_info(node, out);
            uint32_t ref_full = out->battery_full_capacity != UINT32_MAX && out->battery_full_capacity > 0
                ? out->battery_full_capacity
                : (out->battery_design_capacity != UINT32_MAX ? out->battery_design_capacity : 0);
            if (out->battery_remaining_capacity != UINT32_MAX && ref_full > 0) {
                uint64_t rem = out->battery_remaining_capacity;
                out->percent = rem >= ref_full ? 100u : (uint32_t)((rem * 100ULL + ref_full / 2u) / ref_full);
            }
        }
    }
    uacpi_object_unref(bst);
    return out->battery_flags == UINT32_MAX ? UACPI_ITERATION_DECISION_CONTINUE : UACPI_ITERATION_DECISION_BREAK;
}

static uacpi_iteration_decision read_temperature(void *user, uacpi_namespace_node *node, uacpi_u32 depth)
{
    (void)depth;
    struct native_power *out = user;
    uacpi_u64 relative;
    uacpi_status status = uacpi_eval_simple_integer(node, "_RTV", &relative);
    if (status != UACPI_STATUS_NOT_FOUND && (status != UACPI_STATUS_OK || relative))
        return UACPI_ITERATION_DECISION_CONTINUE;
    uacpi_u64 value;
    if (uacpi_eval_simple_integer(node, "_TMP", &value) == UACPI_STATUS_OK && value && value < UINT32_MAX &&
        (out->temperature_dk == UINT32_MAX || value > out->temperature_dk))
        out->temperature_dk = (uint32_t)value;
    return UACPI_ITERATION_DECISION_CONTINUE;
}

void aluminos_uacpi_sample_power(struct native_power *out)
{
    *out = (struct native_power){
        UINT32_MAX, UINT32_MAX, UINT32_MAX, UINT32_MAX, UINT32_MAX, UINT32_MAX,
        UINT32_MAX, UINT32_MAX, UINT32_MAX,
        UINT32_MAX, UINT32_MAX, UINT32_MAX, UINT32_MAX,
        g_ec.attached, g_ec.reads, g_ec.errors,
    };
    uacpi_find_devices("ACPI0003", read_adapter, out);
    uacpi_find_devices("PNP0C0A", read_battery, out);
    uacpi_namespace_for_each_child(uacpi_namespace_root(), read_temperature, UACPI_NULL,
        UACPI_OBJECT_THERMAL_ZONE_BIT, UACPI_MAX_DEPTH_ANY, out);
    struct acpi_fadt *fadt;
    uacpi_event_info info;
    if (uacpi_table_fadt(&fadt) == UACPI_STATUS_OK && !(fadt->flags & (ACPI_HW_REDUCED_ACPI | ACPI_PWR_BUTTON)) &&
        uacpi_fixed_event_info(UACPI_FIXED_EVENT_POWER_BUTTON, &info) == UACPI_STATUS_OK)
        out->fixed_button_latched = !!(info & UACPI_EVENT_INFO_HW_STATUS);
    out->ec_attached = g_ec.attached;
    out->ec_reads = g_ec.reads;
    out->ec_errors = g_ec.errors;
}

/* ThinkPad ACPI DYTC (Dynamic Thermal Control) platform profile interface. */
#define DYTC_CMD_QUERY           0u
#define DYTC_CMD_SET             1u
#define DYTC_CMD_GET             2u
#define DYTC_CMD_FUNC_CAP        3u
#define DYTC_CMD_RESET           0x1ffu

#define DYTC_QUERY_ENABLE_BIT    8u
#define DYTC_QUERY_REV_BIT       28u
#define DYTC_FC_MMC              27u
#define DYTC_FC_PSC              29u
#define DYTC_FC_AMT              31u

#define DYTC_GET_FUNCTION_BIT    8u
#define DYTC_SET_FUNCTION_BIT    12u
#define DYTC_SET_MODE_BIT        16u
#define DYTC_SET_VALID_BIT       20u

#define DYTC_FUNCTION_CQL        1u
#define DYTC_FUNCTION_MMC        11u
#define DYTC_FUNCTION_PSC        13u
#define DYTC_FUNCTION_AMT        15u

#define DYTC_MODE_AMT_ENABLE     0x1u
#define DYTC_MODE_AMT_DISABLE    0xFu

#define DYTC_MODE_MMC_PERFORM    2u
#define DYTC_MODE_MMC_LOWPOWER   3u
#define DYTC_MODE_MMC_BALANCE    0xFu

#define DYTC_MODE_PSC_LOWPOWER   3u
#define DYTC_MODE_PSC_BALANCE    5u
#define DYTC_MODE_PSC_PERFORM    7u

#define DYTC_MODE_PSCV9_LOWPOWER 1u
#define DYTC_MODE_PSCV9_BALANCE  3u
#define DYTC_MODE_PSCV9_PERFORM  4u

#define DYTC_SET_COMMAND(func, mode, on) \
    (DYTC_CMD_SET | ((uint32_t)(func) << DYTC_SET_FUNCTION_BIT) | \
     ((uint32_t)(mode) << DYTC_SET_MODE_BIT) | \
     ((uint32_t)(on) << DYTC_SET_VALID_BIT))

struct dytc_state {
    uacpi_namespace_node *hkey;
    uint32_t version;
    uint32_t caps;
    uint32_t mode_kind; /* 0 = none, 1 = MMC, 2 = PSC */
    uint32_t last_profile;
    uint32_t last_output;
    uint32_t diag_stage;
    volatile uint32_t ready;
};
static struct dytc_state g_dytc;

static uacpi_status dytc_eval(uacpi_namespace_node *node, uint32_t cmd, uint32_t *out)
{
    uacpi_object *arg = uacpi_object_create_integer((uacpi_u64)cmd);
    if (!arg) return UACPI_STATUS_OUT_OF_MEMORY;
    uacpi_object_array args = { .objects = &arg, .count = 1 };
    uacpi_u64 val = 0;
    uacpi_status s = uacpi_eval_integer(node, "DYTC", &args, &val);
    uacpi_object_unref(arg);
    if (s == UACPI_STATUS_OK && out) *out = (uint32_t)val;
    return s;
}

static uacpi_iteration_decision discover_dytc_device(void *user, uacpi_namespace_node *node, uacpi_u32 depth)
{
    (void)user; (void)depth;
    if (g_dytc.hkey) return UACPI_ITERATION_DECISION_BREAK;
    uacpi_namespace_node *dytc_node = UACPI_NULL;
    if (uacpi_namespace_node_find(node, "DYTC", &dytc_node) == UACPI_STATUS_OK) {
        g_dytc.hkey = node;
        return UACPI_ITERATION_DECISION_BREAK;
    }
    return UACPI_ITERATION_DECISION_CONTINUE;
}

static void init_dytc_platform_profile(void)
{
    static const char *const hids[] = { "LEN0268", "LEN0068", "IBM0068" };
    for (unsigned i = 0; i < 3 && !g_dytc.hkey; i++) {
        uacpi_find_devices(hids[i], discover_dytc_device, UACPI_NULL);
    }
    if (!g_dytc.hkey) {
        uacpi_namespace_node *fallback = UACPI_NULL;
        uacpi_namespace_node *dytc_node = UACPI_NULL;
        if (uacpi_namespace_node_find(UACPI_NULL, "\\_SB.PC00.LPCB.EC__.HKEY", &fallback) == UACPI_STATUS_OK &&
            uacpi_namespace_node_find(fallback, "DYTC", &dytc_node) == UACPI_STATUS_OK) {
            g_dytc.hkey = fallback;
        }
    }
    if (!g_dytc.hkey) { g_dytc.diag_stage = 1u; return; }
    uint32_t query = 0;
    uacpi_status qs = dytc_eval(g_dytc.hkey, DYTC_CMD_QUERY, &query);
    if (qs != UACPI_STATUS_OK) { g_dytc.diag_stage = 2u; g_dytc.last_output = (uint32_t)qs; return; }
    if ((query & (1u << DYTC_QUERY_ENABLE_BIT)) == 0u) { g_dytc.diag_stage = 3u; g_dytc.last_output = query; return; }
    uint32_t version = (query >> DYTC_QUERY_REV_BIT) & 0xFu;
    if (version < 5u) { g_dytc.diag_stage = 4u; g_dytc.last_output = query; return; }
    uint32_t caps = 0;
    uacpi_status cs = dytc_eval(g_dytc.hkey, DYTC_CMD_FUNC_CAP, &caps);
    if (cs != UACPI_STATUS_OK) { g_dytc.diag_stage = 5u; g_dytc.last_output = (uint32_t)cs; return; }
    uint32_t mode_kind = 0;
    if (caps & (1u << DYTC_FC_MMC)) mode_kind = 1u;
    else if (caps & (1u << DYTC_FC_PSC)) mode_kind = 2u;
    else { g_dytc.diag_stage = 6u; g_dytc.last_output = caps; return; }
    g_dytc.version = version;
    g_dytc.caps = caps;
    g_dytc.mode_kind = mode_kind;
    g_dytc.last_profile = 1u;
    g_dytc.last_output = caps;
    g_dytc.diag_stage = 0u;
    __atomic_store_n(&g_dytc.ready, 1u, __ATOMIC_RELEASE);
}

static uacpi_status dytc_cql_command(uint32_t cmd, uint32_t *out)
{
    uint32_t cur = 0, dummy = 0;
    uacpi_status s = dytc_eval(g_dytc.hkey, DYTC_CMD_GET, &cur);
    if (s != UACPI_STATUS_OK) return s;
    uint32_t cur_func = (cur >> DYTC_GET_FUNCTION_BIT) & 0xFu;
    if (cur_func == DYTC_FUNCTION_CQL) {
        s = dytc_eval(g_dytc.hkey, DYTC_SET_COMMAND(DYTC_FUNCTION_CQL, DYTC_MODE_MMC_BALANCE, 0u), &dummy);
        if (s != UACPI_STATUS_OK) return s;
    }
    uacpi_status cmd_s = dytc_eval(g_dytc.hkey, cmd, out);
    if (cur_func == DYTC_FUNCTION_CQL) {
        (void)dytc_eval(g_dytc.hkey, DYTC_SET_COMMAND(DYTC_FUNCTION_CQL, DYTC_MODE_MMC_BALANCE, 1u), &dummy);
    }
    return cmd_s;
}

uint64_t aluminos_uacpi_dytc_info(void)
{
    if (!__atomic_load_n(&g_dytc.ready, __ATOMIC_ACQUIRE)) {
        return ((uint64_t)(g_dytc.diag_stage & 0xFu) << 12)
            | ((uint64_t)g_dytc.last_output << 32);
    }
    return 1ULL
        | ((uint64_t)(g_dytc.version & 0xFu) << 4)
        | ((uint64_t)(g_dytc.mode_kind & 0xFu) << 8)
        | ((uint64_t)(g_dytc.last_profile & 0xFu) << 12)
        | ((uint64_t)g_dytc.last_output << 32);
}

uint64_t aluminos_uacpi_set_platform_profile(uint8_t profile)
{
    if (!__atomic_load_n(&g_dytc.ready, __ATOMIC_ACQUIRE) || profile > 2u)
        return 0u;
    uint32_t out = 0, dummy = 0;
    uacpi_status s = UACPI_STATUS_UNIMPLEMENTED;
    if (g_dytc.mode_kind == 1u) {
        if (profile == 1u) {
            s = dytc_cql_command(DYTC_CMD_RESET, &out);
        } else {
            uint32_t mode = profile == 2u ? DYTC_MODE_MMC_PERFORM : DYTC_MODE_MMC_LOWPOWER;
            s = dytc_cql_command(DYTC_SET_COMMAND(DYTC_FUNCTION_MMC, mode, 1u), &out);
        }
    } else if (g_dytc.mode_kind == 2u) {
        uint32_t mode = 0;
        if (g_dytc.version >= 9u) {
            mode = profile == 0u ? DYTC_MODE_PSCV9_LOWPOWER
                 : (profile == 2u ? DYTC_MODE_PSCV9_PERFORM : DYTC_MODE_PSCV9_BALANCE);
        } else {
            mode = profile == 0u ? DYTC_MODE_PSC_LOWPOWER
                 : (profile == 2u ? DYTC_MODE_PSC_PERFORM : DYTC_MODE_PSC_BALANCE);
        }
        s = dytc_eval(g_dytc.hkey, DYTC_SET_COMMAND(DYTC_FUNCTION_PSC, mode, 1u), &out);
        if (s == UACPI_STATUS_OK && (g_dytc.caps & (1u << DYTC_FC_AMT))) {
            uint32_t amt_cmd = profile == 1u
                ? DYTC_SET_COMMAND(DYTC_FUNCTION_AMT, DYTC_MODE_AMT_ENABLE, 1u)
                : DYTC_SET_COMMAND(DYTC_FUNCTION_AMT, DYTC_MODE_AMT_DISABLE, 0u);
            (void)dytc_eval(g_dytc.hkey, amt_cmd, &dummy);
        }
    }
    if (s == UACPI_STATUS_OK) {
        g_dytc.last_profile = profile;
        g_dytc.last_output = out;
    }
    uint64_t code = s == UACPI_STATUS_OK ? 1ULL : 2ULL;
    return code
        | ((uint64_t)(g_dytc.version & 0xFu) << 4)
        | ((uint64_t)(g_dytc.mode_kind & 0xFu) << 8)
        | ((uint64_t)(profile & 0xFu) << 12)
        | ((uint64_t)out << 32);
}

int aluminos_uacpi_start(void)
{
    uacpi_status s = uacpi_initialize(UACPI_FLAG_BAD_CSUM_FATAL |
        UACPI_FLAG_BAD_TBL_SIGNATURE_FATAL | UACPI_FLAG_PROACTIVE_TBL_CSUM);
    if (s != UACPI_STATUS_OK) return s;
    s = uacpi_namespace_load();
    if (s != UACPI_STATUS_OK) return s;
    init_embedded_controller();
    s = uacpi_namespace_initialize();
    if (s == UACPI_STATUS_OK) {
        init_dytc_platform_profile();
    }
    return s;
}

#define CRS_WINDOW_LIMIT 32
#define WINDOW_LIMIT 16
#define ANCESTOR_LIMIT 32
/* Only normalized scalar records cross into Rust. No upstream ABI types. */
struct native_window {
    uint64_t minimum, maximum, translation, length;
    uint8_t kind;
    uint8_t reserved[7];
};
struct native_root {
    uint64_t segment, base_bus, cca;
    uint32_t crs_count, dma_count, dma_present, cca_present;
    struct native_window crs[CRS_WINDOW_LIMIT], dma[WINDOW_LIMIT];
    uint32_t namespace_nodes, dma_definitions, effective_count, namespace_complete;
    struct native_window effective[WINDOW_LIMIT];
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
    if (ctx->dma && (c->direction != UACPI_PRODUCER || !w.length)) {
        ctx->status = UACPI_STATUS_UNIMPLEMENTED; goto stop;
    }
    if (!w.length) return UACPI_ITERATION_DECISION_CONTINUE;
    if (*ctx->count >= (ctx->dma ? WINDOW_LIMIT : CRS_WINDOW_LIMIT)) { ctx->status = UACPI_STATUS_OUT_OF_MEMORY; goto stop; }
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
/* Supported subset: disjoint fixed positive memory windows, additive unsigned
 * offsets, each entire child output covered by one parent input. No split,
 * subtractive, wrapping, resource-source or non-memory translation guesses. */
static uacpi_status dma_bounds(const struct native_window *w)
{
    if (w->kind || !w->length || w->minimum > UINT64_MAX - w->length ||
        w->maximum != w->minimum + w->length - 1 ||
        w->translation > UINT64_MAX - (w->minimum + w->length))
        return UACPI_STATUS_UNIMPLEMENTED;
    return UACPI_STATUS_OK;
}
static uacpi_status compose_dma(struct native_root *r,
                               const struct native_window *next, uint32_t count)
{
    if (!count) return UACPI_STATUS_UNIMPLEMENTED;
    for (uint32_t i = 0; i < count; i++) {
        if (dma_bounds(&next[i])) return UACPI_STATUS_UNIMPLEMENTED;
        for (uint32_t j = 0; j < i; j++) {
            const struct native_window *a=&next[i], *b=&next[j];
            if ((a->minimum <= b->maximum && b->minimum <= a->maximum) ||
                (a->minimum+a->translation <= b->maximum+b->translation &&
                 b->minimum+b->translation <= a->maximum+a->translation))
                return UACPI_STATUS_UNIMPLEMENTED;
        }
    }
    if (!r->dma_definitions) {
        for (uint32_t i=0; i<count; i++) r->effective[i]=next[i];
        r->effective_count=count;
    } else {
        for (uint32_t i=0; i<r->effective_count; i++) {
            struct native_window *w=&r->effective[i];
            uint64_t start=w->minimum+w->translation, end=w->maximum+w->translation;
            const struct native_window *cover=UACPI_NULL;
            for (uint32_t j=0; j<count; j++)
                if (next[j].minimum <= start && end <= next[j].maximum) cover=&next[j];
            if (!cover || cover->translation > UINT64_MAX-w->translation)
                return UACPI_STATUS_UNIMPLEMENTED;
            w->translation+=cover->translation;
            if (dma_bounds(w)) return UACPI_STATUS_UNIMPLEMENTED;
        }
    }
    r->dma_definitions++;
    return UACPI_STATUS_OK;
}
/* Presence is a namespace lookup result, never an AML evaluation status.
 * uACPI node_find does not search ancestors (unlike AML namepath resolution). */
static uacpi_status namespace_dma(struct roots_context *ctx,
                                 uacpi_namespace_node *node, struct native_root *r)
{
    uacpi_namespace_node *chain[ANCESTOR_LIMIT], *object;
    uint32_t count=0;
    for (uacpi_namespace_node *p=node; p; p=uacpi_namespace_node_parent(p)) {
        root_stage(ctx, ROOT_DMA, p);
        if (count==ANCESTOR_LIMIT) return UACPI_STATUS_OUT_OF_MEMORY;
        chain[count++]=p;
    }
    r->namespace_nodes=count;
    /* Highest defining device wins; overridden descendant methods are ignored. */
    for (uint32_t i=count; i>0; i--) {
        uacpi_namespace_node *p=chain[i-1];
        uacpi_bool device;
        root_stage(ctx, ROOT_CCA, p);
        uacpi_status s=uacpi_namespace_node_is(p,UACPI_OBJECT_DEVICE,&device);
        if (s) return s;
        if (!device) continue;
        s=uacpi_namespace_node_find(p,"_CCA",&object);
        if (s==UACPI_STATUS_NOT_FOUND) continue;
        if (s) return s;
        s=uacpi_eval_simple_integer(p,"_CCA",&r->cca);
        if (s) return s;
        if (r->cca>1) return UACPI_STATUS_INVALID_ARGUMENT;
        r->cca_present=1;
        break;
    }
    for (uint32_t i=0; i<count; i++) {
        uacpi_namespace_node *p=chain[i];
        uacpi_bool device;
        root_stage(ctx, ROOT_DMA, p);
        uacpi_status s=uacpi_namespace_node_is(p,UACPI_OBJECT_DEVICE,&device);
        if (s) return s;
        if (!device) continue;
        s=uacpi_namespace_node_find(p,"_DMA",&object);
        if (s==UACPI_STATUS_NOT_FOUND) continue;
        if (s) return s;
        /* _DMA is valid only on a bus with its own _CRS definition. */
        s=uacpi_namespace_node_find(p,"_CRS",&object);
        if (s) return s;
        struct native_window windows[WINDOW_LIMIT]={0};
        uint32_t n=0;
        s=resources(p,"_DMA",windows,&n);
        if (s) return s;
        if (i==0) {
            r->dma_present=1; r->dma_count=n;
            for (uint32_t j=0; j<n; j++) r->dma[j]=windows[j];
        }
        s=compose_dma(r,windows,n);
        if (s) return s;
    }
    r->namespace_complete=1;
    return UACPI_STATUS_OK;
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
    CHECK(namespace_dma(ctx, node, r));
    ctx->count++;
    return UACPI_ITERATION_DECISION_NEXT_PEER;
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
_Static_assert(sizeof(struct native_root) == 2616, "native root ABI");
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
    struct native_window windows[CRS_WINDOW_LIMIT] = {0};
    uint32_t count=0;
    struct resource_context ctx = {windows, &count, UACPI_STATUS_OK, 0};
    resource(&ctx, r);
    int result = !(ctx.status == UACPI_STATUS_OK && count == 1 &&
        windows[0].minimum == 0x1000 && windows[0].maximum == 0x1fff &&
        windows[0].translation == 0x10000 && windows[0].length == 0x1000);
    for (unsigned i = 1; i < CRS_WINDOW_LIMIT; ++i) {
        r->address64.minimum += 0x1000;
        r->address64.maximum += 0x1000;
        resource(&ctx, r);
        result |= count != i + 1 || windows[i].minimum != r->address64.minimum;
    }
    resource(&ctx,r);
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
