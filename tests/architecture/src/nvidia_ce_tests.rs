#[path="../../../kernel/src/nvidia/nvidia_ce.rs"]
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
                assert_eq!(regs[0x418/4],256);
                assert_eq!(regs[0x41c/4],256);
                assert_eq!((regs[0x410/4],regs[0x414/4]),(256,256));
                assert_ne!(mode&512,0);
                let source=(u64::from(regs[0x400/4])<<32)|u64::from(regs[0x404/4]);
                let destination=(u64::from(regs[0x408/4])<<32)|u64::from(regs[0x40c/4]);
                launches.push((source,destination,(mode>>3)&3,(mode>>5)&3));
            }
        }
        cursor+=count;
    }
    assert_eq!(launches,[(ce::INPUT,0x200000,0,0),(0x200000,ce::OUTPUT,1,2)]);
    assert_eq!(regs[0],0x1c7b5);
    assert_eq!((regs[0x240/4],regs[0x244/4],regs[0x248/4]),((ce::FENCE>>32) as u32,ce::FENCE as u32,ce::FENCE_VALUE));
    assert_eq!(words[words.len()-2]&0xfff,0x300/4);
    assert!(ce::round_trip(0xc6b5).is_err());assert!(ce::round_trip(0x1fc7b5).is_err());
}

#[test]
fn nvidia_ce_gpfifo_bounds_address_and_word_count() {
    let words=ce::round_trip(0x1c7b5).unwrap();
    assert!(ce::FIFO + 4096 <= ce::PUSH);
    let entry=ce::entry(ce::PUSH,words.len()).unwrap();
    assert_eq!(u64::from(entry[0])|(u64::from(entry[1]&255)<<32),ce::PUSH);
    assert_eq!((entry[1]>>10)&0x1fffff,words.len() as u32);
    assert!(ce::entry(0x221001,24).is_err());assert!(ce::entry(0,24).is_err());
    assert!(ce::entry((1<<40)-4,2).is_err());assert!(ce::entry(u64::MAX-3,1).is_err());
    assert!(ce::entry(ce::PUSH,0).is_err());assert!(ce::entry(ce::PUSH,1025).is_err());
    assert!(ce::entry((1<<40)-4,1).is_ok());
}

#[test]
fn nvidia_ce_fault_targets_unmapped_virtual_input_only() {
    let normal=ce::round_trip(0x1c7b5).unwrap();let bad=ce::unmapped_read(0x1c7b5).unwrap();
    assert_eq!(bad[2]&0xfff,0x400/4);
    assert_eq!((bad[3],bad[4],bad[5],bad[6]),(0,0x300000,0,0x200000));
    assert_eq!(u64::from(bad[4]),ce::FAULT_INPUT);
    assert_eq!(&bad[7..],&normal[7..]);
    assert_eq!(bad[16]&0x3000,0,"a fault must not escape GPU translation");
}
#[test]
fn nvidia_ce_wait_bounds_deadline_stalled_clock_and_bad_clock() {
    use ce::CompletionError::*;
    let mut reads=0;let mut clock=0;
    assert_eq!(ce::wait_fence(||{reads+=1;Ok::<_,()>(0)},||{let n=clock;clock+=2;n},5,100),
        Err(Timeout {fence:0,polls:3,elapsed_ns:6}));
    assert_eq!(reads,3);
    let mut reads=0;
    assert_eq!(ce::wait_fence(||{reads+=1;Ok::<_,()>(17)},||0,5,4),
        Err(Timeout {fence:17,polls:4,elapsed_ns:0}));
    assert_eq!(reads,4);
    let mut clock=[2,1].into_iter();
    assert_eq!(ce::wait_fence(||Ok::<_,()>(0),||clock.next().unwrap(),5,4),Err(Clock));
    assert_eq!(ce::wait_fence(||Err::<u32,_>("DMA"),||0,5,4),Err(Read("DMA")));
    assert_eq!(ce::wait_fence(||panic!("no reads allowed"),||0,5,0),
        Err::<(),_>(ce::CompletionError::<()>::Timeout {fence:0,polls:0,elapsed_ns:0}));
}
#[test]
fn nvidia_ce_wait_accepts_only_the_expected_completion_value() {
    let mut values=[0,1,0xa2000000,ce::FENCE_VALUE].into_iter();let mut reads=0;
    assert_eq!(ce::wait_fence(||{reads+=1;Ok::<_,()>(values.next().unwrap())},||0,100,4),Ok(()));
    assert_eq!(reads,4);
}

