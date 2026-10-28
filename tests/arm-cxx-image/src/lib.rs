#![allow(dead_code)]
#[cfg(test)]
#[path = "../../../kernel/src/boot_memory.rs"] mod boot_memory;
#[cfg(test)]
#[path = "../../../arch/aarch64/personality_tls.rs"] mod personality_tls;
#[cfg(test)]
#[path = "../../../arch/aarch64/cxx_image.rs"] mod cxx_image;
#[cfg(test)]
mod tests {
 use super::*;
 fn source()->(Vec<u8>,boot_memory::Image,cxx_image::Symbols) {
  let file=std::fs::read(std::env::var("ARM_CXX_ELF").unwrap()).unwrap();
  let names=std::fs::read_to_string(std::env::var("ARM_CXX_SYMBOLS").unwrap()).unwrap();
  let sym=|name:&str|names.lines().find_map(|l|{let p:Vec<_>=l.split_whitespace().collect();(p.len()==3&&p[2]==name).then(||u64::from_str_radix(p[0],16).unwrap())}).unwrap();
  let sections=["__image_start","__text_start","__rodata_start","__data_start","__image_end"].map(sym);
  let symbols=cxx_image::Symbols{sections,tls:["__tls_start","__tls_file_end","__tls_end","__tls_alignment"].map(sym),rela:[sym("__rela_start"),sym("__rela_end")],callbacks:[[sym("__preinit_array_start"),sym("__preinit_array_end")],[sym("__init_array_start"),sym("__init_array_end")],[sym("__fini_array_start"),sym("__fini_array_end")]]};
  (file,boot_memory::Image{physical:0x200000,virtual_start:sections[0],virtual_end:sections[4]},symbols)
 }
 #[test] fn genuine_arm_linker_tls_and_callbacks() {
  let (file,image,s)=source();let p=cxx_image::prepare(&file,image,s).unwrap();
  assert_eq!(p.initialized(),[1,2,3]);assert_eq!(p.tls.memory_size,8);assert_eq!(p.tls.alignment,64);
  assert_eq!(p.relocation_count(),0);assert!(p.validate_loaded_relocations(&[]).is_ok());
  let l=personality_tls::Layout::calculate(p.tls,&super::tests::descriptor()).unwrap();assert_eq!(l.tls_offset-l.tp_offset,64);
 }
 fn descriptor()->personality_tls::TcbLayoutV1 {
  personality_tls::TcbLayoutV1{abi_version:1,size:144,alignment:8,upstream_tp_tcb_offset:16,self_pointer:0,dtv_size:8,dtv_pointers:16,tid:24,did_exit:28,stack_canary:32,cancel_bits:40,local_keys:104,stack_size:112,stack_address:120,guard_size:128,cxa_thread_exit_handlers:136,local_key_size:16,local_key_count:1024}
 }
 #[test] fn rejects_wrong_architecture_callback_and_tls_bounds() {
  let (file,image,s)=source();let mut b=file.clone();b[18..20].copy_from_slice(&62u16.to_le_bytes());assert!(cxx_image::prepare(&b,image,s).is_err());
  let mut bad=s;bad.tls[2]=bad.sections[4]+4096;assert!(cxx_image::prepare(&file,image,bad).is_err());
  let mut bad=s;bad.callbacks[1]=[s.sections[3],s.sections[3]+8];assert!(cxx_image::prepare(&file,image,bad).is_err());
  let p=cxx_image::prepare(&file,image,s).unwrap();assert!(p.validate_loaded_relocations(&[0;24]).is_err());
 }
 #[test] fn load_alignment_is_bounded_and_physical_placement_congruent() {
  let (file,image,s)=source();
  let ph=usize::try_from(u64::from_le_bytes(file[32..40].try_into().unwrap())).unwrap();
  let align=u64::from_le_bytes(file[ph+48..ph+56].try_into().unwrap());
  assert!(matches!(align,4096|2097152));
  let mut bad=file.clone();bad[ph+48..ph+56].copy_from_slice(&65536u64.to_le_bytes());
  assert!(matches!(cxx_image::prepare(&bad,image,s),Err(cxx_image::Error::Layout)));
  let moved=boot_memory::Image{physical:image.physical+4096,..image};
  if align==2097152 {
   assert!(matches!(cxx_image::prepare(&file,moved,s),Err(cxx_image::Error::Layout)));
  } else {
   assert!(cxx_image::prepare(&file,moved,s).is_ok());
  }
 }
}
