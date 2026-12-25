# 可选固件服务

四个参考固件通过各自的 Cargo feature 接入同一份 `no_std` 实现。无需堆、额外任务或 OS 回调，目标须支持 8 位、32 位和指针宽度的原子比较交换。三个开关默认关闭，可单选或组合。资源预算由主机按需运行，固件中没有预算检查代码。

| 开关 | 接口 | 边界 |
| --- | --- | --- |
| `resources` | `resources::Map`、`Lease` | 每个域 32 位，观察与控制均独占。重叠权限按只读处理，未列出的位拒绝访问。 |
| `logging` | `logging::Log<N>`、`BOOT.recent(age)`、`BOOT.lost()` | 按等级和模块过滤，满时覆盖最旧项，遇到其他写入者立即放弃。仅 RAM，无自动串口、BLE 或 Flash 输出。 |
| `diagnostics` | `BOOT.snapshot()` | 启动进度、首次和最近错误码、饱和计数。检查 `failed()` 优先于进度。 |

## 接入与失败处理

由板级代码为同一控制器、引脚别名和互斥路由分配相同的位。各调用方必须共享同一个静态 `Map`。
改时钟或复用前一次申请完整集合。申请失败不得继续操作，已有的芯片和引脚检查仍须执行。
参考启动入口把所选资源持有至复位。需要轮流使用总线的调用方应保留令牌，按以下方式结束操作。

```rust
use moteframe_services::resources::{Completion, Error, Lease, Map};

static BUS: Map = Map::new(0b100, 0b011);
fn acquire() -> Result<Lease<'static>, Error> {
    BUS.claim(0b100, 0b011)
}

fn close(lease: Lease<'_>, idle_verified: bool) -> Result<(), Lease<'_>> {
    lease.release(if idle_verified { Completion::Idle } else { Completion::Uncertain })
}
```

只有确认硬件闲置、回调结束、引脚恢复后才能传入 `Idle`。超时或清理不确定时，返回的令牌失去读写权限，仍占用全部资源。显式恢复后才能用该令牌释放。丢弃令牌不会自动解锁，也不会重试写入。独立的映射表、直接寄存器访问及另一颗处理器不会被此接口拦截。

启动时调用 `BOOT.start()`，进入前台或首任务时调用 `ready()`，错误调用 `fail(code)`。进度 0/1/2 表示未开始、启动中、进入前台。首错在本次启动内保留，0 错误码转为 `u32::MAX`。快照按字段原子读取，多字段一致性需要先暂停生产者。
启动日志保留最近四条，模块 0 的 Info 事件 1/2 对应上述进度，Error 事件使用错误码，超出 16 位记为 `0xffff`。年龄 0 为最新记录。覆盖和写冲突均计入丢失数。业务可自建 `Log<N>`，按 `Outcome` 处理丢失。仅记录公开数字编号，禁止写入地址、凭据和原始报文。复位后不保留日志。

## 离线复现

从仓库根运行，先按[设备工程](../../README.md)备好锁定依赖、ARM Clang、Rust 1.100.1 的两个 ARM 目标、干净的 FreeRTOS-Kernel V11.2.0（`0adc196d4bd52a2d91102b525b0aafc1e14a2386`）。预算脚本使用装有 pyelftools 0.32 的 Python 3。

```sh
cargo test --manifest-path devices/Cargo.toml --frozen -p moteframe-services --all-features
python3 -B -m unittest scripts.tests.test_firmware_budget
export FREERTOS_KERNEL_DIR="$PWD/devices/target/fr8029d-freertos/kernel"
cargo build --manifest-path devices/firmware/fr8026d-bringup/Cargo.toml --frozen \
  --target thumbv8m.main-none-eabi --release --no-default-features \
  --bin fr8026d-bare --features resources,logging,diagnostics
make firmware-budget PYTHON=python3
# 只构建一个芯片的十个配置
python3 -B devices/scripts/firmware_budget.py --chip mh1902t
```

[预算工具](../../scripts/firmware_budget.py)在临时目标目录内逐个链接，输出 JSON 到标准输出，退出时清理本次构建目录。记录 Git HEAD、工作区是否有修改、编译器、目标、功能、ELF 与加载内容 SHA-256。比较时保持相同的工具链、特性和环境。主机单测覆盖权限冲突、不确定释放、并发、事件过滤、覆盖、首错和预算拒绝。

每个运行时先构建全关，再单独打开每项及全部打开。以下门槛仅适用于表中参考配置，产品应按实际分区单独设限。

- 全关相对固定基线最多增加 256 B 加载量和 8 B 静态 RAM。启用时相对同轮全关最多增加 1,024 B 和 64 B，同时相对固定基线最多增加 1,280 B 和 72 B。
- 按当前布局，资源、日志和诊断至少应分别增加 8、32、16 B 静态 RAM。低于下限提示检查功能是否漏接。此检查不能证明运行时行为。
- 加载量为连续的 ELF `PT_LOAD` 文件字节，含初始化数据。静态 RAM 从 `.data` 起算到 `.bss` 末尾。检查可写段、初始栈指针、MSP 预留和任务栈位置与大小。SRAM 装载镜像要另计装载区，不能把下表两列相加当作 Flash 用量。
- FR8029D 裸机和 FreeRTOS 的 MSP 分别预留 22,272 和 1,792 B，FreeRTOS 的 17,408 B 任务栈及两版各 256 B 的原有诊断区单列。其余三颗 MSP 各 2,048 B，FreeRTOS 的 2,048 B 任务栈已计入静态 RAM。所有配置预留栈大小不变。

