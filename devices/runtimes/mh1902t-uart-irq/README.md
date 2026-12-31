# MH1902T UART 中断层

`mh1902t-uart-irq` 为特权、单核、panic 终止的 `thumbv7m-none-eabi` 固件提供静态端口。
裸机和 FreeRTOS 使用同一个实现。只依赖[芯片驱动](../../chips/megahunt/mh1902t/src/peripherals/uart.rs)，
不分配堆内存，不安装向量，不调用内核。两路默认关闭。主机单测模拟中断控制器，固件的 `Port` 仅在 ARM 裸机目标导出。

## 接入

最终二进制按需选择普通依赖和同名特性。用可选依赖保证全部关闭时移除中断包。
同一芯片包需解析到同一来源和版本。只启用芯片特性不会给中断包增加另一路。
[合成消费者](../../../scripts/uart_probe.py)在独立工作区生成完整清单，使用自己的锁文件和链接策略。

| 特性 | 静态类型（`hw` 为 `mh1902t_chip::peripherals`） | 启动槽 | 应用入口 |
| --- | --- | --- | --- |
| `uart1` | `Port<hw::uart1::Channel, RX, TX>` | IRQ6 | `Uart1Irq` |
| `uart2` | `Port<hw::uart2::Channel, RX, TX>` | IRQ29 | `Uart2Irq` |

1. 按[启动包说明](../mh1902t-rt/README.md)选择对应槽位。最终固件定义每个入口一次。
   用 `PinPlan` 预留引脚，协调共享门控和寄存器访问。时钟、引脚、寄存器后端和异常处理策略均由应用提供。
2. 每路用一次 `unsafe { Port::new() }` 创建唯一静态实例。必须独占实例、外设、引脚和中断直到复位。
   完成 RAM 初始化后再访问端口。前台只允许一个执行者。寄存器后端须有界、不可阻塞、不可改变中断掩码或让出执行权。
   不可在 NMI 或 HardFault 中接管被打断的驱动操作。模拟专用的 `Observer` 默认为空。
3. 前台调用 `start`。RX、TX 容量按字节计。只收时 TX 取 0，先把发送引脚停放为输入，再调用 `start_rx_only`。
   包内负责本路 NVIC 屏蔽、优先级写入（编码 `0xc0`）、清待决、使能与读回。
   访问期间保存和恢复 PRIMASK，保留 BASEPRI。应用应限制每次复制量并评估最坏中断延迟。
4. [入口示例](../../../scripts/probes/uart-irq/main.rs)将每路异常转交对应的 `on_interrupt`。
   每次最多处理一个中断原因和一个 FIFO。前台用 `read`、`enqueue`、`tx_idle` 和 `expire_tx`。
   `Full` 拒绝整批写入，队列接受只代表入队。`counters` 在一次互斥访问中读取 TX 拒绝次数和 RX 软件队列溢出次数，
   两项独立饱和计数，线路错误另查 `fault`。应用定义物理发送期限、消息边界和超时后的重同步。

## 故障与退出

- `Error::Start` 分开报告首因和回滚后是否仍占用资源。重复启动保留当前端口，不动 NVIC。
  运行时返回 `Running`，故障或静默等待中返回 `RecoveryRequired`。使能读回失败返回 `Error::Nvic`，须隔离并复位。
- 线路或队列故障会屏蔽本路。读取 `fault`，记录首因、丢弃字节及发送不确定性，丢弃残帧，禁止自动重发。
  `begin_recovery` 后由应用等待足够的静默期。`finish_recovery` 再核对配置和线路空闲，成功后才恢复中断。
  恢复上限和时钟来源由应用决定。[参考策略](../../firmware/mh1902t-bringup/src/serial.rs)只尝试一次恢复。
- `disable` 只屏蔽本路，供启动前停放或终止时使用。`isolate` 终止使用并保留路由至复位。
  若终止异常抢占当前访问，先屏蔽该 IRQ，再返回 `Busy`，不二次借用驱动。此时清理不完整，禁止恢复执行。
  两路共享门控时按启动逆序隔离。提前释放引脚需要额外的对端停机协议，不属于静态端口接口。

## 离线验证

在仓库根执行，完整依赖见[独立消费者与迁移基线](../../../examples/external-mh1902t/README.md)。

```sh
cargo test --frozen --manifest-path devices/runtimes/Cargo.toml -p mh1902t-uart-irq --all-features
python3 -B -m scripts.uart_probe
python3 -B scripts/assurance.py device mh1902t
```

独立探针使用 QEMU 的 Cortex-M3 中断控制器和模拟串口寄存器。参考工程另验恢复、回滚和诊断。
实际电平、波形、中断延迟、栈水位与持续负载需单独上板验证。
