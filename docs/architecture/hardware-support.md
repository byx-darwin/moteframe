# 多厂商硬件适配架构

MoteFrame 的目标是让同一套采集、配置保存和 BLE 应用可以适配不同厂商的主控。产品固件选择运行方式和功能，开发板描述实际接线，芯片后端提供硬件操作。FR8029D 已按下图装配 MIC1、QSPI 和射频驱动。

兆讯 [MH1902T](../../devices/firmware/mh1902t-bringup/README.md) 在 `devices/chips/megahunt/` 下维护封装、资源约束和寄存器事务。无蓝牙固件负责启动、寄存器访问和裸机或 FreeRTOS 调度。SDK 参考布局只做链接检查，QEMU 用独立的外设模型回放。实际板级目录待封装与原理图确认后再建。

FR8029DP 的新增工作按显示平台和 BLE 主模式分别规划，见 [FR8029DP 显示平台开发方案](fr8029dp-display-platform.md)。

```mermaid
flowchart TD
    App["产品固件：采集、配置、BLE、升级、可选 UI"]
    API["通用框架 crates/：I²C、存储、输入、显示等"]
    RT["运行时"]
    Bare["裸机事件循环"]
    Rtos["FreeRTOS 静态任务与通知"]
    Layout["产品分区与镜像预算"]
    Board["具体开发板：器件、供电、接线和引脚复用"]
    FR["Freqchip 具体料号与封装"]
    Other["其他厂商的具体芯片"]
    App --> API
    App --> RT
    RT --> Bare
    RT --> Rtos
    App --> Layout
    App --> Board
    Board -->|FR8029D EVB| FR
    Board -->|其他厂商开发板| Other
    FR --> FRDrv["已核对可共用的系列驱动及型号专用后端"]
    Other --> Drv["对应厂商的外设、启动和无线后端"]
```

| 职责 | 目录 | 换硬件时需要核对 |
|---|---|---|
| 通用接口与算法 | `crates/` | I²C 事务、配置双槽、输入和显示等接口能否由新后端实现 |
| 设备间复用组件 | `devices/crates/` | 选择可复用的 Host 或控制器；提供 HCI 的芯片可对接 Host，直接驱动射频的芯片需适配控制器后端 |
| 芯片支持 | `devices/chips/<厂商>/` | 具体料号、封装、外设实例、中断、ROM、射频校准和 Flash 控制 |
| 开发板 | `devices/boards/<板型>/` | 实装器件、引脚、供电、跳线和互斥资源；同芯片的不同 PCB 可分别登记 |
| FreeRTOS 共用桥接 | `devices/runtimes/freertos/` | 复用静态任务创建和通知。处理器端口、中断优先级和时钟由对应固件配置。 |
| 产品固件 | `devices/firmware/<固件>/` | 组合板级驱动、运行方式和服务；按 Flash 容量、擦除粒度及 ROM 约束核对应用、配置、升级暂存和搬运范围 |

### I²C 外设

板级装配传入总线和由引脚或 OTP 决定的 7 位地址。下列驱动均使用同一套同步事务接口，可供裸机循环或 FreeRTOS 任务调用。各产品负责供电顺序、转换等待、轴向映射和总线互斥。

| 器件 | 驱动接口与验收范围 |
|---|---|
| SC7A20 | 识别芯片并配置 25 Hz、±2 g；轮询就绪位，读取三轴原始计数和溢出标记。[源码](../../devices/crates/moteframe-sc7a20/src/lib.rs) |
| GX112S/D | 读取普通或扩展模式温度寄存器，返回单位为 1/16 °C 的有符号计数。上电后需等首次转换完成。[源码](../../devices/crates/moteframe-gx112/src/lib.rs) |
| SGM41562B | 在独占分配 `0x03` 的总线上通过特殊地址接口核对 ID、禁用充电并回读 CEB。可分别关闭并回读主机看门狗、读取供电与故障状态。读故障寄存器失败时保留先前取得的状态字节。[源码](../../devices/crates/moteframe-sgm41562/src/lib.rs) |

