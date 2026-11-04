#pragma once
#include <AK/Types.h>
extern "C" u64 aluminos_shell_frame_v1_capture(u64,u32,u32);
extern "C" void aluminos_shell_frame_v1_retain(u64);
extern "C" void aluminos_shell_frame_v1_release(u64);
extern "C" u64 aluminos_shell_frame_v1_enter(u64);
#ifdef ALUMINOS_GPU_SURFACES
extern "C" u32 aluminos_gpu_v1_enabled(u64);
#endif
struct NativeRecordingCoordinates { u64 view; u32 width; u32 height; };
inline thread_local NativeRecordingCoordinates native_recording_coordinates {};
class NativeRecordingScope {
public:
    NativeRecordingScope(u64 view,u32 width,u32 height) : m_previous(native_recording_coordinates) {
        native_recording_coordinates = {view,width,height};
    }
    ~NativeRecordingScope() { native_recording_coordinates = m_previous; }
    NativeRecordingScope(NativeRecordingScope const&) = delete;
    NativeRecordingScope& operator=(NativeRecordingScope const&) = delete;
private:
    NativeRecordingCoordinates m_previous;
};

// Display-list/callback ownership follows the existing renderer queue. Neither
// replacement nor cancellation can drop the layout while a frame still uses it.
class NativeFrameCapture {
public:
    NativeFrameCapture() = default;
    static NativeFrameCapture capture() {
        NativeFrameCapture result;
        auto coordinates=native_recording_coordinates;
        result.m_coordinates = coordinates;
#ifdef ALUMINOS_GPU_SURFACES
        result.m_gpu = aluminos_gpu_v1_enabled(coordinates.view);
#endif
        result.m_id = aluminos_shell_frame_v1_capture(coordinates.view,coordinates.width,coordinates.height);
        return result;
    }
    NativeFrameCapture(NativeFrameCapture const& other) : m_id(other.m_id), m_coordinates(other.m_coordinates), m_gpu(other.m_gpu) {
        aluminos_shell_frame_v1_retain(m_id);
    }
    NativeFrameCapture(NativeFrameCapture&& other) : m_id(other.m_id), m_coordinates(other.m_coordinates), m_gpu(other.m_gpu) { other.m_id = 0; }
    NativeFrameCapture& operator=(NativeFrameCapture other) {
        auto previous = m_id; m_id = other.m_id; other.m_id = previous;
        auto coordinates = m_coordinates; m_coordinates = other.m_coordinates; other.m_coordinates = coordinates;
        auto gpu=m_gpu; m_gpu=other.m_gpu; other.m_gpu=gpu;
        return *this;
    }
    ~NativeFrameCapture() { aluminos_shell_frame_v1_release(m_id); }
    bool gpu_enabled() const { return m_gpu; }
    u64 id() const { return m_id; }
    NativeRecordingCoordinates coordinates() const { return m_coordinates; }
private:
    u64 m_id { 0 };
    NativeRecordingCoordinates m_coordinates {};
    bool m_gpu { false };
};
class NativeFrameScope {
public:
    explicit NativeFrameScope(NativeFrameCapture const& frame)
        : m_previous(aluminos_shell_frame_v1_enter(frame.id())) { }
    ~NativeFrameScope() { (void)aluminos_shell_frame_v1_enter(m_previous); }
    NativeFrameScope(NativeFrameScope const&) = delete;
    NativeFrameScope& operator=(NativeFrameScope const&) = delete;
private:
    u64 m_previous;
};
