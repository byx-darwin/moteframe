#include <stdbool.h>
#include "moteframe_freertos.h"

static StackType_t idle_stack[configMINIMAL_STACK_SIZE] __attribute__((aligned(portBYTE_ALIGNMENT)));
#ifndef FR29DP_HEARTBEAT_STACK_WORDS
#define FR29DP_HEARTBEAT_STACK_WORDS 256U
#endif
static StackType_t heartbeat_stack[FR29DP_HEARTBEAT_STACK_WORDS]
    __attribute__((aligned(portBYTE_ALIGNMENT)));
static StaticTask_t idle_tcb;
static StaticTask_t heartbeat_tcb;
extern void fr29dp_heartbeat_task(void *);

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
    fr29dp_fail(0x104);
}

uint32_t fr29dp_stack_remaining(bool idle)
{
    TaskHandle_t task = idle ? xTaskGetIdleTaskHandle() : NULL;
    return uxTaskGetStackHighWaterMark2(task) * sizeof(StackType_t);
}

_Noreturn void fr29dp_start_scheduler(void)
{
    const MoteframeFreeRtosTask heartbeat = {
        .name = "heartbeat",
        .priority = tskIDLE_PRIORITY + 1,
        .stack = heartbeat_stack,
        .stack_words = sizeof(heartbeat_stack) / sizeof(heartbeat_stack[0]),
        .storage = &heartbeat_tcb,
    };
    if (moteframe_freertos_create_task(&heartbeat, fr29dp_heartbeat_task, NULL) == NULL)
        fr29dp_fail(0x105);
    vTaskStartScheduler();
    fr29dp_fail(0x106);
}