#[test]
fn nvidia_ce_reused_channel_rejects_an_older_fence() {
    let mut samples=[ce::FENCE_VALUE,0,7,8].into_iter();
    assert_eq!(ce::wait_value(||Ok::<u32,()>(samples.next().unwrap()),||0,8,100,4),Ok(()));
    assert_eq!(ce::wait_value(||Ok::<u32,()>(7),||0,8,100,4),
        Err(ce::CompletionError::Timeout {fence:7,polls:4,elapsed_ns:0}));
    // The GPFIFO consumer may legitimately wrap to zero; fence identities do
    // not wrap because the channel owner refuses u32 sequence exhaustion.
    assert_eq!(ce::wait_value(||Ok::<u32,()>(0),||0,0,100,1),Ok(()));
}

#[test]
fn nvidia_ce_pitched_damage_preserves_other_rows_and_padding() {
    let source=0x100000000u64;let destination=source+0x10000;
    let rect=ce::CopyRect {source:source+7,destination:destination+11,
        source_pitch:37,destination_pitch:53,row_bytes:19,rows:5};
    let command=ce::copy_rect(0x1c7b5,rect,Some(ce::Fence {address:destination+0x10000,value:42,interrupt:false})).unwrap();
    // Interpret actual method writes, then execute the programmed rectangle.
    let mut regs=[0u32;0x420/4];let mut cursor=0;let mut launched=false;
    let input:Vec<u8>=(0..256).map(|i|(i*17) as u8).collect();let mut output=[0xa5u8;320];
    while cursor<command.len() {
        let h=command[cursor];cursor+=1;let first=(h&0xfff) as usize;let count=((h>>16)&0x1fff) as usize;
        for i in 0..count {regs[first+i]=command[cursor+i];}
        cursor+=count;
        if first==0x300/4 {
            assert!(!launched);launched=true;
            assert_eq!(regs[first]&0x3000,0);
            assert_eq!((regs[first]>>3)&3,1);assert_eq!((regs[first]>>5)&3,0);
            let src=(u64::from(regs[0x400/4])<<32)|u64::from(regs[0x404/4]);
            let dst=(u64::from(regs[0x408/4])<<32)|u64::from(regs[0x40c/4]);
            for row in 0..regs[0x41c/4] as usize {
                let a=(src-source) as usize+row*regs[0x410/4] as usize;
                let b=(dst-destination) as usize+row*regs[0x414/4] as usize;
                let n=regs[0x418/4] as usize;output[b..b+n].copy_from_slice(&input[a..a+n]);
            }
        }
    }
    assert!(launched);
    for (i,&pixel) in output.iter().enumerate() {
        let changed=(0..5).find(|row|i>=11+row*53 && i<30+row*53);
        let expected=changed.map(|row|input[7+row*37+i-(11+row*53)]).unwrap_or(0xa5);
        assert_eq!(pixel,expected,"offset {i}");
    }
    assert_eq!(regs[0x248/4],42);
}

#[test]
fn nvidia_ce_rect_rejects_overlap_truncation_and_invalid_extents() {
    let valid=ce::CopyRect {source:0x10000,destination:0x20000,source_pitch:32,destination_pitch:48,row_bytes:17,rows:3};
    assert!(ce::copy_rect(0xc7b5,valid,None).is_ok());
    for invalid in [ce::CopyRect {rows:0,..valid},ce::CopyRect {row_bytes:0,..valid},
        ce::CopyRect {source_pitch:16,..valid},ce::CopyRect {destination_pitch:16,..valid},
        ce::CopyRect {source:0,..valid},ce::CopyRect {source:(1<<49)-32,..valid},
        ce::CopyRect {destination:u64::MAX-16,..valid},ce::CopyRect {destination:valid.source+1,..valid}] {
        assert!(ce::copy_rect(0xc7b5,invalid,None).is_err());
    }
    for address in [0,3,valid.source,valid.destination+48,1<<49] {
        assert!(ce::copy_rect(0xc7b5,valid,Some(ce::Fence {address,value:1,interrupt:false})).is_err());
    }
    assert!(ce::copy_rect(0xc6b5,valid,None).is_err());
}

