# 富芮坤 FR802x、FR803x 型号能力表

核对基线为 MoteFrame `3331950`，日期为 2026-11-27。目录划分见[多厂商硬件适配架构](../../../docs/architecture/hardware-support.md)。

下表来自厂商《富芮坤 FR802X 简介》（2025-12）第 6 页选型表。表内七种料号均列出 8 Mbit Flash、2 路 I²C、2 路 SPI、1 路 I²S 和 BLE 5.3。RAM 按厂商 KB 口径，PSRAM 单列；外设数量是芯片资源，同时可用的组合取决于封装引脚复用。

| 型号 | 封装 | 主频 MHz | RAM KB / PSRAM MB | GPIO / UART | CAN | 型号证据与 Rust 板测 |
|---|---|---:|---|---|---|---|
| FR8022D | QFN32 | 96 | 64 / 无 | 18 / 3 | 无 | 选型表；待移植 |
| FR8023D | QFN48 | 96 | 64 / 无 | 34 / 4 | 无 | 选型表；待移植 |
| FR8026D | QFN32 | 144 | 96 / 无 | 18 / 3 | 1 | QFN32 参考设计；[裸机与 FreeRTOS SRAM 移植](../../firmware/fr8026d-bringup/README.md)，待首板验证 |
| FR8028D | QFN48 | 144 | 96 / 无 | 34 / 4 | 1 | 另有 EVB 手册与原理图；待移植 |
| FR8028DP | QFN48 | 144 | 96 / 2 | 34 / 4 | 1 | 选型表及屏显应用表；待移植 |
| FR8029D | QFN68 | 144 | 96 / 无 | 42 / 4 | 1 | FR8029D 固件目标已有板测，见[开发板实测状态](../../boards/fr8029d-evb/README.md)；实物封装后缀待核 |
| FR8029DP | QFN68 | 144 | 96 / 2 | 42 / 4 | 1 | [片内 SRAM 启动探针](../../firmware/fr8029dp-bringup/README.md)、[PSRAM QSPI1 后端](fr802x/fr8029dp/src/psram.rs)和[可选 BLE 1M 扫描与主动建链](../../firmware/fr8029dp-bringup/README.md#可选-ble-1m-主动建链)均可编译，待 DP 实机验收。 |
| FR8029DM | QFN68 | 待核 | 待核 | 待核 | 待核 | 有独立 QFN68 参考设计 V1.3；缺逐项选型数据及板测 |
| FR803x（具体料号待核） | 待核 | 待核 | 待核 | 待核 | 待核 | 联合参考手册 V1.5 覆盖该系列，本次取得的资料缺少 FR803x 分型号选型表、封装引脚表和板测记录 |

FR803x 移植的首个输入是具体订货料号、对应规格书及目标板原理图。依次核对 Flash/RAM 和启动入口、引脚与调试口、时钟中断、总线实例、无线控制器与 ROM 接口，逐项标记可复用或需新后端。仅凭联合手册中的寄存器章节，无法判断某一封装是否引出了该外设。

## 系列驱动与板测范围

| 层级 | 当前代码 | 依据及验证范围 |
|---|---|---|
| FR802x 系列 | [`fr802x-common`](fr802x/common/src/lib.rs) 的 I²C、SPI 主机、TRNG、工厂校准解析、GPIO、PMU、PWM、TIMER0、TouchKey、SARADC、QSPI、看门狗和 BLE 基带寄存器 | 联合参考手册 V1.5 和 SDK v0.3.6 的 FR802x 寄存器定义。FR8029D EVB 已完成自动板测，其他型号接入时需核对时钟、中断、封装引脚和对应寄存器。 |
| FR8029D 型号 | [`fr8029d-chip`](fr802x/fr8029d/src/lib.rs) 的射频、SARADC、QSPI 和 I²C0 | 射频校准、基带描述符、接收时序和 P25Q80 的约束沿用 FR8029D 实测配置。I²C0 依 SDK v0.3.6 对照寄存器及轮询次序，完成离线回归和两版构建，待接传感器做板测。 |
| FR8026D 型号 | [可选接口](fr802x/fr8026d/src/lib.rs)覆盖 QFN32 GPIO、PB4/PWM4、TouchKey、TIMER0、双 I²C、TRNG、工厂校准、SARADC、VBAT、BLE、P25Q80、启动看门狗及 A/B 升级 | QFN32 RD V1.1、引脚复用表、参考手册 V1.5 与 SDK v0.3.6。已按型号限定引脚、Flash 和射频前置条件。主机模型和 ARM 构建的覆盖范围及首板待测项见[FR8026D 固件说明](../../firmware/fr8026d-bringup/README.md#产品按需选用)。 |
| FR803x 系列 | 型号能力资料 | 具体订货料号与板测仍待补齐。 |

`fr802x-common` 默认不开启外设。产品通过型号或板级 crate 选择功能。TouchKey 自动引入 GPIO 和 PMU，PWM 引入 GPIO，I²C 引入 `moteframe-i2c`，SPI 主机引入 `moteframe-core` 的同步写入接口。FR8029D 的 MIC1 启用 SARADC 所需的 PMU，射频启用工厂校准解析，加密 BLE 启用 TRNG。FR8029D 型号和板级 crate 的默认功能保留原有公开接口，精简固件依赖时使用 `default-features = false`。FR8026D 可独立选择运行时和首板外设，见[镜像配置与大小](../../firmware/fr8026d-bringup/README.md#离线构建与验证)。

FR802x 的 I²C 事务、超时和总线恢复逻辑共用一份。FR8029D 保留 PA0/PA1 的现有入口。FR8026D QFN32 选用 PB0/PB1 和 PB2/PB3，两路按各自的时钟门、引脚组和控制器状态恢复。SDK v0.3.6 的 `fr802x.h` 将 I²C0、I²C1 分别映射到 `0x50030000`、`0x50130000`；联合手册 V1.5 第 9.4.1 节列出的基址与 SDK 不同。这两个地址及 PB 引脚复用列入 FR8026D 首板验证。 FR8029DP 可选 `i2c0`，对应 QFN68 参考图的 PA0/PA1 和 PB0/PB1 两组，具体路线由产品板决定。[DP 触控 I²C 适配与记录](../../firmware/fr8029dp-bringup/README.md#i2c0-和坐标映射)

## 核对资料

- 《富芮坤 FR802X 简介》（2025-12），第 6 页选型表、第 8 页 PSRAM 屏显型号。
- 《FR8029DM_QFN68_RD_V1.3》，用于核对 FR8029DM 封装。
- 《FR802x_FR803x 参考手册》V1.5（2026-06），用于核对系列外设章节。
