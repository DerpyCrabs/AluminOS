#[path="../../../kernel/src/nvidia_ce.rs"]
mod ce;

#[test]
fn nvidia_ce_round_trip_uses_virtual_addresses_and_releases_fence_last() {
    let words=ce::round_trip(0x1c7b5).unwrap();
    let mut regs=[0u32;0x420/4];let mut cursor=0;let mut launches=Vec::new();
    while cursor<words.len() {
        let h=words[cursor];cursor+=1;
        assert_eq!(h>>29,1);assert_eq!((h>>13)&7,0);
        let first=(h&0xfff) as usize;let count=((h>>16)&0x1fff) as usize;
        assert!(count>0 && cursor+count<=words.len());
        for i in 0..count {
            regs[first+i]=words[cursor+i];
            if (first+i)*4==0x300 {
                let mode=regs[0x300/4];
                assert_eq!(mode&0x3000,0,"physical accesses must stay disabled");
                assert_eq!(mode&3,2,"ordered, non-pipelined transfers");
                assert_ne!(mode&4,0,"system visibility flush");
                assert_eq!(mode&0x180,0x180,"linear source and destination");
                assert_eq!(regs[0x418/4],65536);
                assert_eq!((regs[0x400/4],regs[0x408/4]),(0,0));
                launches.push((regs[0x404/4],regs[0x40c/4],(mode>>3)&3,(mode>>5)&3));
            }
        }
        cursor+=count;
    }
    assert_eq!(launches,[(0x240000,0x200000,0,0),(0x200000,0x250000,1,2)]);
    assert_eq!(regs[0],0x1c7b5);
    assert_eq!((regs[0x240/4],regs[0x244/4],regs[0x248/4]),(0,0x260000,ce::FENCE_VALUE));
    assert_eq!(words[words.len()-2]&0xfff,0x300/4);
    assert!(ce::round_trip(0xc6b5).is_err());assert!(ce::round_trip(0x1fc7b5).is_err());
}

#[test]
fn nvidia_ce_gpfifo_bounds_address_and_word_count() {
    let words=ce::round_trip(0x1c7b5).unwrap();
    let entry=ce::entry(ce::PUSH,words.len()).unwrap();
    assert_eq!(u64::from(entry[0])|(u64::from(entry[1]&255)<<32),ce::PUSH);
    assert_eq!((entry[1]>>10)&0x1fffff,words.len() as u32);
    assert!(ce::entry(0x221001,24).is_err());assert!(ce::entry(0,24).is_err());
    assert!(ce::entry((1<<40)-4,2).is_err());assert!(ce::entry(u64::MAX-3,1).is_err());
    assert!(ce::entry(ce::PUSH,0).is_err());assert!(ce::entry(ce::PUSH,1025).is_err());
    assert!(ce::entry((1<<40)-4,1).is_ok());
}