## 本地离线验收

基于 `100ac12` 加本次工作区改动，release，四项入口均来自 `devices/firmware/<芯片>-bringup/Cargo.toml`。FR 系列目标为 `thumbv8m.main-none-eabi`，MH1902T 为 `thumbv7m-none-eabi`。除 FR8029D 通过 `build-radio.sh` 构建外，均关闭默认特性。FreeRTOS 增加 `freertos`，FR8029D 增加 `ble-gatt-freertos`。

| 芯片 | 预算入口与附加特性 | 启动时预留的逻辑资源 |
| --- | --- | --- |
| FR8026D | `fr8026d-bare` / `fr8026d-freertos`，纯心跳 | 系统计时，按需双 I²C、JEDEC、采样 |
| FR8029DP | `fr8029dp-heartbeat`，纯心跳 | 系统计时，按需 PSRAM 探针和射频 |
| FR8029D | `fr8029d-ble-adv`，`ble-gatt-event-driven,ble-gatt-xip` | 射频和计时。应用故障沿用原码，时钟故障附加 0x4000 标记 |
| MH1902T | `mh1902t-reference`，`sdk-reference` | UART0、TIMM0、系统计时及所选 M4 外设，沿用 PinPlan 校验 |

以下每格为加载量 / 静态 RAM，单位 B。增量均对同一行全关，负值仅表示该次链接后镜像更小。不同配置经过优化和对齐，增量不能直接相加。

| 芯片 / 运行时 | 全关 | 仅资源 Δ | 仅日志 Δ | 仅诊断 Δ | 全开 Δ | 全开 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| FR8026D SRAM / 裸机 | 644 / 12 | +168 / +8 | +364 / +32 | +144 / +16 | +616 / +56 | 1260 / 68 |
| FR8026D SRAM / FreeRTOS | 3788 / 2364 | +168 / +16 | +364 / +32 | +144 / +16 | +616 / +64 | 4404 / 2428 |
| FR8029DP SRAM / 裸机 | 788 / 16 | +156 / +8 | +348 / +32 | +128 / +16 | +596 / +56 | 1384 / 72 |
| FR8029DP SRAM / FreeRTOS | 4036 / 2372 | +156 / +16 | +356 / +32 | +136 / +16 | +604 / +64 | 4640 / 2436 |
| FR8029D Flash / 裸机 | 68024 / 604 | +76 / +8 | +312 / +32 | +408 / +16 | +540 / +56 | 68564 / 660 |
| FR8029D Flash / FreeRTOS | 71296 / 948 | +84 / +16 | +328 / +32 | +480 / +16 | +556 / +64 | 71852 / 1012 |
| MH1902T Flash / 裸机 | 1508 / 32 | +164 / +8 | +36 / +32 | -92 / +16 | +292 / +56 | 1800 / 88 |
| MH1902T Flash / FreeRTOS | 4476 / 2384 | +160 / +16 | -4 / +32 | -128 / +16 | +248 / +64 | 4724 / 2448 |

### 全关与全开 ELF SHA-256

全关 8 份 ELF 及各自的加载内容与修改前逐一同摘要。下表为本机完整 ELF 的摘要，独立构建还需核对工具链和构建参数。

| 芯片 / 运行时 | 全关 | 全开 |
| --- | --- | --- |
| FR8026D SRAM / 裸机 | `16c4b9432cc75edd03d85cce7161797f5d3d143dc41fda931f0a074b3610cad9` | `5eabcf72539c40526cff80d81597c984072263d6295a76aa6f2c550bf9b351a1` |
| FR8026D SRAM / FreeRTOS | `6977c7f3404d6d22dd0a5306ce8bb514dda4b59b720aa763a0761aa40988dbd8` | `b1c0ddfc56a3f163f46afb3142fe8b5d6f7dc6ce2328d59b108b87cdfdd6b82c` |
| FR8029DP SRAM / 裸机 | `fcd8880dd923240c569d3241a41b5bfa0ad50f395a43cf6830e2374634354788` | `8198464790bdbee9e1aa0969d564d36856359f9955ee5b407310d5b822153132` |
| FR8029DP SRAM / FreeRTOS | `37a06460b7b117710dd22dd9ba17a598a18b80c9b5a545ab53f43c04e19119b5` | `841667797ad56f6b0cbf5dcccd216c63db5d54ed65b100a505d768dce5e02b09` |
| FR8029D Flash / 裸机 | `38a8c7012e2d71e2fa6e83d5d89fe56ed1b9655f99275518eb9ed8d0c819b3b1` | `8d5e77cd957756acb829ded9c3b9d085a649ddf2834c26f942634dc53ccdc19a` |
| FR8029D Flash / FreeRTOS | `cbeef8b898da5f04bf9a4a6fec8fef5139cb5a2260b638e4818923028a644632` | `9360bc8777b3079b714266844301931b7adada89863eda79daffcb004045567d` |
| MH1902T Flash / 裸机 | `1f92632d887163e60e4289aa1da04f6d3a26911b06aabc5af6512207cf003e3f` | `e2d866c488e5fe6d7a48dd0d39f9eb253e8d05327463c24460bc76375ce680b2` |
| MH1902T Flash / FreeRTOS | `8b10f010747f59bee4b8826887e55dbb2beae44c0b6a4b30c709775fef2dd944` | `fcd016a533885092aad04574aab2420ac4ce48cd306c26848bb6339adedaccb4` |
