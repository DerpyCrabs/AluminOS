#include <uacpi/kernel_api.h>
#include <uacpi/internal/io.h>
#define CHECK(x) do { if (!(x)) return __LINE__; } while (0)
static unsigned calls;
static uacpi_handle item;
static void work(void *ctx) {
    if (ctx == &calls) calls++;
    /* The wrapper must permit self-free after dequeue. */
    uacpi_kernel_free_work_item(item);
}
static uint32_t irq(void *ctx) { return ctx == &calls ? UACPI_INTERRUPT_HANDLED : UACPI_INTERRUPT_NOT_HANDLED; }
int aluminos_callback_fixture(void) {
    uacpi_u64 protected_word = 17, result = 42;
    CHECK(uacpi_system_memory_write(&protected_word, 0, 8, 0) == UACPI_STATUS_DENIED);
    CHECK(protected_word == 17);
    CHECK(uacpi_system_memory_read(&protected_word, 0, 8, &result) == UACPI_STATUS_DENIED);
    CHECK(result == 42);
    void *p = uacpi_kernel_alloc(37);
    CHECK(p && !((uacpi_uintptr)p & 15));
    uacpi_kernel_free(p, 37);
    uacpi_kernel_free(UACPI_NULL, 0);
    uacpi_handle device = UACPI_NULL;
    uacpi_pci_address a = {.segment=1,.bus=17,.device=31,.function=7};
    CHECK(uacpi_kernel_pci_device_open(a,&device) == UACPI_STATUS_OK);
    uint32_t value = 0;
    CHECK(uacpi_kernel_pci_read32(device,4,&value) == UACPI_STATUS_OK && value == 0x89abcdef);
    CHECK(uacpi_kernel_pci_read32(device,4096,&value) == UACPI_STATUS_INVALID_ARGUMENT);
    CHECK(uacpi_kernel_pci_write32(device,4,0) == UACPI_STATUS_DENIED);
    uacpi_kernel_pci_device_close(device);
    a.bus=0; device=(void*)42;
    CHECK(uacpi_kernel_pci_device_open(a,&device) == UACPI_STATUS_DENIED && device == (void*)42);
    CHECK(uacpi_kernel_io_map(0,4,&device) == UACPI_STATUS_UNIMPLEMENTED);
    CHECK(uacpi_kernel_get_nanoseconds_since_boot() == 123456789);
    uacpi_kernel_stall(7); uacpi_kernel_sleep(13);
    CHECK(uacpi_kernel_get_thread_id() != UACPI_THREAD_ID_NONE);
    uacpi_kernel_restore_interrupts(uacpi_kernel_disable_interrupts());
    void *sem = uacpi_kernel_create_semaphore(0);
    CHECK(sem && uacpi_kernel_wait_for_semaphore(sem,0) == UACPI_STATUS_TIMEOUT);
    uacpi_kernel_signal_semaphore(sem); uacpi_kernel_free_semaphore(sem);
    void *lock = uacpi_kernel_create_spinlock(); CHECK(lock);
    uacpi_kernel_unlock_spinlock(lock,uacpi_kernel_lock_spinlock(lock));
    uacpi_kernel_free_spinlock(lock);
    void *registration = (void*)42;
    CHECK(uacpi_kernel_install_interrupt_handler(8,irq,&calls,&registration) == UACPI_STATUS_UNIMPLEMENTED && registration == (void*)42);
    CHECK(uacpi_kernel_install_interrupt_handler(9,irq,&calls,&registration) == UACPI_STATUS_OK);
    CHECK(uacpi_kernel_uninstall_interrupt_handler(irq,registration) == UACPI_STATUS_OK);
    item=uacpi_kernel_create_work_item(); CHECK(item);
    uacpi_kernel_schedule_work(UACPI_WORK_GPE_EXECUTION,item,work,&calls);
    CHECK(calls == 0);
    CHECK(uacpi_kernel_wait_for_work_completion() == UACPI_STATUS_OK && calls == 1);
    CHECK(uacpi_kernel_handle_firmware_request(UACPI_NULL) == UACPI_STATUS_UNIMPLEMENTED);
    return 0;
}
int aluminos_missing_host_fixture(void) {
    void *out=(void*)42;
    uint32_t value=0x12345678;
    uacpi_pci_address a={0};
    CHECK(uacpi_kernel_pci_device_open(a,&out) == UACPI_STATUS_NO_HANDLER && out == (void*)42);
    CHECK(uacpi_kernel_pci_read32((void*)1,0,&value) == UACPI_STATUS_NO_HANDLER && value == 0x12345678);
    CHECK(uacpi_kernel_install_interrupt_handler(9,irq,&calls,&out) == UACPI_STATUS_NO_HANDLER && out == (void*)42);
    CHECK(uacpi_kernel_wait_for_work_completion() == UACPI_STATUS_NO_HANDLER);
    CHECK(!uacpi_kernel_alloc(32));
    CHECK(!uacpi_kernel_create_semaphore(1));
    CHECK(!uacpi_kernel_create_spinlock());
    CHECK(!uacpi_kernel_create_work_item());
    CHECK(uacpi_kernel_map(0x1234,4) == UACPI_MAP_FAILED);
    return 0;
}

void aluminos_log_fixture(void)
{
    uacpi_kernel_log(UACPI_LOG_ERROR, "fixture error");
    uacpi_kernel_log(UACPI_LOG_WARN, "fixture warning");
    uacpi_kernel_log(UACPI_LOG_INFO, "fixture info");
}
