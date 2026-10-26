/* Glue ABI is intentionally small; all uACPI structures stay on the C side. */
#include <uacpi/uacpi.h>
#include <uacpi/tables.h>
#include <uacpi/acpi.h>
#include <uacpi/internal/context.h>
#include <stddef.h>
#include <stdatomic.h>

/* Keep Rust byte offsets tied to the pinned upstream layouts. */
_Static_assert(offsetof(struct acpi_spcr, interface_type) == 36, "SPCR type offset");
_Static_assert(offsetof(struct acpi_spcr, base_address) == 40, "SPCR GAS offset");
_Static_assert(offsetof(struct acpi_fadt, arm_boot_arch) == 129, "FADT ARM flags offset");
_Static_assert(sizeof(struct acpi_sdt_hdr) == 36, "SDT header size");

/* Rust performs checked arithmetic and owned callback-context validation. */
extern uacpi_phys_addr aluminos_acpi_rsdp(void);
extern void *aluminos_acpi_map(uacpi_phys_addr address, uacpi_size length);
extern void aluminos_acpi_unmap(void *, uacpi_size);

uacpi_status uacpi_kernel_get_rsdp(uacpi_phys_addr *out)
{
    uacpi_phys_addr address = aluminos_acpi_rsdp();
    if (!address) return UACPI_STATUS_NO_HANDLER;
    *out = address;
    return UACPI_STATUS_OK;
}
void *uacpi_kernel_map(uacpi_phys_addr address, uacpi_size length)
{
    return aluminos_acpi_map(address, length);
}
void uacpi_kernel_unmap(void *address, uacpi_size length)
{
    aluminos_acpi_unmap(address, length);
}
/* Retain first warnings/errors: namespace_load can return OK after an AML
 * table failed to load. No allocations, console dependency, or foreign calls
 * while holding this lock. Assembly ISR never enters firmware callbacks. */
static atomic_flag log_lock = ATOMIC_FLAG_INIT;
static unsigned char log_bytes[4096];
static size_t log_used;
static void lock_log(void)
{
    while (atomic_flag_test_and_set_explicit(&log_lock, memory_order_acquire)) {}
}
static void unlock_log(void)
{
    atomic_flag_clear_explicit(&log_lock, memory_order_release);
}
void uacpi_kernel_log(uacpi_log_level level, const uacpi_char *message)
{
    if (level > UACPI_LOG_WARN || !message) return;
    lock_log();
    while (log_used < sizeof(log_bytes) && *message)
        log_bytes[log_used++] = (unsigned char)*message++;
    if (log_used < sizeof(log_bytes) &&
        (!log_used || log_bytes[log_used - 1] != '\n'))
        log_bytes[log_used++] = '\n';
    unlock_log();
}
size_t aluminos_uacpi_log_copy(unsigned char *out, size_t capacity)
{
    lock_log();
    size_t count = log_used < capacity ? log_used : capacity;
    for (size_t i = 0; i < count; i++) out[i] = log_bytes[i];
    unlock_log();
    return count;
}
int aluminos_uacpi_init(void *storage, uacpi_size size)
{
    /* Early access only; full initialization is a separate explicit transition. */
    g_uacpi_rt_ctx.flags = UACPI_FLAG_BAD_CSUM_FATAL |
        UACPI_FLAG_BAD_TBL_SIGNATURE_FATAL | UACPI_FLAG_PROACTIVE_TBL_CSUM;
    return uacpi_setup_early_table_access(storage, size);
}
int aluminos_uacpi_find(const char *signature, const void **bytes, uacpi_size *len)
{
    uacpi_table table;
    uacpi_status status = uacpi_table_find_by_signature(signature, &table);
    if (status != UACPI_STATUS_OK)
        return status;
    *bytes = table.ptr;
    *len = table.hdr->length;
    /* Keep this reference forever: Rust hands immutable slices to the board. */
    return UACPI_STATUS_OK;
}

struct shared_check { uacpi_u64 start, end; uacpi_status status; };
static uacpi_iteration_decision check_shared_overlap(void *user, uacpi_table_info *info)
{
    struct shared_check *ctx = user;
    if (info->origin != UACPI_TABLE_ORIGIN_FIRMWARE_PHYSICAL &&
        info->origin != UACPI_TABLE_ORIGIN_HOST_PHYSICAL) {
        ctx->status = UACPI_STATUS_UNIMPLEMENTED;
        return UACPI_ITERATION_DECISION_BREAK;
    }
    uacpi_u64 end = info->phys_addr + info->size;
    if (!info->size || end < info->phys_addr) {
        ctx->status = UACPI_STATUS_INVALID_TABLE_LENGTH;
        return UACPI_ITERATION_DECISION_BREAK;
    }
    if (ctx->start < end && info->phys_addr < ctx->end) {
        ctx->status = UACPI_STATUS_DENIED;
        return UACPI_ITERATION_DECISION_BREAK;
    }
    return UACPI_ITERATION_DECISION_CONTINUE;
}
int aluminos_uacpi_shared_disjoint(uacpi_u64 physical, uacpi_u64 bytes)
{
    if (!bytes || physical + bytes < physical) return UACPI_STATUS_INVALID_ARGUMENT;
    struct shared_check ctx = {physical, physical + bytes, UACPI_STATUS_OK};
    uacpi_status status = uacpi_for_each_table(check_shared_overlap, &ctx);
    return status == UACPI_STATUS_OK ? ctx.status : status;
}
