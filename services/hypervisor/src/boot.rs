//! Direct 64-bit Linux boot into contiguous RAM below 4 GiB.
use crate::guest_memory::{GuestMemory, MemoryError};
use crate::linux_boot::{self, BootError, BzImageInfo, E820Entry};

pub const CMDLINE: &str = "console=ttyS0,115200n8 earlycon=uart,io,0x3f8,115200n8 nokaslr";
pub const ZERO_PAGE: u64 = 0x7000;
pub const COMMAND_LINE: u64 = 0x20000;
pub const PML4: u64 = 0x10000;
pub const GDT: u64 = 0x6000;
const LOW_END: u64 = 0x9fc00;
const ONE_MIB: u64 = 1 << 20;
// Firmware tables live in the E820 reserved BIOS window.
const RSDP: u64 = 0xf0000;
const RSDT: u64 = RSDP + 64;
const FADT: u64 = RSDP + 128;
const FACS: u64 = RSDP + 256;
const DSDT: u64 = RSDP + 320;

fn checksum(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0u8, |sum, &b| sum.wrapping_sub(b))
}

fn finish_table(table: &mut [u8], signature: &[u8; 4]) {
    let len = table.len() as u32;
    table[..4].copy_from_slice(signature);
    table[4..8].copy_from_slice(&len.to_le_bytes());
    table[8] = 1;
    table[10..16].copy_from_slice(b"ALUMIN");
    table[16..24].copy_from_slice(b"LINUXVM ");
    table[9] = checksum(table);
}

fn write_power_tables<M: GuestMemory + ?Sized>(ram: &mut M) -> Result<(), MemoryError> {
    let mut rsdp = [0; 20];
    rsdp[..8].copy_from_slice(b"RSD PTR ");
    rsdp[9..15].copy_from_slice(b"ALUMIN");
    rsdp[16..20].copy_from_slice(&(RSDT as u32).to_le_bytes());
    rsdp[8] = checksum(&rsdp);

    let mut rsdt = [0; 40];
    rsdt[36..].copy_from_slice(&(FADT as u32).to_le_bytes());
    finish_table(&mut rsdt, b"RSDT");

    let mut fadt = [0; 116];
    fadt[36..40].copy_from_slice(&(FACS as u32).to_le_bytes());
    fadt[40..44].copy_from_slice(&(DSDT as u32).to_le_bytes());
    fadt[46] = 9; // SCI
    fadt[56..60].copy_from_slice(&0x600u32.to_le_bytes()); // PM1a event
    fadt[64..68].copy_from_slice(&0x604u32.to_le_bytes()); // PM1a control
    fadt[76..80].copy_from_slice(&0x608u32.to_le_bytes()); // PM timer
    fadt[88] = 4;
    fadt[89] = 2;
    fadt[91] = 4;
    finish_table(&mut fadt, b"FACP");

    let mut facs = [0; 64];
    facs[..4].copy_from_slice(b"FACS");
    facs[4..8].copy_from_slice(&64u32.to_le_bytes());

    let mut dsdt = [0; 46];
    // AML: Name (_S5_, Package (2) { Zero, Zero })
    dsdt[36..].copy_from_slice(&[0x08, b'_', b'S', b'5', b'_', 0x12, 4, 2, 0, 0]);
    finish_table(&mut dsdt, b"DSDT");

    ram.write(RSDP, &rsdp)?;
    ram.write(RSDT, &rsdt)?;
    ram.write(FADT, &fadt)?;
    ram.write(FACS, &facs)?;
    ram.write(DSDT, &dsdt)
}

#[derive(Debug, PartialEq, Eq)]
pub enum LoadError {
    Header(BootError),
    Layout,
    CommandLine,
    Memory(MemoryError),
}
impl From<MemoryError> for LoadError {
    fn from(e: MemoryError) -> Self {
        Self::Memory(e)
    }
}
pub fn parse_bzimage_header(image: &[u8]) -> Result<BzImageInfo, BootError> {
    let info = linux_boot::parse_bzimage_header(image)?;
    if info.protocol < 0x20d || !info.supports_64bit_entry {
        return Err(BootError::Protocol);
    }
    if image[0x211] & 1 == 0
        || image[0x200] != 0xeb
        || 0x202 + usize::from(image[0x201]) < 0x268
        || image.len() - info.payload_offset <= 0x200
    {
        return Err(BootError::Payload);
    }
    Ok(info)
}

