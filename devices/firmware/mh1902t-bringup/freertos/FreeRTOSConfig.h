#ifndef MH1902T_MODEL_FREERTOS_CONFIG_H
#define MH1902T_MODEL_FREERTOS_CONFIG_H
#include <stdint.h>

#ifdef MH1902T_REFERENCE
uint32_t mh_core_clock_hz(void);
#define configCPU_CLOCK_HZ                   mh_core_clock_hz()
#else
#define configCPU_CLOCK_HZ                   25000000UL
#endif
#define configTICK_RATE_HZ                   1000U
#define configTICK_TYPE_WIDTH_IN_BITS        TICK_TYPE_WIDTH_32_BITS
#define configUSE_PREEMPTION                 1
#define configMAX_PRIORITIES                 2
#define configMINIMAL_STACK_SIZE             256U
#define configUSE_IDLE_HOOK                  1
#define configUSE_TICK_HOOK                  0
#define configUSE_TIMERS                     0
#define configUSE_TASK_NOTIFICATIONS         0
#define configSUPPORT_STATIC_ALLOCATION      1
#define configSUPPORT_DYNAMIC_ALLOCATION     0
#define configCHECK_FOR_STACK_OVERFLOW       2
#define INCLUDE_vTaskDelay                   1
#define configMAX_SYSCALL_INTERRUPT_PRIORITY 0x80U
#define configCHECK_HANDLER_INSTALLATION     1
#define vPortSVCHandler                      Svc
#define xPortPendSVHandler                   PendSv
#define xPortSysTickHandler                  SysTick

_Noreturn void KernelAssert(void);
#define configASSERT(condition) do { if (!(condition)) KernelAssert(); } while (0)
#endif
