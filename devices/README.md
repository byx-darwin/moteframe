# 设备工程

本目录包含 FR8029D 的 Rust 源码、板级适配和测试，以及 [FR8026D QFN32 的离线移植与构建入口](firmware/fr8026d-bringup/README.md)。FR8029D 固件直接引用仓库根目录的 MoteFrame crates，并使用独立的 Cargo 入口，目标为 Cortex-M33（`thumbv8m.main-none-eabi`）。[FR8029D 板级说明](firmware/fr8029d-bringup/README.md)

设备工作区包含可复用的 BLE 控制器接口 `ble-controller`、Host 适配 `ble-host-trouble`，以及 FR8029D 的芯片驱动和 EVB 板级配置。FreeRTOS 的静态任务和通知桥接由各固件通过 C 头文件接入。[多厂商硬件适配架构](../docs/architecture/hardware-support.md)

穿戴基础协议修订 2 的 App 与设备端实现位于 [moteframe-wearable-protocol](crates/moteframe-wearable-protocol/README.md)，包含逐连接认证、业务控制、历史与工厂数据传输和产品 OTA 授权入口。共用升级接收器位于 [moteframe-ota](crates/moteframe-ota/src/lib.rs)。其他产品可单独接入自己的 BLE 栈、存储和启动安装策略。

启用 `ble-host-trouble/smp` 的下游如需生成可解析私有地址（RPA），将旧调用
`irk.generate_resolvable_address(&mut rng)` 改为 `irk.generate_resolvable_address()`。
返回的六个字节可直接传给 `ble_host_trouble::host::prelude::BdAddr::new`。
主机测试使用操作系统随机源。裸机和 FreeRTOS 最终镜像须注册与 Host 同版本的
`embassy_crypto::rng_impl!` 驱动，并在首次生成地址或启动配对前用设备熵初始化。
FR8026D 维护镜像和 FR8029D 安全探针在启动 Host 前用芯片 TRNG 完成初始化。

从仓库根目录运行主机测试。

```sh
cargo test --locked --manifest-path devices/Cargo.toml --workspace --all-features
cargo test --locked --manifest-path devices/firmware/fr8029d-bringup/Cargo.toml \
  --features ble-gatt-probe
```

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
