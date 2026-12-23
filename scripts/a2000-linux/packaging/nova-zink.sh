# Route OpenGL / OpenGL ES / XWayland through Mesa Zink over Nova Vulkan
# (R615 Vulkan ICD or Mesa NVK), avoiding proprietary libGLX_nvidia / libEGL_nvidia.
export MESA_LOADER_DRIVER_OVERRIDE="${MESA_LOADER_DRIVER_OVERRIDE:-zink}"
export GALLIUM_DRIVER="${GALLIUM_DRIVER:-zink}"
export GBM_BACKEND="${GBM_BACKEND:-dri}"
export __GLX_VENDOR_LIBRARY_NAME="${__GLX_VENDOR_LIBRARY_NAME:-mesa}"
export __EGL_VENDOR_LIBRARY_FILENAMES="${__EGL_VENDOR_LIBRARY_FILENAMES:-/usr/share/glvnd/egl_vendor.d/50_mesa.json:/usr/share/glvnd/egl_vendor.d/10_nvidia.json}"
