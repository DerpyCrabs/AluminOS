#[path="../../../kernel/src/nvidia_compute_image.rs"] mod image;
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