#[derive(Debug)]
pub struct EntryState {
    pub rip: u64,
    pub rsi: u64,
    pub rsp: u64,
    pub rflags: u64,
    pub cr0: u64,
    pub cr3: u64,
    pub cr4: u64,
    pub efer: u64,
    pub gdtr_base: u64,
    pub gdtr_limit: u16,
    pub cs: u16,
    pub ds: u16,
    pub es: u16,
    pub ss: u16,
}
/// Load into fresh, zeroed RAM. initrd is (guest physical address, contents).
/// Discard the candidate RAM if its backing store fails during a write.
pub fn load_linux<M: GuestMemory + ?Sized>(
    ram: &mut M,
    ram_size: u64,
    image: &[u8],
    load_addr: u32,
    cmdline: &str,
    initrd: Option<(u32, &[u8])>,
) -> Result<EntryState, LoadError> {
    let info = parse_bzimage_header(image).map_err(LoadError::Header)?;
    let field = |at: usize| u32::from_le_bytes(image[at..at + 4].try_into().unwrap());
    let payload = &image[info.payload_offset..];
    let base = u64::from(load_addr);
    let init = u64::from(info.init_size.unwrap_or(0));
    let end = base + init;
    if ram_size > 1 << 32
        || base < ONE_MIB
        || end > ram_size
        || init < payload.len() as u64
        || (info.relocatable_kernel
            && (!info.kernel_alignment.is_power_of_two() || load_addr % info.kernel_alignment != 0))
        || (!info.relocatable_kernel && load_addr != field(0x214))
    {
        return Err(LoadError::Layout);
    }
    if cmdline.as_bytes().contains(&0)
        || cmdline.len() > field(0x238) as usize
        || cmdline.len() as u64 >= LOW_END - COMMAND_LINE
    {
        return Err(LoadError::CommandLine);
    }
    let (rd_addr, rd) = initrd.unwrap_or((0, &[]));
    let start = u64::from(rd_addr);
    let rd_len = u32::try_from(rd.len()).map_err(|_| LoadError::Layout)?;
    if !rd.is_empty()
        && (start < ONE_MIB
            || start + u64::from(rd_len) > ram_size.min(u64::from(field(0x22c)) + 1)
            || (start < end && start + u64::from(rd_len) > base))
    {
        return Err(LoadError::Layout);
    }
    ram.check(0, LOW_END, true)?;
    ram.check(base, init, true)?;
    if !rd.is_empty() {
        ram.check(start, u64::from(rd_len), true)?;
    }
    let map = [
        E820Entry {
            address: 0,
            size: LOW_END,
            kind: 1,
        },
        E820Entry {
            address: LOW_END,
            size: ONE_MIB - LOW_END,
            kind: 2,
        },
        E820Entry {
            address: ONE_MIB,
            size: ram_size - ONE_MIB,
            kind: 1,
        },
    ];
    let mut params =
        linux_boot::build_boot_params(&info, COMMAND_LINE as u32, rd_addr, rd_len, &map)
            .map_err(LoadError::Header)?;
    params[0x214..0x218].copy_from_slice(&load_addr.to_le_bytes());
    params[0x70..0x78].copy_from_slice(&RSDP.to_le_bytes());
    write_power_tables(ram)?;
    ram.write(ZERO_PAGE, &params)?;
    ram.write(COMMAND_LINE, cmdline.as_bytes())?;
    ram.write(COMMAND_LINE + cmdline.len() as u64, &[0])?;
    let mut page = [0; 4096];
    page[..8].copy_from_slice(&(PML4 + 0x1000 | 3).to_le_bytes());
    ram.write(PML4, &page)?;
    page.fill(0);
    let dirs = ram_size.div_ceil(1 << 30);
    for i in 0..dirs {
        page[i as usize * 8..i as usize * 8 + 8]
            .copy_from_slice(&(PML4 + 0x2000 + i * 4096 | 3).to_le_bytes());
    }
    ram.write(PML4 + 0x1000, &page)?;
    for i in 0..dirs {
        for (j, slot) in page.chunks_exact_mut(8).enumerate() {
            let address = (i * 512 + j as u64) << 21;
            slot.copy_from_slice(
                &(if address < ram_size {
                    address | 0x83
                } else {
                    0
                })
                .to_le_bytes(),
            );
        }
        ram.write(PML4 + 0x2000 + i * 4096, &page)?;
    }
    for (i, d) in [0u64, 0, 0x00af9b000000ffff, 0x00cf93000000ffff]
        .iter()
        .enumerate()
    {
        ram.write(GDT + i as u64 * 8, &d.to_le_bytes())?;
    }
    ram.write(base, payload)?;
    if !rd.is_empty() {
        ram.write(start, rd)?;
    }
    Ok(EntryState {
        rip: base + 0x200,
        rsi: ZERO_PAGE,
        rsp: 0x9000,
        rflags: 2,
        cr0: 0x80000033,
        cr3: PML4,
        cr4: 0x20,
        efer: 0x500,
        gdtr_base: GDT,
        gdtr_limit: 31,
        cs: 0x10,
        ds: 0x18,
        es: 0x18,
        ss: 0x18,
    })
}
