/*
 * SPDX-FileCopyrightText: Copyright (c) 1993-2025 NVIDIA CORPORATION & AFFILIATES. All rights reserved.
 * SPDX-License-Identifier: MIT
 *
 * Permission is hereby granted, free of charge, to any person obtaining a
 * copy of this software and associated documentation files (the "Software"),
 * to deal in the Software without restriction, including without limitation
 * the rights to use, copy, modify, merge, publish, distribute, sublicense,
 * and/or sell copies of the Software, and to permit persons to whom the
 * Software is furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in
 * all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL
 * THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
 * LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING
 * FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER
 * DEALINGS IN THE SOFTWARE.
 */

//! Bounded RGB 8bpc SST transport calculation, adapted from NVIDIA R615
//! MIT dp_watermark.cpp isModePossibleSST and dp_linkconfig.h linkOverhead.
//! No DSC, FEC, MST or audio. Link training is a separate prerequisite.
use super::{DpLink,Error,Raster};

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Stream {
    pub watermark:u32,pub min_hblank:u32,pub hblank_symbols:u32,pub vblank_symbols:u32,
    enhanced:bool,
}
impl Stream {
    pub fn calculate(link:DpLink,raster:Raster,increased_watermark:bool)->Result<Self,Error> {
        link.training(1,true)?;
        if Raster::checked(raster.timing,u32::MAX)?!=raster {return Err(Error::Resources);}
        let t=raster.timing;let lanes=u64::from(link.lanes);let clock=u64::from(t.pixel_clock_hz);
        // Conservatively include the reference's 0.6% downspread allowance.
        let lane_rate=u64::from(link.rate)*27_000_000*994/1000;
        if t.width<=60 || clock*24>=8*lane_rate*lanes {return Err(Error::Clock);}
        let precision=100_000;
        let ratio=clock*24*precision/(8*lane_rate*lanes);
        let water_fraction=ratio*64*(precision-ratio)/precision;
        let (adjust,minimum)=if increased_watermark {(8,22)} else {(2,20)};
        let water=adjust+(2*(24*precision/(8*lanes))+water_fraction)/precision;
        let symbols=u64::from(t.width)*24/(8*lanes);
        if water>39 || water>symbols {return Err(Error::Resources);}
        let water=water.max(minimum);
        if water>symbols {return Err(Error::Resources);}
        let steering=(lanes-u64::from(t.width)%lanes)%lanes*24;
        let blank_bits=24*lanes*(1+u64::from(link.enhanced))+96+steering;
        let blank_clocks=blank_bits*precision/(8*lanes);
        let min_blank=blank_clocks*clock/lane_rate/precision+12;
        let blank=u64::from(t.htotal-t.width);
        if min_blank>blank {return Err(Error::Resources);}
        let h=((blank-min_blank)*lane_rate/clock).saturating_sub(4+match lanes {1=>9,2=>6,_=>3});
        let v=(u64::from(t.width-40)*lane_rate/clock).saturating_sub(1+match lanes {1=>39,2=>21,_=>12});
        Ok(Self {watermark:water as u32,min_hblank:min_blank as u32,hblank_symbols:h as u32,vblank_symbols:v as u32,enhanced:link.enhanced})
    }
    /// NV0073_CTRL_CMD_DP_CONFIG_STREAM (0x731362), normal single stream.
    pub fn parameters(self,head:u32,sor:u32,protocol:u32)->Result<[u8;84],Error> {
        if head>=8 || sor>=4 || ![8,9].contains(&protocol) {return Err(Error::Resources);}
        let mut p=[0u8;84];p[16]=1;p[68]=u8::from(self.enhanced);
        for (at,value) in [(4,head),(8,sor),(12,protocol-8),(24,self.hblank_symbols),
            (28,self.vblank_symbols),(72,64),(76,self.watermark)] {
            p[at..at+4].copy_from_slice(&value.to_le_bytes());
        }
        Ok(p)
    }
}
