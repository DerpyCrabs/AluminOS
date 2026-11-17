/* SPDX-License-Identifier: MIT */
#include "native_triangle_pixels.h"
#include <assert.h>
#include <string.h>
int main(void)
{
   uint8_t pixels[64][64][4];
   struct native_triangle_mismatch mismatch;
   memset(pixels, 0x5a, sizeof(pixels));
   assert(!native_triangle_pixels(&pixels[0][0][0],64,64,256,0,&mismatch));
   for (unsigned generation=0; generation<2; generation++) {
      unsigned colored=0;
      for (unsigned y=0; y<64; y++) for (unsigned x=0; x<64; x++) {
         /* Golden scanline spans for vertices (8,8),(56,8),(32,56). */
         unsigned inset=y>=8 ? (y-8+1)/2 : 0;
         bool fill=y>=8 && y<56 && x>=8+inset && x<56-inset;
         pixels[y][x][0]=fill && generation==0 ? 255:0;
         pixels[y][x][1]=fill && generation==1 ? 255:0;
         pixels[y][x][2]=0; pixels[y][x][3]=255;
         colored+=fill;
      }
      assert(colored==1152);
      assert(native_triangle_pixels(&pixels[0][0][0],64,64,256,generation,&mismatch));
      assert(!native_triangle_pixels(&pixels[0][0][0],64,64,256,1-generation,&mismatch));
      for (unsigned y=0; y<64; y++) for (unsigned x=0; x<64; x++) for (unsigned c=0; c<4; c++) {
         pixels[y][x][c]^=1;
         assert(!native_triangle_pixels(&pixels[0][0][0],64,64,256,generation,&mismatch));
         assert(mismatch.x==x && mismatch.y==y && mismatch.channel==c);
         pixels[y][x][c]^=1;
      }
   }
   assert(!native_triangle_pixels(NULL,64,64,256,0,&mismatch));
   assert(!native_triangle_pixels(&pixels[0][0][0],64,64,255,0,&mismatch));
   assert(!native_triangle_pixels(&pixels[0][0][0],0,64,256,0,&mismatch));
   assert(!native_triangle_pixels(&pixels[0][0][0],64,64,256,2,&mismatch));
   return 0;
}
