// Keep INITGUID local to this translation unit. Other SDK includes only
// declare property keys. Named functions make the linker pull this object.
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <initguid.h>
#include <devpkey.h>

extern "C" const DEVPROPKEY* ms_instance_key() noexcept { return &DEVPKEY_Device_InstanceId; }
extern "C" const DEVPROPKEY* ms_container_key() noexcept { return &DEVPKEY_Device_ContainerId; }
