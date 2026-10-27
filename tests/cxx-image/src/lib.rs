#![allow(dead_code)]
#[path = "../../../kernel/src/boot_memory.rs"]
mod boot_memory;
#[path = "../../../arch/x86_64/personality_tls.rs"]
mod personality_tls;
#[path = "../../../arch/x86_64/cxx_image.rs"]
mod cxx_image;

#[cfg(test)]
mod tests {
    use super::*;
    use cxx_image::{prepare, Symbols};
    fn source() -> (Vec<u8>, boot_memory::Image, Symbols) {
        let file = std::fs::read(std::env::var("CXX_IMAGE_ELF").unwrap()).unwrap();
        let names = std::env::var("CXX_IMAGE_SYMBOLS").ok().map(|p| std::fs::read_to_string(p).unwrap()).unwrap_or_else(|| include_str!("../../cxx-layout/evidence/native-final/symbols.txt").to_owned());
        let sym = |name: &str| names.lines().find_map(|l| {
            let p: Vec<_> = l.split_whitespace().collect();
            (p.len() == 3 && p[2] == name).then(|| u64::from_str_radix(p[0],16).unwrap())
        }).unwrap();
        let sections = ["__image_start", "__text_start", "__rodata_start", "__data_start", "__image_end"].map(sym);
        let symbols = Symbols { sections, tls: ["__tls_start", "__tls_file_end", "__tls_end", "__tls_alignment"].map(sym), rela: [sym("__rela_start"), sym("__rela_end")], callbacks: [[sym("__preinit_array_start"),sym("__preinit_array_end")],[sym("__init_array_start"),sym("__init_array_end")],[sym("__fini_array_start"),sym("__fini_array_end")]] };
        // Numeric parser fixture only, never supplied to resolve_once or claimed as RAM authority.
        (file, boot_memory::Image {physical: 0x200000, virtual_start: sections[0], virtual_end: sections[4]}, symbols)
    }
    #[test]
    #[ignore = "requires the retained full browser ELF and its matching symbols"]
    fn actual_browser_callback_capacity() {
        let (b,i,s) = source();
        assert_eq!((s.callbacks[1][1]-s.callbacks[1][0])/8, 2024);
        assert!(prepare(&b,i,s).is_ok());
        let mut overflow=s;
        overflow.callbacks[1][1]=overflow.callbacks[1][0]+8*(cxx_image::MAX_CALLBACKS as u64+1);
        assert!(matches!(prepare(&b,i,overflow),Err(cxx_image::Error::Callbacks)));
    }
    fn put(b: &mut [u8], at: usize, v: u64) { b[at..at+8].copy_from_slice(&v.to_le_bytes()); }
    fn u64_at(b: &[u8], at: usize) -> u64 { u64::from_le_bytes(b[at..at+8].try_into().unwrap()) }
    fn rela_offset(b: &[u8], s: Symbols) -> usize {
        let ro = 64+2*56;
        (u64_at(b,ro+8) + s.rela[0] - u64_at(b,ro+16)) as usize
    }
    #[test] fn actual_final_tls_and_ifunc() {
        let (b,i,s) = source(); let m = prepare(&b,i,s).unwrap();
        assert_eq!(m.tls.file_offset, u64_at(&b,64+4*56+8));
        assert_ne!(m.tls.file_offset,0);
        assert_eq!(m.tls.file_size,0); assert_eq!(m.tls.memory_size,572); assert_eq!(m.tls.alignment,8);
        assert!(m.initialized().is_empty()); assert_eq!(m.relocation_count(),1);
        let at = rela_offset(&b,s);
        assert_eq!(u64_at(&b,at+8),37);
        assert!(m.validate_loaded_relocations(&b[at..at+24]).is_ok());
        assert!(m.validate_loaded_relocations(&[0;24]).is_err());
    }
    #[test] fn owned_template_survives_file_drop_and_is_bounded() {
        let (mut b,i,mut s)=source();
        // Mutate numeric file metadata to exercise initialized TLS handling;
        // this is deliberately never an execution/ownership fixture.
        let data=64+3*56; let tls=64+4*56;
        let old=u64_at(&b,data+32); put(&mut b,data+32,old+8);
        put(&mut b,tls+32,8); s.tls[1]+=8;
        let off=u64_at(&b,tls+8) as usize;
        b[off..off+8].copy_from_slice(b"template");
        let prepared=prepare(&b,i,s).unwrap(); drop(b);
        assert_eq!(prepared.initialized(),b"template");
        assert_eq!(prepared.tls.file_offset,off as u64);
        let (mut b,i,mut s)=source();
        let n=cxx_image::MAX_TLS_TEMPLATE as u64+8;
        let old=u64_at(&b,data+32); put(&mut b,data+32,old+n);
        put(&mut b,tls+32,n); put(&mut b,tls+40,n);
        s.tls[1]=s.tls[0]+n; s.tls[2]=s.tls[1];
        assert!(prepare(&b,i,s).is_err());
    }
    #[test] fn callbacks_require_ro_aligned_bounded_arrays_and_rx_entries() {
        let (b,i,s)=source();
        for array in [[s.sections[1],s.sections[1]+8],[s.callbacks[1][0]+1,s.callbacks[1][1]],[s.callbacks[1][0],s.callbacks[1][0]+8*(cxx_image::MAX_CALLBACKS as u64+1)],[s.callbacks[1][1],s.callbacks[1][0]]] {
            let mut bad=s; bad.callbacks[1]=array; assert!(prepare(&b,i,bad).is_err());
        }
        let ro=64+2*56;
        let at=(u64_at(&b,ro+8)+s.callbacks[1][0]-u64_at(&b,ro+16)) as usize;
        for address in [0,s.sections[3],s.sections[2]] {
            let mut bad=b.clone(); put(&mut bad,at,address); assert!(prepare(&bad,i,s).is_err());
        }
    }
    #[test] fn reject_headers_and_truncation() {
        let (b,i,s) = source();
        for end in [0,4,63,64,343,b.len()-1] { assert!(prepare(&b[..end],i,s).is_err(),"{end}"); }
        for (at, val) in [(4,1),(5,2),(16,3),(18,183),(54,55),(56,0),(58,63)] {
            let mut bad=b.clone(); bad[at]=val; assert!(prepare(&bad,i,s).is_err(),"{at}");
        }
        let mut bad=b.clone(); put(&mut bad,32,u64::MAX); assert!(prepare(&bad,i,s).is_err());
        let mut bad=b.clone(); bad[64+4*56..64+4*56+4].copy_from_slice(&1u32.to_le_bytes()); assert!(prepare(&bad,i,s).is_err());
    }
    #[test] fn reject_tls_disagreement_and_bad_ranges() {
        let (b,i,s)=source();
        for at in [64+4*56+8,64+4*56+16,64+4*56+32,64+4*56+40,64+4*56+48] {
            let mut bad=b.clone(); let v=u64_at(&bad,at); put(&mut bad,at,v+1); assert!(prepare(&bad,i,s).is_err(),"{at}");
        }
        let mut wrong=s; wrong.sections[2]+=4096; assert!(prepare(&b,i,wrong).is_err());
        let mut wrong=s; wrong.tls[2]+=8; assert!(prepare(&b,i,wrong).is_err());
    }
    #[test] fn reject_all_bad_relocations_without_execution() {
        let (b,i,s)=source(); let at=rela_offset(&b,s);
        for (field,value) in [(8,1),(8,(1u64<<32)|37),(0,s.sections[1]),(0,s.sections[3]+1),(16,s.sections[3]),(0,s.sections[4]-4)] {
            let mut bad=b.clone(); put(&mut bad,at+field,value); assert!(prepare(&bad,i,s).is_err(),"{field} {value:x}");
        }
        let m=prepare(&b,i,s).unwrap(); assert!(m.validate_loaded_relocations(&[]).is_err());
    }
    #[test] fn duplicate_and_capacity_are_rejected() {
        let (b,i,s)=source(); let at=rela_offset(&b,s);
        let shoff=u64_at(&b,40) as usize;
        let count=u16::from_le_bytes(b[60..62].try_into().unwrap()) as usize;
        let sh=(0..count).map(|n|shoff+n*64).find(|&h|u64_at(&b,h+16)==s.rela[0]).unwrap();
        let mut bad=b.clone(); let record=bad[at..at+24].to_vec(); bad[at+24..at+48].copy_from_slice(&record);
        let mut sym=s; sym.rela[1]+=24; put(&mut bad,sh+32,48);
        assert!(prepare(&bad,i,sym).is_err());
        sym.rela[1]=sym.rela[0]+24*(cxx_image::MAX_RELOCATIONS as u64+1);
        put(&mut bad,sh+32,sym.rela[1]-sym.rela[0]); assert!(prepare(&bad,i,sym).is_err());
    }
}
