//! Standalone host math test/benchmark; no kernel clock/register operations.
use std::{hint::black_box, time::Instant};
#[derive(Debug, PartialEq, Eq)]
pub enum Error { Unsupported, Overflow }
#[path = "../../kernel/platform/src/tick_scale.rs"]
mod tick_scale;
use tick_scale::TickScale;
fn original(x: u64, hz: u64, ceil: bool) -> Result<u64, Error> {
    if hz == 0 { return Err(Error::Unsupported); }
    let product = x as u128 * if ceil { hz } else { 1_000_000_000 } as u128;
    let divisor = if ceil { 1_000_000_000 } else { hz } as u128;
    u64::try_from(if ceil { product.div_ceil(divisor) } else { product / divisor }).map_err(|_| Error::Overflow)
}
fn check(x: u64, hz: u64) {
    match TickScale::new(hz) {
        Err(e) => { assert_eq!(original(x,hz,false),Err(e)); assert_eq!(original(x,hz,true),Err(Error::Unsupported)); }
        Ok(s) => {
            assert_eq!(s.frequency(),hz);
            assert_eq!(s.ticks_to_ns(x),original(x,hz,false),"floor x={x} hz={hz}");
            assert_eq!(s.ns_to_ticks(x),original(x,hz,true),"ceil x={x} hz={hz}");
        }
    }
}
fn main() {
    let frequencies = [0,1,2,3,999_999,1_000_000,19_200_000,24_000_000,62_500_000,1_000_000_000,1_000_000_001,2_400_000_000,3_686_400_000,18_446_744_073_709_551_557,u64::MAX];
    for hz in 0..=512 { for x in 0..=512 { check(x,hz); } }
    for hz in frequencies {
        for x in 0..=65_536 { check(x,hz); }
        for bit in 0..64 {
            let pivot=1u64<<bit;
            for x in [pivot-1,pivot,pivot.saturating_add(1),u64::MAX-pivot] { check(x,hz); }
        }
        // Product-width and result-overflow boundaries in both directions.
        for multiplier in [hz.max(1),1_000_000_000] {
            let pivot=u64::MAX/multiplier;
            for x in [pivot.saturating_sub(1),pivot,pivot.saturating_add(1),u64::MAX] { check(x,hz); }
        }
        if hz != 0 {
            for pivot in [(u64::MAX as u128 * hz as u128 / 1_000_000_000), (u64::MAX as u128 * 1_000_000_000 / hz as u128)] {
                if let Ok(p)=u64::try_from(pivot) { for x in [p.saturating_sub(1),p,p.saturating_add(1)] { check(x,hz); } }
            }
        }
    }
    let mut rng=0x91ab_d314_7652_98efu64;
    for _ in 0..1_000_000 {
        rng^=rng<<13; rng^=rng>>7; rng^=rng<<17; let x=rng;
        rng^=rng<<13; rng^=rng>>7; rng^=rng<<17; check(x,rng);
    }
    println!("oracle PASS: exhaustive small grid, frequency boundaries, 1000000 random pairs");
    println!("math microbenchmark only; host conversion cost, not clock API or score");
    println!("hz,input,rounding,implementation,trial,iterations,total_ns");
    for hz in frequencies.into_iter().filter(|&h|h!=0) {
        let scale=TickScale::new(black_box(hz)).unwrap();
        for (name,base) in [("small",1_234_567u64),("large",u64::MAX-1_000_000)] {
            for ceil in [false,true] { for candidate in [false,true] { for trial in 0..7 {
                let start=Instant::now();
                for i in 0..200_000u64 {
                    let x=black_box(base.wrapping_add(i%1024));
                    let result=if candidate { if ceil {scale.ns_to_ticks(x)}else{scale.ticks_to_ns(x)} } else {original(x,black_box(hz),ceil)};
                    black_box(result).ok();
                }
                println!("{hz},{name},{ceil},{},{trial},200000,{}",if candidate{"cached"}else{"original"},start.elapsed().as_nanos());
            } } }
        }
    }
}
