#include "moteframe_freertos.h"

StackType_t fr26_idle_stack[configMINIMAL_STACK_SIZE] __attribute__((aligned(portBYTE_ALIGNMENT)));
StackType_t fr26_heartbeat_stack[256] __attribute__((aligned(portBYTE_ALIGNMENT)));
static StaticTask_t idle_tcb, heartbeat_tcb;
extern void fr26_heartbeat_task(void *);

void vApplicationGetIdleTaskMemory(StaticTask_t **tcb, StackType_t **stack,
                                  configSTACK_DEPTH_TYPE *depth)
{
    *tcb = &idle_tcb;
    *stack = fr26_idle_stack;
    *depth = configMINIMAL_STACK_SIZE;
}

void vApplicationStackOverflowHook(TaskHandle_t task, char *name)
{
    (void)task;
    (void)name;
    fr26_fail(0xb004);
}

_Noreturn void fr26_start_scheduler(void)
{
    const MoteframeFreeRtosTask heartbeat = {
        .name = "heartbeat",
        .priority = tskIDLE_PRIORITY + 1,
        .stack = fr26_heartbeat_stack,
        .stack_words = sizeof(fr26_heartbeat_stack) / sizeof(fr26_heartbeat_stack[0]),
        .storage = &heartbeat_tcb,
    };
    if (moteframe_freertos_create_task(&heartbeat, fr26_heartbeat_task, NULL) == NULL)
        fr26_fail(0xb005);
    vTaskStartScheduler();
    fr26_fail(0xb006);
}
