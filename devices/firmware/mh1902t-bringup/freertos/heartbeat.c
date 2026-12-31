#define MOTEFRAME_FREERTOS_RUNTIME 1
#include "moteframe_freertos.h"

static StackType_t idle_stack[configMINIMAL_STACK_SIZE] __attribute__((aligned(portBYTE_ALIGNMENT)));
static StackType_t heartbeat_stack[256] __attribute__((aligned(portBYTE_ALIGNMENT)));
static StaticTask_t idle_tcb, heartbeat_tcb;
extern void heartbeat(void *);
_Noreturn void StackOverflow(void);
_Noreturn void SchedulerError(void);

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
    StackOverflow();
}

void vApplicationIdleHook(void)
{
    __asm volatile ("wfi" ::: "memory");
}

_Noreturn void start_scheduler(void)
{
    const MoteframeFreeRtosTask task = {
        .name = "heartbeat",
        .priority = tskIDLE_PRIORITY + 1,
        .stack = heartbeat_stack,
        .stack_words = sizeof(heartbeat_stack) / sizeof(heartbeat_stack[0]),
        .storage = &heartbeat_tcb,
    };
    if (moteframe_freertos_create_task(&task, heartbeat, NULL) == NULL)
        SchedulerError();
    vTaskStartScheduler();
    SchedulerError();
}
