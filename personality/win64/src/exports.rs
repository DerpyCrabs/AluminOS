// Shared by the kernel and the offline PE inventory. Keep native function
// pointers in the defining module. The host expands only the symbol names.

// A software framebuffer supplies no Direct3D device. On a Vulkan
// desktop the PE provider handles these imports instead.
#[macro_export]
macro_rules! win64_software_graphics_exports {
    ($emit:ident, $dll:expr, $name:expr) => {
        $emit!($dll, $name,
            "dxgi" => {
                "CreateDXGIFactory" | "CreateDXGIFactory1" => win32_no_factory,
                "CreateDXGIFactory2" => win32_no_factory2,
            },
            "d3d11" => {
                "D3D11CreateDevice" => win32_no_device,
                "D3D11CreateDeviceAndSwapChain" => win32_no_swap_chain,
            },
        )
    };
}

#[macro_export]
macro_rules! win64_gdi_exports {
    ($emit:ident, $dll:expr, $name:expr) => {
        $emit!($dll, $name,
            "gdi32" | "gdi32full" => {
                "CreateCompatibleDC" => CreateCompatibleDC,
                "DeleteDC" => DeleteDC,
                "CreateCompatibleBitmap" => CreateCompatibleBitmap,
                "CreateDIBSection" => CreateDIBSection,
                "SelectObject" => SelectObject,
                "DeleteObject" => DeleteObject,
                "GetObjectA" => GetObjectA,
                "GetObjectW" => GetObjectW,
                "GetCurrentObject" => GetCurrentObject,
                "GetObjectType" => GetObjectType,
                "BitBlt" => BitBlt,
                "StretchBlt" => StretchBlt,
                "StretchDIBits" => StretchDIBits,
                "SetDIBitsToDevice" => SetDIBitsToDevice,
                "GetDIBits" => GetDIBits,
                "SetDIBits" => SetDIBits,
                "PatBlt" => PatBlt,
                "CreateSolidBrush" => CreateSolidBrush,
                "CreatePen" => CreatePen,
                "GetStockObject" => GetStockObject,
                "SetPixel" => SetPixel,
                "GetPixel" => GetPixel,
                "SetBkColor" => SetBkColor,
                "SetTextColor" => SetTextColor,
                "SetBkMode" => SetBkMode,
                "GdiFlush" => GdiFlush,
                "GetDeviceCaps" => GetDeviceCaps,
            },
            "user32" => {
                "GetDC" => GetDC,
                "GetDCEx" => GetDCEx,
                "GetWindowDC" => GetWindowDC,
                "ReleaseDC" => ReleaseDC,
                "BeginPaint" => BeginPaint,
                "EndPaint" => EndPaint,
                "FillRect" => FillRect,
                "InvalidateRect" => InvalidateRect,
                "ValidateRect" => ValidateRect,
                "UpdateWindow" => UpdateWindow,
            },
        )
    };
}

#[macro_export]
macro_rules! win64_audio_exports {
    ($emit:ident, $dll:expr, $name:expr) => {
        $emit!($dll, $name,
            "winmm" => {
                "waveOutGetNumDevs" => waveOutGetNumDevs,
                "waveOutGetDevCapsW" => waveOutGetDevCapsW,
                "waveOutGetDevCapsA" => waveOutGetDevCapsA,
                "waveOutOpen" => waveOutOpen,
                "waveOutPrepareHeader" => waveOutPrepareHeader,
                "waveOutUnprepareHeader" => waveOutUnprepareHeader,
                "waveOutWrite" => waveOutWrite,
                "waveOutReset" => waveOutReset,
                "waveOutClose" => waveOutClose,
                "waveOutPause" => waveOutPause,
                "waveOutRestart" => waveOutRestart,
                "waveOutGetPosition" => waveOutGetPosition,
                "waveOutGetVolume" => waveOutGetVolume,
                "waveOutSetVolume" => waveOutSetVolume,
            },
        )
    };
}

