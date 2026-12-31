# Cortex-M3 静态任务运行时

`moteframe-runtime-freertos` 是设备侧 `no_std` 库，无第三方 Rust 依赖、堆、内核副本或中断入口。
当前支持单核 ARM_CM3、FreeRTOS-Kernel V11.2.0 和 32 位 tick。裸机不启用该依赖。
FR 系列沿用 CM33 非安全端口和原有适配。

## 最终固件负责的部分

1. 为固件的 `freertos` 特性选择本包作为普通依赖，选择
   [moteframe-firmware-build](../freertos/README.md) 作为构建依赖。统一来源、固定版本并提交产品自己的 Cargo.lock。
   准备只读 `FREERTOS_KERNEL_DIR`。Rust 锁文件不记录 C 内核内容。
2. 最终 [build.rs 示例](../../../scripts/probes/freertos-task/build.rs) 组合产品内存布局和
   [启动模板](../mh1902t-rt/README.md)，调用一次 `build_mh1902t`。启动入口、向量和链接脚本均由最终固件选择。
   ARM_CM3 端口独占 SVC、PendSV、SysTick。产品负责时钟、优先级分组、MSP 和外部 IRQ。
3. 自备 [FreeRTOSConfig.h](../../../scripts/probes/freertos-task/FreeRTOSConfig.h) 和
   [C 适配文件](../../../scripts/probes/freertos-task/policy.c)。启用静态分配、断言、处理器检查和延时，
   禁止动态分配和删除任务。提供空闲任务栈、TCB、溢出和终止策略。适配文件只包含一次以下桥接定义。

```c
#define MOTEFRAME_FREERTOS_RUNTIME 1
#include "moteframe_freertos.h"

extern void worker(void *);
MOTEFRAME_STATIC_TASK(worker, worker, NULL, 1, 256)
```

宏生成 `create_worker` 和永久独占的栈、TCB。深度以 32 位字计，至少为 64 字且不得低于
`configMINIMAL_STACK_SIZE`。静态下限不保证运行时余量。任务参数须在任务整个生命周期有效，
入口不能返回或展开。一个工厂只能绑定一个静态描述符，禁止另行调用工厂或复用存储。

## 调用约束

[完整 Rust 示例](../../../scripts/probes/freertos-task/main.rs)展示从复位到任务唤醒的流程。

- 在特权单核启动、可屏蔽中断关闭时调用一次 `Scheduler::claim`。逐一 `create` 静态任务，
  最后由 `start` 消耗启动权。丢弃对象不会释放启动权。重复创建返回 `AlreadyCreated`，原句柄不变。
  工厂返回空指针时，启动进入 `Quarantined`，不能重试或继续调度。创建失败或调度器返回时须终止或复位。
- 任务上下文使用 `ticks` 和 `delay`，差值按 32 位回绕计算。阻塞前退出临界区并恢复调度。
  通知需要 `configUSE_TASK_NOTIFICATIONS=1` 和 `INCLUDE_xTaskGetSchedulerState=1`。
  `take_notification` 独占槽 0，返回并清空累计次数。返回 0 表示超时，等待 0 tick 表示轮询。
  启用挂起时，最大等待值可能无限阻塞。
- 调度器运行后才允许在外部中断调用 `notify_from_isr`。桥先读 IPSR 和 NVIC 实际编码优先级，
  拒绝系统异常和数值小于 `configMAX_SYSCALL_INTERRUPT_PRIORITY` 的 IRQ。允许时给出一次计数通知，
  按内核唤醒结果请求切换。禁止累积到计数器回绕。端口断言和优先级分组仍须符合内核要求。

## 离线复验

从仓库根目录运行，需已准备内核、工具链和 QEMU。

```sh
cargo test --manifest-path devices/runtimes/Cargo.toml --frozen -p moteframe-runtime-freertos --release
python3 -B -m scripts.runtime_probe
```

宿主模拟覆盖重复申请、创建失败、未发布句柄和调度器异常返回。独立消费者在临时工作区冻结构建，
只使用三个公开包及自有配置。宿主复用参考工程的 ELF 读取与模拟器工具，固件不引用参考工程的内部源码。
MPS2-AN385 的 IRQ6 由模型挂起，仅验证通知和调度，不测试物理串口、外设时序或栈水位。
