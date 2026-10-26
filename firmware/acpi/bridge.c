/* Glue ABI is intentionally small; all uACPI structures stay on the C side. */
#include <uacpi/uacpi.h>
#include <uacpi/tables.h>
#include <uacpi/acpi.h>
#include <uacpi/internal/context.h>
#include <stddef.h>

/* Keep Rust byte offsets tied to the pinned upstream layouts. */
_Static_assert(offsetof(struct acpi_spcr, interface_type) == 36, "SPCR type offset");
_Static_assert(offsetof(struct acpi_spcr, base_address) == 40, "SPCR GAS offset");
_Static_assert(offsetof(struct acpi_fadt, arm_boot_arch) == 129, "FADT ARM flags offset");
_Static_assert(sizeof(struct acpi_sdt_hdr) == 36, "SDT header size");

/* Rust performs checked arithmetic and owned callback-context validation. */
extern uacpi_phys_addr aluminos_acpi_rsdp(void);
extern void *aluminos_acpi_map(uacpi_phys_addr address, uacpi_size length);

uacpi_status uacpi_kernel_get_rsdp(uacpi_phys_addr *out)
{
    *out = aluminos_acpi_rsdp();
    return UACPI_STATUS_OK;
}
void *uacpi_kernel_map(uacpi_phys_addr address, uacpi_size length)
{
    return aluminos_acpi_map(address, length);
}
void uacpi_kernel_unmap(void *address, uacpi_size length)
{
    /* Borrowed permanent HHDM mappings: no page mappings were created here. */
    (void)address;
    (void)length;
}
void uacpi_kernel_log(uacpi_log_level level, const uacpi_char *message)
{
    /* No console until SPCR discovery. Status failures are returned to Rust. */
    (void)level;
    (void)message;
}
int aluminos_uacpi_init(void *storage, uacpi_size size)
{
    /* Pinned private context: barebones has no initialize(flags) entry point. */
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