#[macro_export]
macro_rules! win64_winsock_exports {
    ($emit:ident, $dll:expr, $name:expr) => {
        $emit!($dll, $name,
            "ws2_32" => {
                "WSAStartup" => WSAStartup,
                "WSACleanup" => WSACleanup,
                "WSAGetLastError" => WSAGetLastError,
                "WSASetLastError" => WSASetLastError,
                "socket" => socket,
                "WSASocketA" => WSASocketA,
                "WSASocketW" => WSASocketW,
                "closesocket" => closesocket,
                "shutdown" => shutdown,
                "connect" => connect,
                "bind" => bind,
                "listen" => listen,
                "accept" => accept,
                "send" => send,
                "recv" => recv,
                "WSASend" => WSASend,
                "WSARecv" => WSARecv,
                "sendto" => sendto,
                "recvfrom" => recvfrom,
                "WSASendTo" => WSASendTo,
                "WSARecvFrom" => WSARecvFrom,
                "WSASendMsg" => WSASendMsg,
                "WSASendDisconnect" => WSASendDisconnect,
                "select" => select,
                "__WSAFDIsSet" => __WSAFDIsSet,
                "WSAPoll" => WSAPoll,
                "getsockopt" => getsockopt,
                "setsockopt" => setsockopt,
                "ioctlsocket" => ioctlsocket,
                "WSAIoctl" => WSAIoctl,
                "getsockname" => getsockname,
                "getpeername" => getpeername,
                "getaddrinfo" | "GetAddrInfoA" => getaddrinfo,
                "freeaddrinfo" | "FreeAddrInfoA" => freeaddrinfo,
                "GetAddrInfoW" => GetAddrInfoW,
                "FreeAddrInfoW" => FreeAddrInfoW,
                "getnameinfo" => getnameinfo,
                "GetNameInfoW" => GetNameInfoW,
                "gethostbyname" => gethostbyname,
                "gethostbyaddr" => gethostbyaddr,
                "gethostname" => gethostname,
                "inet_addr" => inet_addr,
                "inet_ntoa" => inet_ntoa,
                "inet_pton" | "InetPtonA" => inet_pton,
                "InetPtonW" => InetPtonW,
                "inet_ntop" | "InetNtopA" => inet_ntop,
                "InetNtopW" => InetNtopW,
                "htons" => htons,
                "htonl" => htonl,
                "ntohs" => ntohs,
                "ntohl" => ntohl,
                "WSAAddressToStringW" => WSAAddressToStringW,
                "WSAStringToAddressW" => WSAStringToAddressW,
                "WSAGetOverlappedResult" => WSAGetOverlappedResult,
                "WSADuplicateSocketW" => WSADuplicateSocketW,
                "WSADuplicateSocketA" => WSADuplicateSocketA,
                "WSACreateEvent" => WSACreateEvent,
                "WSACloseEvent" => WSACloseEvent,
                "WSAResetEvent" => WSAResetEvent,
                "WSASetEvent" => WSASetEvent,
                "WSAWaitForMultipleEvents" => WSAWaitForMultipleEvents,
                "WSAEventSelect" => WSAEventSelect,
                "WSAEnumNetworkEvents" => WSAEnumNetworkEvents,
                "WSAConnect" => WSAConnect,
                "WSAAccept" => WSAAccept,
                "getservbyname" => getservbyname,
                "getservbyport" => getservbyport,
                "WSALookupServiceBeginW" => WSALookupServiceBeginW,
                "WSALookupServiceNextW" => WSALookupServiceNextW,
                "WSALookupServiceEnd" => WSALookupServiceEnd,
                "WSANSPIoctl" => WSANSPIoctl,
            },
            "iphlpapi" => {
                "GetAdaptersInfo" => GetAdaptersInfo,
                "GetNetworkParams" => GetNetworkParams,
                "NotifyAddrChange" => NotifyAddrChange,
                "CancelIPChangeNotify" => CancelIPChangeNotify,
            },
        )
    };
}

#[macro_export]
macro_rules! win64_extended_exports {
    ($emit:ident, $dll:expr, $name:expr) => {
        $emit!($dll, $name,
            "kernel32" => {
                "GetCurrentPackageId" => GetCurrentPackageId,
                "AppPolicyGetThreadInitializationType" => AppPolicyGetThreadInitializationType,
                "SetDefaultDllDirectories" => SetDefaultDllDirectories,
                "AddDllDirectory" => AddDllDirectory,
                "RemoveDllDirectory" => RemoveDllDirectory,
                "IsValidLocaleName" => IsValidLocaleName,
                "EnumSystemLocalesEx" => EnumSystemLocalesEx,
            },
            "iphlpapi" => {
                "if_nametoindex" => if_nametoindex,
            },
            "secur32" | "security" => {
                "InitSecurityInterfaceW" => InitSecurityInterfaceW,
                "InitSecurityInterfaceA" => InitSecurityInterfaceA,
            },
            "ws2_32" => {
                "WSASetLastError" => WSASetLastError,
                "gethostname" => gethostname,
            },
        )
    };
}

