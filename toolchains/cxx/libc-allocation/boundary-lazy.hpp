#pragma once
#include <mlibc/allocator.hpp>
namespace mlibc { namespace {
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
}}
