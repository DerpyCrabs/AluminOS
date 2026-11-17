pub fn config(channels:u8)->Vec<u8>{
 let mut b=vec![9,2,0,0,2,1,0,0xc0,50,9,4,3,0,0,1,1,4,0];
 let total=9+12+(7+2*(channels+1))+9;
 b.extend([9,0x24,1,0,1,total,0,1,7]);
 b.extend([12,0x24,2,5,1,1,0,channels,3,0,0,0]);
 b.extend([7+2*(channels+1),0x24,6,2,5,2,1,0]);
 for _ in 0..channels{b.extend([2,0]);}b.push(0);
 b.extend([9,0x24,3,9,1,3,0,2,0]);
 b.extend([9,4,7,0,0,1,2,0,0,9,4,7,1,1,1,2,0,0]);
 b.extend([7,0x24,1,5,0,1,0,11,0x24,2,1,channels,2,16,1,0x80,0xbb,0]);
 let packet=(u16::from(channels)*96).to_le_bytes();
 b.extend([9,5,1,0x0d,packet[0],packet[1],1,0,0,7,0x25,1,0,0,0,0]);
 let n=(b.len() as u16).to_le_bytes();b[2..4].copy_from_slice(&n);b
}
