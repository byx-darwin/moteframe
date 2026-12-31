# MH1902T 启动包

`mh1902t-rt` 是[独立运行时工作区](../Cargo.toml)中的无依赖 `no_std` 库。
它提供编译期文本，供最终固件生成自己的启动代码和链接脚本。单独添加依赖不会安装中断处理器。
可移植库和芯片库不依赖这个工作区。FR 固件继续使用各自的启动入口和链接脚本。

## 最小接入

参考[独立样例清单](../../../examples/external-mh1902t/Cargo.toml)，把同一版本的包同时列入
普通依赖和构建依赖。启用样例的 `startup` 后执行以下步骤。

1. 最终固件的 [build.rs](../../../examples/external-mh1902t/build.rs) 核对目标
   `thumbv7m-none-eabi`，声明自己的 `IMAGE`、`RAM` 区域和 `__stack_bottom`。
   在策略文本后追加 `mh1902t_rt::LINKER_SCRIPT`，将结果写到 `OUT_DIR`，仅为目标二进制向 rust-lld
   传入 `-T` 和 `--nmagic`。后者防止 ELF 头在向量表之前另占装载段。链接后仍要核对各段的实际装载地址。
   模板从 RAM 末端推导 `__stack_top`，要求向量首地址 256 字节对齐、长度 196 字节，
   MSP 上下界 8 字节对齐且留出空间，静态 RAM 不侵入 MSP，复制和清零边界按字对齐。
2. 在[最终入口](../../../examples/external-mh1902t/src/standalone.rs)中只调用一次
   `global_asm!(mh1902t_rt::startup!(""), ...)`。用 `entry = sym` 绑定无参数、不返回的
   `extern "C"` 函数，将 `timer0`、`uart1`、`uart2` 分别绑定为 0 或 1 的常量。
   链接阶段不得再引入另一套启动文件。
3. 由最终固件单独提供 `HardFault`、`Unexpected`、`Svc`、`PendSv`、`SysTick`。
   启用相应槽位时还需提供下表的入口。处理器须使用正确的 Cortex-M 异常调用约定。
   其余外部中断均进入 `Unexpected`。示例只用可区分的停机处理器验证路由。

| 选择 | IRQ | 处理器 |
| --- | ---: | --- |
| `uart1` | 6 | `Uart1Irq` |
| `timer0` | 9 | `Timer0` |
| `startup!("", exti2)` | 15 | `Exti2Irq` |
| `uart2` | 29 | `Uart2Irq` |

单参数 `startup!` 仍将 IRQ15 指向 `Unexpected`。在原有启动汇编参数后加 `exti2` 才会绑定 GPIOC 的共享入口，缺少处理器时链接失败。
启用芯片库的 `edges` 不会自动更改向量、JTAG 或 NVIC。最终固件统一管理 IRQ15、其他 GPIOC 中断源和故障屏蔽，参见[边沿计数](../../firmware/mh1902t-bringup/README.md#pc0-与-pc1-边沿计数)。

## 移交约束

要求引导程序在特权线程模式移交，镜像和 RAM 可直接访问。复位路径屏蔽可配置中断、设置 MSP，
恢复 CONTROL 和 BASEPRI，停止 SysTick，清理 NVIC 使能与挂起位、系统挂起位和睡眠状态，设置 VTOR，
复制 `.data` 并清零 `.bss` 后调用入口。应用或调度器负责按时机开放中断、配置时钟、初始化外设。
NMI 和 HardFault 仍可能在 RAM 初始化前到达，处理器不得依赖已初始化的静态状态。

只有需要清理旧状态的固件才向 `startup!` 传入非空汇编片段。片段在设置 MSP 之后、切换 VTOR
之前执行，须保留值为零的 r2，不依赖栈或未初始化的静态量，只写自己拥有的对齐字。
[参考工程的片段](../../firmware/mh1902t-bringup/src/reference.s)保留外设和串口归属清理。
参考工程仍负责故障策略、串口状态、任务和 C 内核。16 向量的 QEMU 内核模型保留独立入口，
只复用 `SECTIONS` 和 `init_ram!`，自行检查模型向量长度。

## 仓库根目录离线复验

```sh
cargo clippy --frozen --manifest-path devices/runtimes/Cargo.toml --workspace --all-targets -- -D warnings
cargo build --frozen --manifest-path examples/external-mh1902t/Cargo.toml --release --target thumbv7m-none-eabi --features startup,uart1,uart2 --bin external-mh1902t-startup
python3 -B -m unittest scripts.tests.test_migration
```

完整[离线对照](../../../examples/external-mh1902t/README.md)还覆盖主机与目标依赖方向、
49 个向量槽、参考回放和故障注入。样例布局只用于链接验证，不能据此确定板型、可用空间或实机时序。
