#include "NativeDiagnostic.h"
// SPDX-License-Identifier: MIT
#include "AudioService.h"
#include "NativePlaybackStream.h"
#include <AudioServer/ControlConnection.h>
#include <AudioServer/Tabs.h>
#include <LibAudio/AudioDevices.h>
#include <stdio.h>

namespace AluminOS {
namespace {
class AudioService final : public ComponentService {
public:
    explicit AudioService(NonnullOwnPtr<IPC::Transport> transport)
    {
        Audio::AudioDevices::set_native_service_devices(&m_devices);
        AudioServer::Tabs::start_native_service();
        m_devices.report_device_list(native_audio_devices());
        m_connection = AudioServer::ControlConnection::construct(move(transport));
        m_connection->on_disconnect = [exit = NativeComponent::exit_handler()] { exit(0); };
        AudioServer::Tabs::the().set_control_connection(*m_connection);
    }
    void shutdown() override
    {
        m_connection->on_disconnect = nullptr;
        AluminOS::native_diagnostic( "native-audio teardown connection-stop\n");
        m_connection->shutdown();
        AluminOS::native_diagnostic( "native-audio teardown tabs-stop\n");
        AudioServer::Tabs::stop_native_service();
        AluminOS::native_diagnostic( "native-audio teardown tabs-done\n");
        m_connection = nullptr;
        Audio::AudioDevices::set_native_service_devices(nullptr);
    }
private:
    Audio::AudioDevices m_devices;
    RefPtr<AudioServer::ControlConnection> m_connection;
};
}
NativeComponent::InitResult create_audio_service(IPC::TransportHandle handle)
{
    return make<AudioService>(TRY(handle.create_transport()));
}
}