#[test]
fn nvidia_ce_completion_can_suspend_without_restarting_its_deadline() {
    use ce::{ValueCompletion,PollError};
    let mut wait=ValueCompletion::new(8,10,100,4);
    assert_eq!(wait.poll(7,11),Ok(false));
    assert_eq!(wait.poll(0,80),Ok(false));
    assert_eq!(wait.poll(8,109),Ok(true));
    assert_eq!(wait.poll(8,110),Err(PollError::Terminal));
    let mut wait=ValueCompletion::new(8,10,100,4);
    assert_eq!(wait.poll(0,60),Ok(false));
    assert_eq!(wait.poll(0,110),Err(PollError::Timeout));
    assert_eq!(wait.poll(8,111),Err(PollError::Terminal));
    let mut wait=ValueCompletion::new(8,10,100,3);
    assert_eq!(wait.poll(0,10),Ok(false));
    assert_eq!(wait.poll(0,10),Ok(false));
    assert_eq!(wait.poll(0,10),Err(PollError::Timeout));
    let mut wait=ValueCompletion::new(8,10,100,3);
    assert_eq!(wait.poll(0,20),Ok(false));
    assert_eq!(wait.poll(8,19),Err(PollError::Clock));
    assert_eq!(wait.poll(8,21),Err(PollError::Terminal));
    assert_eq!(ValueCompletion::new(0,0,1,0).poll(0,0),Err(PollError::Timeout));
    // Ring positions can wrap to zero: equality, never numerical ordering.
    let mut wait=ValueCompletion::new(0,0,100,3);
    assert_eq!(wait.poll(511,1),Ok(false));
    assert_eq!(wait.poll(0,2),Ok(true));
}

#[test]
fn nvidia_ce_data_addresses_are_wider_than_command_pointers() {
    let rect=ce::CopyRect {source:(1<<49)-4096,destination:1<<47,source_pitch:4096,destination_pitch:4096,row_bytes:4096,rows:1};
    let words=ce::copy_rect(0xc7b5,rect,Some(ce::Fence {address:(1<<49)-4100,value:3,interrupt:false})).unwrap();
    assert_eq!(words[3],0x1ffff);assert_eq!(words[5],0x8000);
    assert_eq!(words[12],0x1ffff);
    assert!(ce::entry(rect.source,1).is_err());
    assert!(ce::copy_rect(0xc7b5,ce::CopyRect {source:1<<49,..rect},None).is_err());
}

#[test]
fn copy_release_uses_nvk_subchannel_and_flushes_without_an_extra_transfer() {
    let words=ce::release(0x1c7b5,4,(1<<48)+4096,0xabcdef12).unwrap();
    assert_eq!(words,[0x20018000,0x1c7b5,0x20038090,1<<16,4096,0xabcdef12,0x200180c0,12]);
    // The final launch releases one word, SYS-flushes earlier copies, and
    // explicitly selects DATA_TRANSFER_TYPE_NONE instead of copying stale geometry.
    assert_eq!(words[7]&3,0);assert_eq!(words[7]&4,4);assert_eq!((words[7]>>3)&3,1);
    for (class,sub,address) in [(0xc797,4,4096),(0x1fc7b5,4,4096),(0xc7b5,8,4096),
        (0xc7b5,4,0),(0xc7b5,4,4097),(0xc7b5,4,1<<49)] {
        assert!(ce::release(class,sub,address,1).is_err());
    }
}

#[test]
fn nvidia_ce_raw_scrub_uses_virtual_byte_zero_and_disables_plc() {
    // Independent C7B5 method-address/field decoder, not encoder helper calls.
    let destination=0x123456780000u64;
    let words=ce::scrub_virtual(0x1c7b5,4,destination,65536).unwrap();
    let mut regs=[0u32;0x710/4];
    let mut cursor=0;
    let mut methods=Vec::new();
    while cursor<words.len() {
        let h=words[cursor];cursor+=1;
        assert_eq!(h>>29,1);
        assert_eq!((h>>13)&7,4);
        let count=((h>>16)&0x1fff) as usize;
        let first=((h&0x1fff)*4) as usize;
        assert!(count>0 && cursor+count<=words.len());
        for i in 0..count {
            let method=first+i*4;
            regs[method/4]=words[cursor+i];methods.push(method);
        }
        cursor+=count;
    }
    assert_eq!(methods,[0x700,0x708,0x264,0x408,0x40c,0x418,0x300]);
    assert_eq!(regs[0],0); // no SET_OBJECT in an already-bound stream
    assert_eq!(regs[0x700/4],0); // constA zero
    assert_eq!(regs[0x708/4],4); // DST_X constA; size1byte,count1
    assert_eq!(regs[0x264/4]&3,0); // localFB
    assert_eq!((u64::from(regs[0x408/4])<<32)|u64::from(regs[0x40c/4]),destination);
    assert_eq!(regs[0x418/4],65536);
    let launch=regs[0x300/4];
    assert_eq!(launch&3,2); // nonpipelined
    assert_eq!((launch>>7)&3,3); // pitchedsrc+dst
    assert_eq!(launch&(1<<9),0); // single line
    assert_ne!(launch&(1<<10),0); // remap
    assert_eq!(launch&((1<<12)|(1<<13)),0); // virtual, no physical bypass
    assert_ne!(launch&(1<<26),0); // DISABLE_PLC
    assert_eq!(launch&(4|0x18|0x60),0); // completion owned by channel tail
    let release=ce::release(0x1c7b5,4,0x8000,1).unwrap();
    assert_eq!(release[7]&0x1f,12); // SYSflush + onewordrelease
    assert_eq!(release[7]&(1<<25),0); // SYS not GL
}

