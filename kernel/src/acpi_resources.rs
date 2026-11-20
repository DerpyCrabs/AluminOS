//! Numeric fixed-register requests from validated FADT, never resource authority.
//! Layout and extended-before-legacy selection follow pinned uACPI tables.c
//! fadt_registers/convert_registers_to_gas and acpi.h struct acpi_fadt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Space { Memory, Port }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Resource { pub start: u64, pub bytes: u64, pub space: Space }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error { Table, Unsupported, Range }
fn resource(start:u64, bytes:u64, space:Space)->Result<Resource,Error> {
    let end=start.checked_add(bytes).ok_or(Error::Range)?;
    if start==0 || bytes==0 || (space==Space::Port && end>65536) {return Err(Error::Range);}
    Ok(Resource {start,bytes,space})
}
/// Sole-bootstrap namespace initialization needs the eight fixed PM/GPE blocks
/// and SMI command byte. Reset/sleep/AML operation regions are not authorized by
/// this function. Hardware-reduced platforms have no legacy fixed blocks.
/// Caller authenticates page backing and excludes RAM and existing device owners
/// before mapping; these descriptors alone permit no I/O or memory access.
pub fn fixed_resources(bytes:&[u8])->Result<[Option<Resource>;9],Error> {
    aluminos_acpi::parse_psci(bytes).map_err(|_|Error::Table)?;
    let length=u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
    let b=bytes.get(..length).ok_or(Error::Table)?;
    let mut out=[None;9]; let mut used=0;
    let flags=u32::from_le_bytes(b[112..116].try_into().unwrap());
    if flags&(1<<20)!=0 {return Ok(out);}
    let smi=u32::from_le_bytes(b[48..52].try_into().unwrap()) as u64;
    if smi!=0 {out[used]=Some(resource(smi,1,Space::Port)?);used+=1;}
    for (legacy,extended,len_offset) in [(56,148,88),(60,160,88),(64,172,89),
        (68,184,89),(72,196,90),(76,208,91),(80,220,92),(84,232,93)] {
        let gas=b.get(extended..extended+12);
        let address=gas.map(|g|u64::from_le_bytes(g[4..12].try_into().unwrap())).unwrap_or(0);
        let value=if address!=0 {
            let g=gas.unwrap();
            // Restrict to whole-byte, unshifted fixed registers; never grant an
            // undersized extent for an explicit wider access granule.
            if g[1]%8!=0 || g[2]!=0 || g[3]>4 {return Err(Error::Unsupported);}
            let space=match g[0] {0=>Space::Memory,1=>Space::Port,_=>return Err(Error::Unsupported)};
            let granule=if g[3]==0 {1} else {1u64<<(g[3]-1)};
            // GPE blocks are byte arrays. A 32-byte block already
            // exceeds what the 8-bit GAS bit-width field can express.
            let width = if matches!(legacy, 80 | 84) {
                u64::from(b[len_offset])
            } else {
                u64::from(g[1]) / 8
            };
            if width == 0 { return Err(Error::Unsupported); }
            let extent=width.max(granule);
            Some(resource(address,extent,space)?)
        } else {
            let address=u32::from_le_bytes(b[legacy..legacy+4].try_into().unwrap()) as u64;
            if address==0 {None} else {Some(resource(address,u64::from(b[len_offset]),Space::Port)?)}
        };
        if let Some(value)=value {out[used]=Some(value);used+=1;}
    }
    Ok(out)
}
