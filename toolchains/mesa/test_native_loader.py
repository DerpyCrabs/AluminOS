import importlib.util
from pathlib import Path
import subprocess
import tempfile
import unittest

spec=importlib.util.spec_from_file_location('native_loader',Path(__file__).with_name('native_loader.py'))
loader=importlib.util.module_from_spec(spec);spec.loader.exec_module(loader)


class LoaderDispatch(unittest.TestCase):
    def test_each_object_routes_to_its_own_device(self):
        root=Path(__file__).resolve().parents[2]
        parent=root/'target/native-loader-tests';parent.mkdir(parents=True,exist_ok=True)
        with tempfile.TemporaryDirectory(dir=parent) as directory:
            d=Path(directory)
            commands=[]
            for name,kind,param in [('vkDeviceWaitIdle','VkDevice','device'),('vkQueueWaitIdle','VkQueue','queue')]:
                commands.append(f'<command><proto><type>VkResult</type> <name>{name}</name></proto><param><type>{kind}</type> <name>{param}</name></param></command>')
            (d/'vk.xml').write_text('<registry><commands>'+''.join(commands)+'</commands><feature api="vulkan" number="1.0"><require><command name="vkDeviceWaitIdle"/><command name="vkQueueWaitIdle"/></require></feature></registry>')
            (d/'loader.c').write_text(loader.generate(d/'vk.xml'))
            (d/'runtime.h').write_text('''#pragma once
#define VKAPI_ATTR
#define VKAPI_CALL
typedef void (*PFN_vkVoidFunction)(void);
typedef void *VkInstance;
typedef struct vk_device *VkDevice;
typedef struct vk_queue *VkQueue;
typedef int VkResult;
struct vk_device {struct {VkResult (*DeviceWaitIdle)(VkDevice);VkResult (*QueueWaitIdle)(VkQueue);} dispatch_table;int identity;};
struct vk_queue {struct {struct vk_device *device;} base;};
static inline struct vk_device *vk_device_from_handle(VkDevice d){return d;}
static inline struct vk_queue *vk_queue_from_handle(VkQueue q){return q;}
''')
            for header in ['vk_instance.h','vk_physical_device.h','vk_device.h','vk_queue.h','vk_command_buffer.h']:
                (d/header).write_text('#include "runtime.h"\n')
            (d/'test.c').write_text('''#include <assert.h>
#include "loader.c"
static int one(VkDevice d){assert(d->identity==1);return 11;}
static int two(VkDevice d){assert(d->identity==2);return 22;}
static int q_one(VkQueue q){assert(q->base.device->identity==1);return 33;}
static int q_two(VkQueue q){assert(q->base.device->identity==2);return 44;}
int main(void){
 struct vk_device a={{one,q_one},1},b={{two,q_two},2};
 struct vk_queue qa={{&a}},qb={{&b}};
 assert(vkDeviceWaitIdle(&a)==11);assert(vkDeviceWaitIdle(&b)==22);
 assert(vkQueueWaitIdle(&qb)==44);assert(vkQueueWaitIdle(&qa)==33);
 assert(vkDeviceWaitIdle(&a)==11);
}
''')
            subprocess.run(['cc','-std=c11','-Wall','-Wextra','-Werror','-I'+str(d),str(d/'test.c'),'-o',str(d/'test')],check=True)
            subprocess.run([str(d/'test')],check=True,timeout=5)


if __name__=='__main__':unittest.main()