#[macro_export]
macro_rules! win64_fixed_exports {
    ($emit:ident) => {
        $emit! {
            (1;
                SetProcessAffinityMask(_a, _b),
                FreeLibrary(_a),
                IsValidCodePage(_a),
                SetConsoleMode(_a, _b),
                HeapDestroy(_a),
                LoadCursorA(_a, _b),
                LoadCursorW(_a, _b),
                LoadIconA(_a, _b),
                LoadIconW(_a, _b),
                ShowCursor(_a),
                MessageBoxA(_a, _b, _c, _d),
                MessageBoxW(_a, _b, _c, _d),
                GetDC(_a),
                ReleaseDC(_a, _b),
                CreateCompatibleDC(_a),
                DeleteDC(_a),
                GetStockObject(_a),
            )
            (0;
                RtlDllShutdownInProgress(),
                SetThreadDescription(_a, _b),
                DeviceIoControl(_a, _b, _c, _d, _e, _f, _g, _h),
                SetThreadContext(_a, _b),
                SetupDiEnumDeviceInterfaces(_a, _b, _c, _d, _e),
                SetupDiGetDeviceInterfaceDetailW(_a, _b, _c, _d, _e, _f),
                IsDebuggerPresent(),
                SetUnhandledExceptionFilter(_a),
                UnhandledExceptionFilter(_a),
                GetMenu(_a),
                TimeBeginPeriod(_a),
                TimeEndPeriod(_a),
            )
            (1;
                SetConsoleCtrlHandler(_a, _b),
                SetThreadIdealProcessor(_a, _b),
                SetThreadInformation(_a, _b, _c, _d),
                SetThreadSelectedCpuSets(_a, _b, _c),
                SetThreadStackGuarantee(_a),
                TerminateThread(_a, _b),
                IsValidLocale(_a, _b),
                SetupDiDestroyDeviceInfoList(_a),
                VirtualLock(_a, _b),
                VirtualUnlock(_a, _b),
                RtlAddFunctionTable(_a, _b, _c),
                SetSystemTime(_a),
                ReportEventA(_a, _b, _c, _d, _e, _f, _g, _h, _i),
                RegisterEventSourceA(_a, _b),
            )
            (0x80004001;
                SafeArrayAccessData(_array, _data),
                SafeArrayUnaccessData(_array),
                SafeArrayGetLBound(_array, _dim, _out),
                SafeArrayGetUBound(_array, _dim, _out),
                SafeArrayGetVartype(_array, _out),
                SafeArrayPutElement(_array, _indices, _value),
                SafeArrayDestroy(_array),
            )
            (0;
                SafeArrayCreate(_vt, _dims, _bounds),
                SafeArrayCreateVector(_vt, _lower, _count),
                SafeArrayGetDim(_array),
                SetErrorInfo(_res, _info),
                RoSetErrorReportingFlags(_flags),
                EventEnabled(_reg, _desc),
                EventWriteEx(_reg, _desc, _filter, _flags, _act, _rel, _cnt, _data),
                EventWriteString(_reg, _level, _kw, _str),
                CloseThreadpool(_pool),
                SetThreadpoolThreadMaximum(_pool, _max),
                HidP_MaxDataListLength(_ty, _ppd),
                SendDlgItemMessageW(_dlg, _id, _msg, _w, _l),
                SetDlgItemTextW(_dlg, _id, _text),
                RtlDeleteFunctionTable(_table), // No dynamically registered unwind tables yet.
                GlobalUnlock(_a),
                CoInitializeSecurity(_a, _b, _c, _d, _e, _f, _g, _h, _i),
                CoSetProxyBlanket(_a, _b, _c, _d, _e, _f, _g, _h),
                RegisterDragDrop(_a, _b),
                WSACleanup(),
                HidD_FreePreparsedData(_a),
                HidD_GetAttributes(_a, _b),
                HidD_GetFeature(_a, _b, _c),
                HidD_GetManufacturerString(_a, _b, _c),
                HidD_GetPreparsedData(_a, _b),
                HidD_GetProductString(_a, _b, _c),
                HidD_GetSerialNumberString(_a, _b, _c),
                HidD_SetFeature(_a, _b, _c),
                DwmFlush(),
                DwmSetWindowAttribute(_a, _b, _c, _d),
                ImmAssociateContext(_a, _b),
                ImmGetCompositionStringW(_a, _b, _c, _d),
                ImmGetContext(_a),
                CloseThemeData(_a),
                IsAppThemed(),
                IsThemeActive(),
                OpenThemeData(_a, _b),
                SetWindowTheme(_a, _b, _c),
                WTSFreeMemory(_a),
            )
            (0x800b0001; // TRUST_E_PROVIDER_UNKNOWN
                WinVerifyTrust(_a, _b, _c),
            )
            (1;
                IcmpCloseHandle(_handle),
                SetThreadpoolThreadMinimum(_pool, _min),
                ImmAssociateContextEx(_a, _b, _c),
                ImmReleaseContext(_a, _b),
                ImmSetCompositionWindow(_a, _b),
                WTSRegisterSessionNotification(_a, _b),
                WTSUnRegisterSessionNotification(_a),
                AvRevertMmThreadCharacteristics(_a),
                AvSetMmThreadPriority(_a, _b),
            )
            (0x8000_4002;
                DXCoreCreateAdapterFactory(_a, _b),
            )
            (fail(50) as u64;
                WTSEnumerateSessionsW(_a, _b, _c, _d, _e),
                WTSQuerySessionInformationA(_a, _b, _c, _d, _e),
                WTSQuerySessionInformationW(_a, _b, _c, _d, _e),
            )
            (fail(50) as u64;
                RegisterDeviceNotificationW(_a, _b, _c),
                UnregisterDeviceNotification(_a),
            )
            (fail(259) as u64;
                SetupDiEnumDeviceInfo(_a, _b, _c),
                SetupDiGetDeviceRegistryPropertyW(_a, _b, _c, _d, _e, _f, _g),
            )
            (fail(18) as u64;
                Thread32First(_a, _b),
                Thread32Next(_a, _b),
            )
            (31;
                ShellExecuteA(_a, _b, _c, _d, _e, _f),
            )
            (1167;
                XInputGetBatteryInformation(_a, _b, _c),
                XInputGetCapabilities(_a, _b, _c),
                XInputGetDSoundAudioDeviceGuids(_a, _b, _c),
                XInputGetState(_a, _b),
                XInputSetState(_a, _b),
            )
            (4306;
                XInputGetKeystroke(_a, _b, _c),
            )
            (0;
                XInputEnable(_a),
            )
            (0xc0110001;
                HidP_GetButtonCaps(_a, _b, _c, _d),
                HidP_GetCaps(_a, _b),
                HidP_GetData(_a, _b, _c, _d, _e, _f),
                HidP_GetValueCaps(_a, _b, _c, _d),
                HidP_SetUsageValue(_a, _b, _c, _d, _e, _f, _g, _h),
                HidP_SetUsages(_a, _b, _c, _d, _e, _f, _g, _h),
            )
            (259; // ERROR_NO_MORE_ITEMS
                EnumDynamicTimeZoneInformation(_index, _info),
            )
            (2; // ERROR_FILE_NOT_FOUND
                GetDynamicTimeZoneInformationEffectiveYears(_info, _first, _last),
            )
            (50; // ERROR_NOT_SUPPORTED
                EnumerateTraceGuidsEx(_class, _in_buf, _in_len, _out_buf, _out_len, _ret_len),
            )
            (u64::MAX;
                DialogBoxParamW(_inst, _tmpl, _parent, _proc, _init),
            )
            (0xc0000002;
                CallNtPowerInformation(_a, _b, _c, _d, _e),
            )
            ({WSASetLastError(10050);u64::MAX};
                accept(_a, _b, _c),
                listen(_a, _b),
            )
            ({WSASetLastError(10050);0};
                WSAAsyncGetHostByName(_hwnd, _msg, _name, _buf, _buflen),
                gethostbyaddr(_a, _b, _c),
                gethostbyname(_a),
                getprotobyname(_a),
                getprotobynumber(_a),
            )
            ({WSASetLastError(10022); u64::MAX};
                WSACancelAsyncRequest(_task),
            )
            (fail(50) as u64;
                CryptDecrypt(_a, _b, _c, _d, _e, _f),
                CryptDestroyKey(_a),
                CryptEncrypt(_a, _b, _c, _d, _e, _f, _g),
                CryptEnumProvidersW(_a, _b, _c, _d, _e, _f),
                CryptExportKey(_a, _b, _c, _d, _e, _f),
                CryptGetProvParam(_a, _b, _c, _d, _e),
                CryptGetUserKey(_a, _b, _c),
                CryptImportKey(_a, _b, _c, _d, _e, _f),
                CryptSetHashParam(_a, _b, _c, _d),
                CryptSignHashW(_a, _b, _c, _d, _e, _f),
                DeregisterEventSource(_a),
                RegisterEventSourceW(_a, _b),
                ReportEventW(_a, _b, _c, _d, _e, _f, _g, _h, _i),
                ImpersonateSelf(_a),
                RevertToSelf(),
                GetFileSecurityW(_a, _b, _c, _d, _e),
                CertCreateCertificateChainEngine(_a, _b),
                CertFindCertificateInStore(_a, _b, _c, _d, _e, _f),
                CertFindExtension(_a, _b, _c),
                CertGetCertificateContextProperty(_a, _b, _c, _d),
                CertGetNameStringA(_a, _b, _c, _d, _e, _f),
                CertGetNameStringW(_a, _b, _c, _d, _e, _f),
                CertCreateSelfSignCertificate(_a, _b, _c, _d, _e, _f, _g, _h),
                CertSetCertificateContextProperty(_a, _b, _c, _d),
                CertStrToNameA(_a, _b, _c, _d, _e, _f, _g),
                CryptBinaryToStringA(_a, _b, _c, _d, _e),
                CryptDecodeObjectEx(_a, _b, _c, _d, _e, _f, _g, _h),
                CryptEncodeObjectEx(_a, _b, _c, _d, _e, _f, _g),
                CryptHashCertificate2(_a, _b, _c, _d, _e, _f, _g),
                CryptQueryObject(_a, _b, _c, _d, _e, _f, _g, _h, _i, _j, _k),
                CryptStringToBinaryA(_a, _b, _c, _d, _e, _f, _g),
                CryptStringToBinaryW(_a, _b, _c, _d, _e, _f, _g),
                PFXImportCertStore(_a, _b, _c),
                MiniDumpWriteDump(_a, _b, _c, _d, _e, _f, _g),
                SymCleanup(_a),
                SymGetLineFromAddr64(_a, _b, _c, _d),
                SymGetSymFromAddr64(_a, _b, _c, _d),
                SymInitialize(_a, _b, _c),
                IcmpSendEcho(_a, _b, _c, _d, _e, _f, _g, _h),
                AllocConsole(),
                Beep(_a, _b),
                ConvertFiberToThread(),
                ConvertThreadToFiber(_a),
                CreateFiber(_a, _b, _c),
                CreateSymbolicLinkW(_a, _b, _c),
                DeleteVolumeMountPointW(_a),
                HeapWalk(_a, _b),
                PeekConsoleInputA(_a, _b, _c, _d),
                ReadConsoleA(_a, _b, _c, _d, _e),
                ReadConsoleInputA(_a, _b, _c, _d),
                ReadConsoleInputW(_a, _b, _c, _d),
                SetConsoleTextAttribute(_a, _b),
                SetConsoleTitleA(_a),
                SetHandleCount(_a),
                SetLocalTime(_a),
                IdnToAscii(_a, _b, _c, _d, _e),
                SetupGetInfDriverStoreLocationW(_a, _b, _c, _d, _e, _f),
                MessageBoxIndirectA(_a),
            )
            (0xc0000002;
                BCryptDeriveKey(_a, _b, _c, _d, _e, _f, _g),
                BCryptDestroySecret(_a),
                BCryptExportKey(_a, _b, _c, _d, _e, _f, _g),
                BCryptFinalizeKeyPair(_a, _b),
                BCryptGenerateKeyPair(_a, _b, _c, _d),
                BCryptImportKeyPair(_a, _b, _c, _d, _e, _f, _g),
                BCryptSecretAgreement(_a, _b, _c, _d),
                BCryptSignHash(_a, _b, _c, _d, _e, _f, _g, _h),
                BCryptVerifySignature(_a, _b, _c, _d, _e, _f, _g),
            )
            (0x34;
                CM_Get_DevNode_PropertyW(_a, _b, _c, _d, _e, _f),
                CM_Get_Device_ID_ListW(_a, _b, _c, _d),
                CM_Get_Device_ID_List_SizeW(_a, _b, _c),
                CM_Locate_DevNodeW(_a, _b, _c),
            )
            (0;
                CertFreeCertificateChainEngine(_a),
                DeleteFiber(_a),
                FreeLibraryWhenCallbackReturns(_a, _b),
                RtlCaptureStackBackTrace(_a, _b, _c, _d),
                SwitchToFiber(_a),
                ldap_init(_a, _b),
                ldap_memfree(_a),
                ldap_sslinit(_a, _b, _c),
                ldap_err2string(_a),
                ldap_first_entry(_a, _b),
                ldap_next_entry(_a, _b),
                ldap_get_dn(_a, _b),
                ber_free(_a, _b),
                ldap_first_attribute(_a, _b, _c),
                ldap_next_attribute(_a, _b, _c),
                ldap_get_values_len(_a, _b, _c),
                ldap_msgfree(_a),
                ldap_value_free_len(_a),
                ldap_unbind(_a),
                ldap_bind(_a, _b, _c, _d),
                ldap_result(_a, _b, _c, _d, _e),
                ldap_search_st(_a, _b, _c, _d, _e, _f, _g, _h),
                ldap_start_tls_sA(_a, _b, _c, _d, _e),
                ldap_get_option(_a, _b, _c),
                ldap_sasl_bind_sA(_a, _b, _c, _d, _e, _f, _g),
                CreateFiberEx(_a, _b, _c, _d, _e),
                EnumSystemLocalesA(_a, _b),
                GetNLSVersionEx(_a, _b, _c),
                CallNamedPipeA(_a, _b, _c, _d, _e, _f, _g),
                EnumResourceLanguagesA(_a, _b, _c, _d, _e),
                TranslateNameA(_a, _b, _c, _d, _e),
                DeleteSecurityContext(_a),
                FreeContextBuffer(_a),
                FreeCredentialsHandle(_a),
                EnterSynchronizationBarrier(_a, _b),
            )
            (1;
                CreateTimerQueueTimer(_a, _b, _c, _d, _e, _f, _g),
                InitializeSynchronizationBarrier(_a, _b, _c),
            )
            (0x4500_0001u64;
                CreateTimerQueue(),
            )
            (0x8009_0302u64; // SEC_E_UNSUPPORTED_FUNCTION
                AcceptSecurityContext(_a, _b, _c, _d, _e, _f, _g, _h, _i),
                AcquireCredentialsHandleA(_a, _b, _c, _d, _e, _f, _g, _h, _i),
                ApplyControlToken(_a, _b),
                DecryptMessage(_a, _b, _c, _d),
                EncryptMessage(_a, _b, _c, _d),
                InitializeSecurityContextA(_a, _b, _c, _d, _e, _f, _g, _h, _i, _j, _k, _l),
                QueryContextAttributesA(_a, _b, _c),
                QuerySecurityContextToken(_a, _b),
                SetContextAttributesA(_a, _b, _c, _d),
            )
            ({fail(50); u64::MAX};
                IcmpCreateFile(),
                WaitForInputIdle(_a, _b),
            )
            (1;
                AreFileApisANSI(),
                DisableThreadLibraryCalls(_a),
            )
            (4;
                GetLogicalDrives(),
            )
            ({WSASetLastError(10050);0};
                AcceptEx(_a, _b, _c, _d, _e, _f, _g, _h),
            )
            (92;
                ldap_set_option(_a, _b, _c),
                ldap_bind_s(_a, _b, _c, _d),
                ldap_unbind_s(_a),
                ldap_search_s(_a, _b, _c, _d, _e, _f, _g),
                ldap_simple_bind_s(_a, _b, _c),
            )
        }
    };
}

