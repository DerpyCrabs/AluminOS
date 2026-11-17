pub fn config(cdc:bool)->Vec<u8>{
    // Nonzero interface numbers and reordered endpoints exercise union binding.
    let mut b=vec![9,2,0,0,2,if cdc{1}else{2},0,0xc0,50,
        9,4,3,0,1,2,if cdc{6}else{2},if cdc{0}else{255},0,
        5,0x24,0,0x10,1,5,0x24,6,3,7];
    if cdc{b.extend([13,0x24,15,4,0,0,0,0,0xea,5,0,0,0]);}
    else{b.extend([5,0x24,1,0,7,4,0x24,2,0]);}
    b.extend([7,5,0x85,3,16,0,8]);
    if cdc{b.extend([9,4,7,0,0,10,0,0,0]);}
    b.extend([9,4,7,u8::from(cdc),2,10,0,0,0,7,5,6,2,64,0,0,7,5,0x86,2,64,0,0]);
    let n=b.len() as u16;b[2..4].copy_from_slice(&n.to_le_bytes());b
}
