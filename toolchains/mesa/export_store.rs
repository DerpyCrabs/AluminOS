// SPDX-License-Identifier: MIT
// Explicit host diagnostic exporter; all code/QMD encoding comes from NAK.
extern crate nak_rs;
#[path="nak_runtime_host.rs"] mod runtime_host;
#[path="../../kernel/src/nvidia/nvidia_compute_image.rs"] mod image;
unsafe extern "C" {
    fn aluminos_mesa_compile_noop(device:*const nak_bindings::nv_device_info)->*mut nak_bindings::nak_shader_bin;
    fn aluminos_mesa_compile_store(device:*const nak_bindings::nv_device_info,address:u64,value:u32)->*mut nak_bindings::nak_shader_bin;
    fn aluminos_mesa_store_qmd(device:*const nak_bindings::nv_device_info,binary:*const nak_bindings::nak_shader_bin,
        program:u64,output:*mut core::ffi::c_void,size:usize)->bool;
    fn nak_shader_bin_destroy(binary:*mut nak_bindings::nak_shader_bin);
}
fn main() {
    let path=std::env::args_os().nth(1).expect("output path");
    let mut device=nak_bindings::nv_device_info::default();
    device.sm=86;device.max_warps_per_mp=48;device.cls_compute=0xc7c0;
    device.sm_smem_size_count=6;device.sm_smem_sizes_kB[..6].copy_from_slice(&[0,8,16,32,64,100]);
    let mut out=image::MAGIC.to_vec();out.extend_from_slice(&(image::COUNT as u32).to_le_bytes());out.extend_from_slice(&86u32.to_le_bytes());
    for i in 0..image::COUNT {
        let value=if i==0 {0}else{image::VALUES[i-1]};
        let binary=unsafe {if i==0 {aluminos_mesa_compile_noop(&device)}else{
            aluminos_mesa_compile_store(&device,image::RESULT+(i-1) as u64*4,value)}};
        assert!(!binary.is_null());let bin=unsafe {&*binary};
        assert!(bin.code_size>0 && bin.code_size<=4096 && bin.code_size%16==0 && !bin.code.is_null());
        let code=unsafe {std::slice::from_raw_parts(bin.code.cast::<u8>(),bin.code_size as usize)};
        let mut qmd=[0u32;64];
        assert!(unsafe {aluminos_mesa_store_qmd(&device,binary,image::CODE+i as u64*4096,qmd.as_mut_ptr().cast(),256)});
        out.extend_from_slice(&value.to_le_bytes());out.extend_from_slice(&bin.code_size.to_le_bytes());
        for word in qmd {out.extend_from_slice(&word.to_le_bytes());}
        out.extend_from_slice(code);
        unsafe {nak_shader_bin_destroy(binary);}
    }
    let parsed=image::parse(&out).expect("exported image validation");
    // Exercise the guest's completion patch against every freshly generated template.
    for (index, shader) in parsed.iter().enumerate() {
        let mut qmd = shader.qmd.to_vec();
        image::qmd3_release(&mut qmd, image::RESULT + 8, index as u32 + 1)
            .expect("generated QMD admits system-visible completion");
    }
    std::fs::write(path,&out).expect("write compiler artifact");
    println!("NAK compute image: {} bytes, sm86, exit-only shader and two compiled stores, QMD VA {:#x}",out.len(),image::QMD);
}