#[macro_export]
macro_rules! win64_crt_exports {
    ($emit:ident, $dll:expr, $name:expr) => {
        $emit!($dll, $name,
            "ucrtbase" => {
                "__C_specific_handler" => msvcrt_c_specific_handler,
                "___lc_codepage_func" => msvcrt_lc_codepage_func,
                "__dllonexit" => msvcrt_dllonexit,
                "__iob_func" => msvcrt_iob_func,
                "__mb_cur_max" => (&MSVCRT_MB_CUR_MAX as *const core::sync::atomic::AtomicI32),
                "_amsg_exit" => msvcrt_amsg_exit,
                "_getcwd" => msvcrt_getcwd,
                "_onexit" => msvcrt_onexit,
                "_putenv" | "putenv" => msvcrt_putenv,
                "_setjmp" => crt_setjmp,
                "_stricmp" => msvcrt_stricmp,
                "_ultoa" => msvcrt_ultoa,
                "_unlock" | "_lock" => crt_noop_1,
                "_vsnprintf" | "vsnprintf" => msvcrt_vsnprintf,
                "_vsnprintf_s" | "vsnprintf_s" => msvcrt_vsnprintf_s,
                "_vsnwprintf" => msvcrt_vsnwprintf,
                "bsearch" => msvcrt_bsearch,
                "exit" => crt_exit,
                "feof" => msvcrt_feof,
                "fprintf" => msvcrt_fprintf,
                "fwprintf" => msvcrt_fwprintf,
                "printf" => msvcrt_printf,
                "signal" => msvcrt_signal,
                "sprintf" => msvcrt_sprintf,
                "strcspn" => msvcrt_strcspn,
                "vfprintf" => msvcrt_vfprintf,
                "vsprintf" => msvcrt_vsprintf,
                "vsprintf_s" => msvcrt_vsprintf_s,
                "wcschr" => msvcrt_wcschr,
            },
        )
    };
}

