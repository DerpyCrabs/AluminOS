/* SPDX-License-Identifier: MIT */
/* Calls extracted production destructors and retirement, never a model of them. */
struct reclaim_fixture {
   struct queued_fixture queue;
   unsigned calls;
   bool fail;
   bool ids[128];
};
static VkResult reclaim_free(void *owner,uint64_t id)
{
   struct reclaim_fixture *f=owner;
   assert(mtx_trylock(&f->queue.device.queue_mutex)!=thrd_success);
   assert(!f->queue.device.pending_length);
   assert(id>0 && id<128 && !f->ids[id]);
   f->ids[id]=true;f->calls++;
   return f->fail ? VK_ERROR_DEVICE_LOST : VK_SUCCESS;
}
static struct nvkmd_mem *reclaim_memory(struct native_device *d,uint64_t id)
{
   static const struct nvkmd_mem_ops ops={.free=free_memory};
   struct native_memory *m=calloc(1,sizeof(*m));assert(m);
   nvkmd_mem_init(&d->base,&m->base,&ops,NVKMD_MEM_GART,4096,4096);
   m->allocation=(struct aluminos_nvk_memory){.id=id,.size=4096};
   list_addtail(&m->base.link,&d->base.mems);
   return &m->base;
}
static void reclaim_pending(struct native_device *d,struct nvkmd_mem *mem)
{
   struct nvkmd_mem **refs=malloc(sizeof(*refs));assert(refs);
   refs[0]=nvkmd_mem_ref(mem);
   d->pending[0]=(struct native_pending){.serial=1,.cookie=1,.refs=refs,.count=1};
   d->pending_length=1;d->last_serial=1;
}
static void qualify_reclaim_pressure(void)
{
   static const struct aluminos_nvk_completion_event event={
      .snapshot=queued_epoch,.wait=queued_wait,.notify=queued_notify};
   for (unsigned bytes=0;bytes<2;bytes++) {
      struct reclaim_fixture f={0};
      struct native_device *d=&f.queue.device;
      assert(mtx_init(&d->queue_mutex,mtx_plain)==thrd_success);
      list_inithead(&d->base.mems);d->owner=&f;d->irq_started=true;
      d->callbacks.execute_progress=queued_progress;d->callbacks.free=reclaim_free;
      d->event=d->irq_event=(struct aluminos_nvk_event_handle){&f,&event};
      f.queue.accepted=1;
      struct nvkmd_mem *held=reclaim_memory(d,100);
      reclaim_pending(d,held);nvkmd_mem_unref(held);
      unsigned before=bytes ? 1 : NATIVE_GARBAGE_COUNT-1;
      for (unsigned i=1;i<=before;i++) {
         struct nvkmd_mem *m=reclaim_memory(d,i);
         if(bytes) memory(m)->allocation.size=NATIVE_GARBAGE_BYTES-1;
         nvkmd_mem_unref(m);
      }
      assert(!reclaim_pressure(d));
      /* Below either threshold, unrelated execution remains admissible. */
      assert(enter_execution(d,false)==VK_SUCCESS);
      assert(d->pending_length==1 && !f.calls && !f.queue.polls);
      unlock_queue(d);
      struct nvkmd_mem *last=reclaim_memory(d,before+1);
      if(bytes) memory(last)->allocation.size=1;
      nvkmd_mem_unref(last);
      assert(reclaim_pressure(d));
      assert(bytes ? d->garbage_bytes==NATIVE_GARBAGE_BYTES :
                     d->garbage_count==NATIVE_GARBAGE_COUNT);
      /* At the threshold admission waits for VM idle, then reclaims before
       * returning a queue slot; the fake event completes the pending receipt. */
      assert(enter_execution(d,false)==VK_SUCCESS);
      assert(f.queue.waits==1 && f.queue.wait_unlocked);
      assert(!d->pending_length && !d->garbage_count && !d->garbage_bytes);
      assert(f.calls==before+2 && list_is_empty(&d->base.mems));
      unlock_queue(d);mtx_destroy(&d->queue_mutex);
   }
}
static VkResult slab_allocate_oom(void *owner,uint64_t size,uint64_t alignment,struct aluminos_nvk_memory *out)
{
   struct reclaim_fixture *f=owner;f->calls++;
   if (size>4096) return VK_ERROR_OUT_OF_DEVICE_MEMORY;
   *out=(struct aluminos_nvk_memory){.id=1,.size=size,.va=0x100000,.cpu=(void *)(uintptr_t)0x200000};
   return VK_SUCCESS;
}
static void qualify_slab_allocation(void)
{
   struct native_device d={0};
   assert(mtx_init(&d.queue_mutex,mtx_plain)==thrd_success);
   list_inithead(&d.base.mems);
   struct native_slab *s=&d.slabs[0];
   s->allocation=(struct aluminos_nvk_memory){.id=7,.va=0x100000,.size=NATIVE_SLAB_PAGES*4096ull,.cpu=(void *)(uintptr_t)0x200000};
   s->flags=s->request=NVKMD_MEM_GART|NVKMD_MEM_CAN_MAP;
   d.pending_length=1; /* No progress callback: a hit must not poll/drain. */
   struct nvkmd_mem *a=NULL,*b=NULL;
   assert(allocate_memory(&d.base,NULL,4097,8192,s->request,&a)==VK_SUCCESS);
   assert(allocate_memory(&d.base,NULL,4096,16384,s->request,&b)==VK_SUCCESS);
   list_addtail(&a->link,&d.base.mems);list_addtail(&b->link,&d.base.mems);
   assert(a->va->addr%8192==0 && b->va->addr%16384==0);
   assert(a->va->addr+a->size_B<=b->va->addr);
   assert(memory(b)->allocation.id==7 && memory(b)->slab_offset==b->va->addr-s->allocation.va);
   assert((uintptr_t)memory(b)->allocation.cpu==(uintptr_t)s->allocation.cpu+memory(b)->slab_offset);
   nvkmd_mem_ref(a);nvkmd_mem_unref(a);assert(!d.garbage);
   nvkmd_mem_unref(a);nvkmd_mem_unref(b);
   assert(d.garbage_count==2 && s->used[0]);
   d.pending_length=0;lock_queue(&d);assert(reclaim_locked(&d)==VK_SUCCESS);unlock_queue(&d);
   assert(!s->used[0]);
   assert(allocate_memory(&d.base,NULL,4096,4096,s->request,&a)==VK_SUCCESS);
   assert(a->va->addr==s->allocation.va);
   list_addtail(&a->link,&d.base.mems);nvkmd_mem_unref(a);
   d.lost=true;lock_queue(&d);assert(reclaim_locked(&d)==VK_ERROR_DEVICE_LOST);unlock_queue(&d);
   assert(s->used[0]); /* Loss cannot publish reusable storage. */
   lock_queue(&d);release_slabs_locked(&d);unlock_queue(&d);
   assert(!s->allocation.id);
   assert(allocate_memory(&d.base,NULL,4096,3,s->request,&a)==VK_ERROR_OUT_OF_DEVICE_MEMORY && !a);
   assert(allocate_memory(&d.base,NULL,4096,4096,s->request,&a)==VK_ERROR_DEVICE_LOST && !a);
   mtx_destroy(&d.queue_mutex);
   struct reclaim_fixture f={0};
   struct native_device *q=&f.queue.device;
   assert(mtx_init(&q->queue_mutex,mtx_plain)==thrd_success);list_inithead(&q->base.mems);
   q->owner=&f;q->base.va_start=4096;q->base.va_end=UINT64_MAX;
   q->callbacks.allocate=slab_allocate_oom;q->callbacks.free=reclaim_free;
   assert(allocate_memory(&q->base,NULL,4096,4096,NVKMD_MEM_GART,&a)==VK_SUCCESS);
   assert(f.calls==2 && !memory(a)->slab); /* Large reserve failure permits small allocation. */
   list_addtail(&a->link,&q->base.mems);f.calls=0;nvkmd_mem_unref(a);assert(f.calls==1);
   q->slabs[0].allocation.id=2;
   lock_queue(q);release_slabs_locked(q);release_slabs_locked(q);unlock_queue(q);
   assert(f.calls==2 && f.ids[2]);mtx_destroy(&q->queue_mutex);
}
static void qualify_deferred_reclaim(void)
{
   qualify_reclaim_pressure();
   qualify_slab_allocation();
   /* A child can lose its last direct reference while indirect GPU readers
    * remain. Only the existing global idle reclaim publishes its range. */
   {
      struct reclaim_fixture f={0};
      struct native_device *d=&f.queue.device;
      assert(mtx_init(&d->queue_mutex,mtx_plain)==thrd_success);
      list_inithead(&d->base.mems);d->owner=&f;d->irq_started=true;
      static const struct aluminos_nvk_completion_event wake={
         .snapshot=queued_epoch,.wait=queued_wait,.notify=queued_notify};
      d->irq_event=(struct aluminos_nvk_event_handle){&f,&wake};
      struct nvkmd_mem *child=reclaim_memory(d,1);
      memory(child)->slab=&d->slabs[0];
      d->slabs[0].used[0]=true;
      nvkmd_mem_unref(child);
      assert(d->slabs[0].used[0] && d->garbage_count==1 && !f.calls);
      lock_queue(d);
      assert(reclaim_locked(d)==VK_SUCCESS);
      assert(!d->slabs[0].used[0] && !f.calls);
      unlock_queue(d);mtx_destroy(&d->queue_mutex);
   }

   static const struct aluminos_nvk_completion_event event={
      .snapshot=queued_epoch,.wait=queued_wait,.notify=queued_notify};
   /* Retirement, failed physical free, and loss while references remain. */
   for (unsigned mode=0;mode<3;mode++) {
      struct reclaim_fixture f={0};
      struct native_device *d=&f.queue.device;
      assert(mtx_init(&d->queue_mutex,mtx_plain)==thrd_success);
      list_inithead(&d->base.mems);
      d->owner=&f;d->irq_started=true;
      d->callbacks.execute_progress=queued_progress;d->callbacks.free=reclaim_free;
      d->irq_event=(struct aluminos_nvk_event_handle){&f,&event};
      d->event=(struct aluminos_nvk_event_handle){&f,&event};
      f.queue.accepted=1;f.queue.separate_ready=true;f.queue.engine_ready=1;
      struct nvkmd_mem *held=reclaim_memory(d,1);
      reclaim_pending(d,held);nvkmd_mem_unref(held);
      /* This final unref must return without waiting on the unrelated receipt. */
      nvkmd_mem_unref(reclaim_memory(d,2));
      assert(f.calls==0 && d->garbage_count==1 && d->pending_length==1);
      assert(f.queue.epoch==1 && list_is_empty(&d->base.mems)==false);
      assert(service_retirement(d));
      /* Engine readiness publishes the serial but never frees backing. */
      assert(d->ready_serial==1 && d->completed_serial==0);
      assert(f.calls==0 && d->garbage_count==1 && held->refcnt==1);
      if (mode==2) {
         f.queue.fail_poll=true;
         /* Loss drains retained refs and wrappers, with no physical free. */
         assert(enter_idle(d)==VK_ERROR_DEVICE_LOST);
      } else {
         f.queue.ready=1;f.fail=mode==1;
         uint64_t epoch=f.queue.epoch;
         assert(!service_retirement(d));
         /* Readiness was already published: release_refs wakes slot waiters,
          * then final free wakes the independently retained IRQ worker. */
         assert(f.queue.epoch==epoch+2);
      }
      assert(!d->pending_length && !d->garbage && !d->garbage_count && !d->garbage_bytes);
      assert(list_is_empty(&d->base.mems));
      assert(f.calls==(mode==0 ? 2u : mode==1 ? 1u : 0u));
      unsigned calls=f.calls;
      nvkmd_mem_unref(reclaim_memory(d,3));
      assert(!service_retirement(d));
      assert(f.calls==calls+(mode==0 ? 1u : 0u));
      assert(!service_retirement(d)); /* Repeated observation cannot double-free. */
      assert(f.calls==calls+(mode==0 ? 1u : 0u));
      mtx_destroy(&d->queue_mutex);
   }
}
