#ifndef MOTEFRAME_FREERTOS_H
#define MOTEFRAME_FREERTOS_H

#include "FreeRTOS.h"
#include "task.h"

#if configSUPPORT_STATIC_ALLOCATION == 1

/* The firmware owns this task's stack and control block for its entire life. */
typedef struct {
    const char *name;
    UBaseType_t priority;
    StackType_t *stack;
    configSTACK_DEPTH_TYPE stack_words;
    StaticTask_t *storage;
} MoteframeFreeRtosTask;

static inline TaskHandle_t moteframe_freertos_create_task(
    const MoteframeFreeRtosTask *task, TaskFunction_t entry, void *argument)
{
    return xTaskCreateStatic(entry, task->name, task->stack_words, argument,
                             task->priority, task->stack, task->storage);
}

#endif

#if configUSE_TASK_NOTIFICATIONS

/* The caller must provide a live task and an IRQ priority allowed by the port. */
static inline void moteframe_freertos_notify_from_isr(TaskHandle_t task)
{
    BaseType_t woken = pdFALSE;
    vTaskNotifyGiveFromISR(task, &woken);
    portYIELD_FROM_ISR(woken);
}

/* Uses the calling task's default notification slot. */
static inline void moteframe_freertos_wait_notification(void)
{
    (void)ulTaskNotifyTake(pdTRUE, portMAX_DELAY);
}

#endif

/* Opt in from the firmware's single ARM_CM3 adapter, never from a kernel header. */
#if defined(MOTEFRAME_FREERTOS_RUNTIME)
#if !defined(__ARM_ARCH_7M__) || configNUMBER_OF_CORES != 1
#error "single-core Cortex-M3 runtime required"
#endif
#if configSUPPORT_STATIC_ALLOCATION != 1 || configSUPPORT_DYNAMIC_ALLOCATION || INCLUDE_vTaskDelete
#error "permanent static tasks required"
#endif
#if !INCLUDE_vTaskDelay || !configASSERT_DEFINED || !configCHECK_HANDLER_INSTALLATION
#error "delay and checked exception handlers required"
#endif
_Static_assert(sizeof(TickType_t) == sizeof(uint32_t), "32-bit ticks required");
_Static_assert(sizeof(StackType_t) == 4, "32-bit stack words required");

/* Each invocation defines one factory and one permanent pair of storage objects.
 * entry and argument must remain valid until reset. Depth is in stack words. */
#define MOTEFRAME_STATIC_TASK(id, entry, argument, level, depth)                              \
    _Static_assert((level) >= 0 && (level) < configMAX_PRIORITIES, "invalid task priority"); \
    _Static_assert((depth) >= configMINIMAL_STACK_SIZE && (depth) >= 64 &&                   \
                   (configSTACK_DEPTH_TYPE)(depth) == (depth), "invalid stack depth");       \
    static StackType_t id##_stack[depth] __attribute__((aligned(portBYTE_ALIGNMENT)));       \
    static StaticTask_t id##_tcb;                                                            \
    void *create_##id(void)                                                                  \
    {                                                                                        \
        return moteframe_freertos_create_task(                                              \
            &(const MoteframeFreeRtosTask){ #id, level, id##_stack, depth, &id##_tcb },      \
            entry, argument);                                                                \
    }

#if configUSE_TASK_NOTIFICATIONS
#if !INCLUDE_xTaskGetSchedulerState
#error "scheduler state required for task notifications"
#endif
_Static_assert(configMAX_SYSCALL_INTERRUPT_PRIORITY > 0 && configMAX_SYSCALL_INTERRUPT_PRIORITY <= 255,
               "invalid interrupt priority threshold");

uint32_t moteframe_take_notification(uint32_t timeout_ticks)
{
    return ulTaskNotifyTake(pdTRUE, timeout_ticks);
}

uint32_t moteframe_give_from_isr(void *handle)
{
    uint32_t exception;
    __asm volatile ("mrs %0, ipsr" : "=r" (exception));
    /* Read the actual encoded priority, not an unshifted caller-provided number.
     * The port's own configASSERT additionally checks priority grouping. */
    const volatile uint8_t *priorities = (const volatile uint8_t *)0xe000e400UL;
    if (exception < 16 || exception >= 256 ||
        priorities[exception - 16] < configMAX_SYSCALL_INTERRUPT_PRIORITY ||
        xTaskGetSchedulerState() == taskSCHEDULER_NOT_STARTED)
        return 0;
    moteframe_freertos_notify_from_isr(handle);
    return 1;
}
#endif
#endif
#endif