use crate::{
    abi::Win32Api,
    extended_abi::{ExtendedWin32Api, canonical_system_dll},
    system_abi::SystemWin32Api,
};

#[derive(Debug)]
pub enum Api {
    Core(Win32Api),
    Extended(ExtendedWin32Api),
    System(SystemWin32Api),
}

pub fn lookup(dll: &str, name: &str) -> Option<Api> {
    let canonical = canonical_system_dll(dll);
    let name = match (canonical.eq_ignore_ascii_case("kernel32"), name) {
        (true, "GetTempPath2W") => "GetTempPathW",
        (true, "GetFileInformationByHandleExW") => "GetFileInformationByHandleEx",
        (true, "SetFileInformationByHandleW") => "SetFileInformationByHandle",
        _ => name,
    };
    let win32_api = Win32Api::lookup(dll, name).or_else(|| match canonical {
        "kernel32" => Win32Api::lookup("kernel32.dll", name),
        "advapi32" => Win32Api::lookup("advapi32.dll", name),
        "user32" => Win32Api::lookup("user32.dll", name),
        "gdi32" => Win32Api::lookup("gdi32.dll", name),
        "ntdll" => Win32Api::lookup("ntdll.dll", name),
        "version" => Win32Api::lookup("version.dll", name),
        "bcrypt" => Win32Api::lookup("bcrypt.dll", name),
        "winmm" => Win32Api::lookup("winmm.dll", name),
        "setupapi" => Win32Api::lookup("setupapi.dll", name),
        "ole32" => Win32Api::lookup("ole32.dll", name),
        "shlwapi" => Win32Api::lookup("shlwapi.dll", name),
        _ => None,
    });
    if let Some(api) = win32_api {
        return Some(Api::Core(api));
    }
    let setup = canonical.eq_ignore_ascii_case("cfgmgr32");
    ExtendedWin32Api::lookup(dll, name)
        .or_else(|| {
            if setup {
                ExtendedWin32Api::lookup("setupapi.dll", name)
            } else {
                None
            }
        })
        .map(Api::Extended)
        .or_else(|| {
            SystemWin32Api::lookup(dll, name)
                .or_else(|| {
                    if setup {
                        SystemWin32Api::lookup("setupapi.dll", name)
                    } else {
                        None
                    }
                })
                .map(Api::System)
        })
}

pub fn forwarded_library(dll: &str, name: &str) -> Option<&'static str> {
    if !canonical_system_dll(dll).eq_ignore_ascii_case("ntdll") {
        return None;
    }
    match name {
        "memcmp" | "memcpy" | "memmove" | "memset" => Some("ucrtbase.dll"),
        "RtlAddFunctionTable"
        | "RtlDeleteFunctionTable"
        | "RtlCaptureStackBackTrace"
        | "RtlLookupFunctionEntry"
        | "RtlUnwindEx"
        | "RtlVirtualUnwind"
        | "RtlPcToFileHeader" => Some("kernel32.dll"),
        _ => None,
    }
}