主机测试覆盖寄存器事务、数据解码和错误返回。实际地址应答、电气时序、采样精度以及禁充后的电流需在目标板上测量。

### 穿戴协议与固件升级

```mermaid
flowchart LR
    App["App"] -->|GATT| Bind["产品 BLE 适配"]
    Bind --> Proto["moteframe-wearable-protocol<br/>认证、命令与授权"]
    Proto -->|已授权的 OTA 请求| Engine["moteframe-ota<br/>传输、续传与完成确认"]
    Engine -->|限时执行，完成或稍后继续| Adapter["产品安装与存储适配"]
    Adapter --> FR["FR8029D · ROM 安装或 A/B"]
    Adapter -.-> Other["其他平台 · 对应的 Flash 和启动器"]
```

穿戴协议决定 App 能发送哪些请求、需要什么权限，以及如何解释回复。产品在每条连接上提供真实的加密状态、订阅状态、随机数和设备凭据。升级引擎维护传输进度，接受安装策略提供的校验和发布结果。等待存储或射频时间不足时，调用方保留当前请求并在下一次有时间时继续。另一颗芯片可以采用不同页大小、Flash 区域和启动方式，沿用相同的 App 命令。修订 2 的 App 只在 4 KiB 的整倍数处续传。若新平台最小擦除单元为 64 KiB，App 与产品须选择双方都支持的 64 KiB 边界；选错边界时接收器拒绝该请求并保留暂停状态。

接小页 Flash 时，将 `Receiver<M, I, PAGE, RETRY>` 的 `PAGE` 设为物理编程页，`RETRY` 设为该产品接受的最大 DATA 净载荷。接收器可跨多个可用时间窗口写完同一条请求；最后一页完成后才向 App 应答。能够在一次可用窗口内处理最坏情况整包的产品可选 `RETRY=0`。整包时间预算需计入末页填充、跨页编程和相应擦除。

裸机和 FreeRTOS 可共用板级驱动及 GATT 服务，各自接入唤醒与超时等待。FR8029D 的 `0x40000`、`0x41000` 配置槽属于当前 1 MiB 产品布局。现有实现见 [FR8029D 固件和 BLE 架构](../../devices/firmware/fr8029d-bringup/README.md#fr8029d-的-ble-架构)。

## 首个参考实现

移植先查[富芮坤型号能力表](../../devices/chips/freqchip/README.md)，再查[FR8029D 板载功能、实测状态和验收计划](../../devices/boards/fr8029d-evb/README.md)。接入其他厂商时，在对应厂商目录登记料号能力，按实际板型登记资源与验证结果，再由产品固件选用。

MIC1 由 FR8029D 的 SARADC 驱动、EVB 板级配置和固件采集会话组成。固件组装 GATT 回调，裸机和 FreeRTOS 共用这套采集会话。QSPI0 的物理擦写、控制器校验和保护恢复归芯片层。配置 A/B、FlashEnv 和 OTA 范围由固件决定。

FR802x 系列层提供 TIMER0、PMU、两路 I²C 的事务和总线恢复、TRNG 及工厂校准记录解析。型号层选择封装可用的引脚。产品在板级装配时选择总线和外设地址，需要访问保留地址 `0x03` 的器件须显式使用特殊地址接口。FR8026D 的[裸机和 FreeRTOS 启动探针](../../devices/firmware/fr8026d-bringup/README.md)共用同一芯片入口。

FR8029D 型号层负责出厂校准、基带时钟、交换 RAM 描述符和时隙操作。固件设置中断优先级，决定广播与连接事件的时机，并选择裸机睡眠或 FreeRTOS 任务通知。[富芮坤系列与型号代码](../../devices/chips/freqchip/README.md#系列驱动与板测范围) · [实施顺序与验收](../../devices/boards/fr8029d-evb/README.md#实施顺序与验收)。