#[test]
fn nvidia_ce_raw_scrub_rejects_wrong_class_subchannel_and_outside_extents() {
    for class in [0xc6b5,0xc8b5,0x1fc7b5] {assert!(ce::scrub_virtual(class,4,0x10000,65536).is_err());}
    assert!(ce::scrub_virtual(0xc7b5,8,0x10000,65536).is_err());
    for bytes in [0,1,65535,65537,0x1_0000_0000,u64::MAX] {
        assert!(ce::scrub_virtual(0xc7b5,4,0x10000,bytes).is_err());
    }
    for address in [0,1,0x10001,1<<49,u64::MAX-65535] {
        assert!(ce::scrub_virtual(0xc7b5,4,address,65536).is_err());
    }
    assert!(ce::scrub_virtual(0xc7b5,0,0x10000,0xffff0000).is_ok());
    assert!(ce::scrub_virtual(0xc7b5,7,(1<<49)-65536,65536).is_ok());
    assert!(ce::scrub_virtual(0xc7b5,7,(1<<49)-65536,131072).is_err());
}
#[test]
fn copy_methods_preserve_existing_object_and_use_selected_subchannel() {
    let rect=ce::CopyRect {source:0x200000,destination:0x400000,source_pitch:131072,
        destination_pitch:131072,row_bytes:131072,rows:1};
    let full=ce::copy_rect(0xc7b5,rect,None).unwrap();
    for sub in 0..8 {
        let words=ce::copy_methods(sub,rect).unwrap();
        for i in 0..15 {assert_eq!(words[i],full[i+2]|if [0,9,13].contains(&i) {sub<<13}else{0});}
        assert_eq!((words[0]&0x1fff)*4,0x400);
    }
    assert!(ce::copy_methods(8,rect).is_err());
}

#[test]
fn physical_scratch_scrub_keeps_bound_object_and_returns_to_virtual_uploads() {
    let physical=ce::scrub_physical(0x1c7b5,0,0x200000,0x30000).unwrap();
    let virtual_copy=ce::copy_rect(0x1c7b5,ce::CopyRect {
        source:0x400000,destination:0x10000000,source_pitch:256,destination_pitch:256,row_bytes:256,rows:1,
    },Some(ce::Fence {address:0x222000,value:9,interrupt:true})).unwrap();
    let mut regs=[0u32;0x710/4];let mut launches=Vec::new();
    for (stream,allow_object) in [(&physical[..],false),(&virtual_copy[..],true)] {
        let mut cursor=0;
        while cursor<stream.len() {
            let header=stream[cursor];cursor+=1;
            let first=(header&0xfff) as usize;let count=((header>>16)&0x1fff) as usize;
            assert!(allow_object || first!=0,"scrub must retain the queried CE binding");
            for i in 0..count {
                regs[first+i]=stream[cursor+i];
                if (first+i)*4==0x300 {launches.push(regs[0x300/4]);}
            }
            cursor+=count;
        }
    }
    assert_ne!(launches[0]&(1<<13),0);assert_eq!(launches[0]&(1<<12),0);
    assert_eq!(physical[5],0,"LOCAL_FB physical target");
    assert_eq!((physical[7],physical[8],physical[10]),(0,0x200000,0x30000));
    assert_eq!(launches[1]&0x3000,0,"later ordinary uploads remain virtual");
    assert_eq!(regs[0x244/4],0x222000);assert_eq!(regs[0x248/4],9);
    for (address,bytes) in [(0,65536),(1,65536),(65536,1),(65536,0),
        ((1<<37)-65536,131072),(u64::MAX-65535,65536),(65536,ce::SCRUB_MAX_BYTES+65536)] {
        assert!(ce::scrub_physical(0xc7b5,0,address,bytes).is_err(),"{address:x} {bytes:x}");
    }
    assert!(ce::scrub_physical(0xc7b5,0,(1<<37)-65536,65536).is_ok());
}
