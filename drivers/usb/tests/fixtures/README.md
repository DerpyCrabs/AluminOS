qemu-tablet-report.bin is the 74-byte HID report descriptor from QEMU v8.2.2 hw/usb/dev-hid.c, consumed by tablet parser and controller tests. Source: https://github.com/qemu/qemu/blob/v8.2.2/hw/usb/dev-hid.c

Copyright (c) 2005 Fabrice Bellard
 Copyright (c) 2007 OpenMoko, Inc.  (andrew@openedhand.com)

 Permission is hereby granted, free of charge, to any person obtaining a copy
 of this software and associated documentation files (the "Software"), to deal
 in the Software without restriction, including without limitation the rights
 to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
 copies of the Software, and to permit persons to whom the Software is
 furnished to do so, subject to the following conditions:

 The above copyright notice and this permission notice shall be included in
 all copies or substantial portions of the Software.

 THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL
 THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
 LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
 OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
 THE SOFTWARE.

`rtl8153b-ecm-super.bin` is the 98-byte (including SuperSpeed endpoint
companions) CDC ECM configuration descriptor of Mind's 0bda:8153 adapter.
It is consumed by the Ethernet descriptor parser regression.
