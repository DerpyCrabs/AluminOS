
#include <frg/manual_box.hpp>
#include <frg/mutex.hpp>
#include <atomic>
#include <thread>
#include <cstdio>
#include <cstdlib>
#include <type_traits>
struct FutexLock {std::atomic_flag flag{};void lock(){while(flag.test_and_set(std::memory_order_acquire))std::this_thread::yield();}void unlock(){flag.clear(std::memory_order_release);}};

namespace mlibc {
template <typename T>
struct lazy_eternal {
	constexpr lazy_eternal() = default;

	template <typename Self>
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
	}

private:
	mutable uint32_t initialized_ = 0;
	mutable FutexLock lock_;
	mutable frg::manual_box<T> box_;
};
template <typename T>
struct boundary_lazy_eternal {
	constexpr boundary_lazy_eternal() = default;

	template <typename Self>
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
	}

private:
	mutable uint32_t initialized_ = 0;
	mutable FutexLock lock_;
	mutable frg::manual_box<T> box_;
};
}

void require(bool x){if(!x)abort();}
std::atomic<unsigned> constructors{},destructors{};
struct Object {unsigned payload;Object():payload(0xabc123){constructors++;}~Object(){destructors++;}};
template<template<class>class Lazy>void run(){
 static_assert(std::is_trivially_destructible_v<Lazy<Object>>);
 constructors=0;destructors=0;
 Lazy<Object> object;std::thread threads[8];Object* pointers[8]{};
 for(unsigned i=0;i<8;i++)threads[i]=std::thread([&,i]{for(unsigned j=0;j<10000;j++){auto& p=object.get();require(p.payload==0xabc123);if(pointers[i])require(pointers[i]==&p);pointers[i]=&p;}});
 for(auto& t:threads)t.join();require(constructors==1&&destructors==0);
 for(auto* p:pointers)require(p==pointers[0]);const auto& c=object;require(&c.get()==pointers[0]);

}
mlibc::lazy_eternal<Object> original_domain;
mlibc::boundary_lazy_eternal<Object> candidate_domain;
struct OriginalPool{Object* domain;OriginalPool():domain(&original_domain.get()){}};
struct CandidatePool{Object* domain;CandidatePool():domain(&candidate_domain.get()){}};
int main(){run<mlibc::lazy_eternal>();run<mlibc::boundary_lazy_eternal>();
 mlibc::lazy_eternal<OriginalPool> a;mlibc::boundary_lazy_eternal<CandidatePool>b;
 require(a.get().domain==&original_domain.get());require(b.get().domain==&candidate_domain.get());
 static_assert(sizeof(mlibc::lazy_eternal<Object>)==sizeof(mlibc::boundary_lazy_eternal<Object>));
 static_assert(alignof(mlibc::lazy_eternal<Object>)==alignof(mlibc::boundary_lazy_eternal<Object>));
 Object* addresses[2]{};std::thread threads[2];std::atomic<unsigned> ready{};constructors=0;destructors=0;
 for(unsigned i=0;i<2;i++)threads[i]=std::thread([&,i]{static thread_local mlibc::boundary_lazy_eternal<Object> local;addresses[i]=&local.get();require(&local.get()==addresses[i]);ready.fetch_add(1);while(ready.load()!=2)std::this_thread::yield();});
 for(auto& t:threads)t.join();require(addresses[0]!=addresses[1]&&constructors==2&&destructors==0);
 puts("PASS actual-source lazy templates: exactly-once concurrent publication, const access, nested distinct-domain initialization, TLS identity, no object destruction");
}
