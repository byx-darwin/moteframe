#define MOTEFRAME_FREERTOS_RUNTIME 1
#include "moteframe_freertos.h"

extern void worker(void *);
/* Keep the common name "task" to catch a factory shadowing its argument. */
static uint32_t task;
static void checked_worker(void *argument)
{
    if (argument != &task)
        KernelAssert();
    worker(NULL);
}
MOTEFRAME_STATIC_TASK(worker, checked_worker, (void *)&task, 1, 256)

static StackType_t idle_stack[configMINIMAL_STACK_SIZE] __attribute__((aligned(portBYTE_ALIGNMENT)));
static StaticTask_t idle_tcb;

void vApplicationGetIdleTaskMemory(StaticTask_t **tcb, StackType_t **stack,
                                   configSTACK_DEPTH_TYPE *depth)
{
    *tcb = &idle_tcb;
    *stack = idle_stack;
    *depth = configMINIMAL_STACK_SIZE;
}

void vApplicationStackOverflowHook(TaskHandle_t task, char *name)
{
    (void)task;
    (void)name;
    KernelAssert();
}
