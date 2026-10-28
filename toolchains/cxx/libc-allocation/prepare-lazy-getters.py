#!/usr/bin/env python3
"""Generate source-local boundary lazy getters from exact accepted mlibc sources."""
import hashlib,pathlib,sys
PINS={
'options/internal/include/mlibc/allocator.hpp':'09dde11f4cedc23df5228bc9f73f61f1e7da1775e69f591e491f47479f4bf1e0',
'options/internal/generic/allocator.cpp':'49e9fafe787ac45fea47b3b5b5e4247a3c4ab82920c7d309ba30fb7e6c15deb1',
'options/internal/generic/global-config.cpp':'f913c2f65146c61ac9fe9e65ef9b624a6673d3c5a909fc5fbf8a99206ec36808'}
def template(text):
 start=text.index('template <typename T>\nstruct lazy_eternal {')
 end=text.index('\n};',start)+3
 original=text[start:end]
 old='''	template <typename Self>
	auto &get(this Self &self) {
		if (__atomic_load_n(&self.initialized_, __ATOMIC_ACQUIRE))
			return *self.box_.get();

		{
			frg::unique_lock lock{self.lock_};
			if (!__atomic_load_n(&self.initialized_, __ATOMIC_RELAXED)) {
				self.box_.initialize();
				__atomic_store_n(&self.initialized_, 1, __ATOMIC_RELEASE);
			}
		}

		return *self.box_.get();
	}'''
 new='''	template <typename Self>
	[[gnu::always_inline]] auto &get(this Self &self) {
		if (!__atomic_load_n(&self.initialized_, __ATOMIC_ACQUIRE))
			self.initialize_slow();
		return *self.box_.get();
	}

private:
	[[gnu::noinline]] void initialize_slow() const {
		frg::unique_lock lock{lock_};
		if (!__atomic_load_n(&initialized_, __ATOMIC_RELAXED)) {
			box_.initialize();
			__atomic_store_n(&initialized_, 1, __ATOMIC_RELEASE);
		}
	}'''
 assert original.count(old)==1
 candidate=original.replace('lazy_eternal','boundary_lazy_eternal').replace(old,new)
 return original,candidate

def generate(root,out):
 sources={}
 for rel,pin in PINS.items():
  data=(root/rel).read_bytes();assert hashlib.sha256(data).hexdigest()==pin,rel;sources[rel]=data.decode()
 original,candidate=template(sources['options/internal/include/mlibc/allocator.hpp'])
 assert not out.exists();out.mkdir(parents=True)
 (out/'boundary-lazy.hpp').write_text('#pragma once\n#include <mlibc/allocator.hpp>\nnamespace mlibc { namespace {\n'+candidate+'\n}}\n')
 for rel,names in [('options/internal/generic/allocator.cpp',['MemoryPoolPackage','MemoryAllocator']),('options/internal/generic/global-config.cpp',['GlobalConfig'])]:
  text=sources[rel]
  for name in names:
   old='mlibc::lazy_eternal<'+name+'> '+{'MemoryPoolPackage':'thread_memory_pool_package','MemoryAllocator':'global_allocator','GlobalConfig':'globalConfigInstance'}[name]
   assert text.count(old)==1,(rel,name)
   text=text.replace(old,old.replace('mlibc::lazy_eternal','mlibc::boundary_lazy_eternal'))
  if rel.endswith('/allocator.cpp'):
   text=text.replace('constinit thread_local mlibc::boundary_lazy_eternal','static constinit thread_local mlibc::boundary_lazy_eternal').replace('constinit mlibc::boundary_lazy_eternal','static constinit mlibc::boundary_lazy_eternal')
  (out/pathlib.Path(rel).name).write_text('#include "boundary-lazy.hpp"\n'+text)
 return original,candidate
if __name__=='__main__':generate(pathlib.Path(sys.argv[1]),pathlib.Path(sys.argv[2]))
