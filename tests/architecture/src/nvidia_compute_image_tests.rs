#[path="../../../kernel/src/nvidia/nvidia_compute_image.rs"] mod image;
fn fixture()->Vec<u8> {
    let mut out=image::MAGIC.to_vec();out.extend((image::COUNT as u32).to_le_bytes());out.extend(86u32.to_le_bytes());
    for i in 0..image::COUNT {
        out.extend((if i==0 {0}else{image::VALUES[i-1]}).to_le_bytes());out.extend(16u32.to_le_bytes());
        let mut qmd=[0u32;64];qmd[18]=0x10030;qmd[19]=0x10001;qmd[12]=1;qmd[13]=1;qmd[14]=1;
        let program=image::CODE+i as u64*4096;qmd[48]=program as u32;qmd[49]=(program>>32) as u32;
        for w in qmd {out.extend(w.to_le_bytes());}out.extend([i as u8;16]);
    }
    out
}
#[test]
fn compute_image_bounds_every_record_and_preserves_code_and_qmd() {
    let data=fixture();let parsed=image::parse(&data).unwrap();
    assert_eq!(parsed[0].code,&[0;16]);assert_eq!(parsed[1].code,&[1;16]);assert_eq!(parsed[0].qmd.len(),256);
    assert!(image::QMD<1<<40);assert!(image::RESULT<1<<49);
    for n in 0..data.len() {assert!(image::parse(&data[..n]).is_err(),"truncation {n}");}
    for (offset,value) in [(0,0),(8,1),(12,75),(16,1),(20,0),(20,u32::MAX),
        (24+48*4,1),(24+18*4,0),(24+19*4,0),(24+12*4,2),(24+13*4,0),(24+14*4,0)] {
        let mut bad=data.clone();bad[offset..offset+4].copy_from_slice(&value.to_le_bytes());
        assert!(image::parse(&bad).is_err(),"bad offset {offset}");
    }
    let mut trailing=data.clone();trailing.push(0);assert!(image::parse(&trailing).is_err());
    let mut same=data.clone();let n=same.len();same[n-16..].fill(0);assert!(image::parse(&same).is_err());
}

#[test]
fn nvidia_qmd_release_preserves_compiler_fields_and_orders_system_visibility() {
    let mut qmd=[0u8;256];qmd[72..76].copy_from_slice(&0x10030u32.to_le_bytes());
    qmd[44..48].copy_from_slice(&0x04000000u32.to_le_bytes());
    let before=qmd;
    image::qmd3_release(&mut qmd,(1<<40)-4,7).unwrap();
    let word=|i:usize|u32::from_le_bytes(qmd[i*4..i*4+4].try_into().unwrap());
    assert_eq!(word(11),0x04010000);assert_eq!(word(24),0xfffffffc);
    assert_eq!(word(25),0x408800ff);assert_eq!(word(26),7);assert_eq!(word(27),0);
    for i in 0..64 {if ![11,24,25,26,27].contains(&i) {assert_eq!(&qmd[i*4..i*4+4],&before[i*4..i*4+4]);}}
    let attached=qmd;assert!(image::qmd3_release(&mut qmd,4,1).is_err());assert_eq!(qmd,attached);
    for address in [0,1,1<<40,u64::MAX] {
        let mut bad=before;assert!(image::qmd3_release(&mut bad,address,1).is_err());assert_eq!(bad,before);
    }
    let mut bad=before;assert!(image::qmd3_release(&mut bad[..255],4,1).is_err());assert_eq!(bad,before);
    bad[72]=0x22;let saved=bad;assert!(image::qmd3_release(&mut bad,4,1).is_err());assert_eq!(bad,saved);
}

#[test]
fn shipped_sm86_fixture_matches_the_native_compute_contract() {
    let shaders=image::parse(include_bytes!("../../../toolchains/mesa/fixtures/sm86-compute.bin")).unwrap();
    assert_eq!(shaders.len(),image::COUNT);
    for shader in shaders {assert_eq!(shader.qmd.len(),256);assert!(!shader.code.is_empty());}
}
