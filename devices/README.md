# 设备工程

[可选固件服务](crates/moteframe-services/README.md)提供裸机和 FreeRTOS 共用的硬件资源独占、内存日志、启动与错误诊断。根目录的 `make firmware-budget` 可离线对比四颗芯片的加载量和静态 RAM。

[兆讯 MH1902T 无蓝牙适配](firmware/mh1902t-bringup/README.md)提供 QFN68 / QFN88 引脚冲突检查、GPIO、UART0 和 TIMM0，可按需启用 [UART1 中断收发](firmware/mh1902t-bringup/README.md#uart1-中断收发)、[UART2 中断收发](firmware/mh1902t-bringup/README.md#uart2-中断收发)、I²C0、SPI0、PWM、看门狗和 ADC。裸机与 FreeRTOS 均可链接参考布局，并用独立 QEMU 镜像回放启动与中断。UART2 默认关闭，PC10 接收、PC15 发送。两版通过[离线回归与故障注入](firmware/mh1902t-bringup/README.md#uart2-离线验收)，均已实测 UART0 心跳。FreeRTOS 还分别通过 [UART1 冷启动与双向通信](firmware/mh1902t-bringup/README.md#uart1-实机验收)和 [UART2 在 JP4 上的双向通信](firmware/mh1902t-bringup/README.md#uart2-实机验收)验证。双路并发负载和恢复隔离仍待实测。

本目录包含 FR8029D 的 Rust 源码、板级适配和测试，以及 [FR8026D QFN32 的离线移植与构建入口](firmware/fr8026d-bringup/README.md)。FR8029D 固件直接引用仓库根目录的 MoteFrame crates，并使用独立的 Cargo 入口，目标为 Cortex-M33（`thumbv8m.main-none-eabi`）。[FR8029D 板级说明](firmware/fr8029d-bringup/README.md)

设备工作区包含可复用的 BLE 控制器接口 `ble-controller`、Host 适配 `ble-host-trouble`，以及 FR8029D 的芯片驱动和 EVB 板级配置。FreeRTOS 的静态任务和通知桥接由各固件通过 C 头文件接入。[多厂商硬件适配架构](../docs/architecture/hardware-support.md)

穿戴基础协议修订 2 的 App 与设备端实现位于 [moteframe-wearable-protocol](crates/moteframe-wearable-protocol/README.md)，包含逐连接认证、业务控制、历史与工厂数据传输和产品 OTA 授权入口。共用升级接收器位于 [moteframe-ota](crates/moteframe-ota/src/lib.rs)。其他产品可单独接入自己的 BLE 栈、存储和启动安装策略。

启用 `ble-host-trouble/smp` 的下游如需生成可解析私有地址（RPA），将旧调用
`irk.generate_resolvable_address(&mut rng)` 改为 `irk.generate_resolvable_address()`。
返回的六个字节可直接传给 `ble_host_trouble::host::prelude::BdAddr::new`。
主机测试使用操作系统随机源。裸机和 FreeRTOS 最终镜像须注册与 Host 同版本的
`embassy_crypto::rng_impl!` 驱动，并在首次生成地址或启动配对前用设备熵初始化。
FR8026D 维护镜像和 FR8029D 安全探针在启动 Host 前用芯片 TRNG 完成初始化。

从已发布的 TrouBLE 0.8.0 迁移到仓库锁定的 `91bb97c` 时，穷举匹配
`ConnectionEvent` 或 `GattConnectionEvent` 的代码需要为两个新事件补充分支。
此变化也适用于关闭 `smp` 的构建。以下是添加到原 `match` 中的两个分支。
使用普通连接时令 `E` 为 `ConnectionEvent`，使用 GATT 服务时令 `E` 为 `GattConnectionEvent`。

```rust
E::PhyUpdateFailed { status } => report_phy_failure(status.into_inner()),
E::ConnectionParamsUpdateFailed { status } => report_params_failure(status.into_inner()),
```

示例中的两个 `report_*` 函数由应用提供，接收控制器返回的 HCI 状态码。
PHY 更新失败时继续使用当前收发 PHY。连接参数更新失败时沿用当前间隔、外设延迟和监督超时。
分别收到 `PhyUpdated` 或 `ConnectionParamsUpdated` 后，再更新对应的本地状态。
可直接编译的两个穷举示例见[下游兼容性回归](crates/ble-host-trouble/tests/link_updates.rs)。

从仓库根目录运行主机测试。

```sh
cargo test --locked --manifest-path devices/Cargo.toml --workspace --all-features
cargo test --locked --manifest-path devices/firmware/fr8029d-bringup/Cargo.toml \
  --features ble-gatt-probe
```

2026-12-03 基于 `54e100d` 的 HCI 修订通过设备工作区 119 项默认配置测试和 244 项全特性测试。
新增的[控制器回归](crates/ble-controller/tests/hci.rs)验证了丢弃尚未轮询的 Reset 后广播仍然开启，
首次轮询时命令才读取控制器状态，以及不支持的同步和等时数据包在首次轮询时返回错误。
长包用例将本端发送上限设为 100 B / 2000 µs，接收上限设为 251 B / 2120 µs，
逐字节核对链路层请求先列接收参数、HCI 事件先列发送参数。分别对调两个报文的收发字段后，用例均按预期失败。
设备 CI 直接对 `ble-controller` 执行严格 Clippy，覆盖主机默认和全特性配置（含测试），以及 Cortex-M33 全特性库。
FR8026D 和 FR8029D 均完成裸机、FreeRTOS 的标准包和长包 SRAM 离线链接。

新机器先在联网时准备三份设备锁文件的依赖，随后可离线运行维护镜像回归。

```sh
for manifest in devices/Cargo.toml devices/firmware/fr8026d-bringup/Cargo.toml devices/firmware/fr8029d-bringup/Cargo.toml; do
  cargo fetch --locked --manifest-path "$manifest"
done
```

交叉编译使用仓库固定的 Rust 工具链。`ble-gatt-board` 构建裸机 SRAM 探针。`ble-gatt-freertos,ble-gatt-xip` 构建 FreeRTOS Flash 执行版。FreeRTOS 版需要 Clang 和上游 FreeRTOS-Kernel V11.2.0。已有内核检出可通过 `FREERTOS_KERNEL_DIR` 指定。直接使用下面的检出目录时，固件构建会自动找到内核。

```sh
rustup target add thumbv8m.main-none-eabi
cargo build --locked --release --manifest-path devices/firmware/fr8029d-bringup/Cargo.toml \
  --target thumbv8m.main-none-eabi --features ble-gatt-board --bin fr8029d-ble-adv
git clone --depth 1 --branch V11.2.0 https://github.com/FreeRTOS/FreeRTOS-Kernel.git \
  devices/target/fr8029d-freertos/kernel
cargo build --locked --release --manifest-path devices/firmware/fr8029d-bringup/Cargo.toml \
  --target thumbv8m.main-none-eabi --features ble-gatt-freertos,ble-gatt-xip --bin fr8029d-ble-adv
```

厂商固件、设备读回和试验原始记录由板卡维护者在本地保管。第一方源码使用仓库的 Apache-2.0 许可。[仓库许可证](../LICENSE) · [来源声明](../NOTICE.md)

后续按[事件驱动里程碑](docs/superpowers/plans/2026-11-25-fr8029d-event-driven-runtime.md)推进。FR8029D 下轮实机验收使用 Mac 蓝牙和 J-Link。
