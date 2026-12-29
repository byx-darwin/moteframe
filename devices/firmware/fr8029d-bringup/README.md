# FR8029D 板级启动探针

**可选服务离线验收**（`100ac12` 加本次工作区改动）　裸机和 FreeRTOS 的 release 镜像均通过全关、单开和全开预算。GATT 和射频主机回归通过。另加 DLE 的两版长包镜像已链接，内存检查通过。原有 256 B 诊断区仍单列。[构建配置、资源增量与 ELF SHA-256](../../crates/moteframe-services/README.md)。本次未上板，实际栈水位和时序待测。

这个工程用 Cortex-M33 裸机 Rust 探针验证 Boot ROM 到应用入口的交接，读取启动寄存器，并把结果放在应用 SRAM。`probe` feature 启用基础探针的固件入口。默认构建只包含可在主机测试的寄存器字段解析和 Packet RAM 地址检查。厂商 SDK、ROM 反汇编和原厂镜像只用于取证。

硬件文档按范围查阅：[多厂商适配架构](../../../docs/architecture/hardware-support.md)、[富芮坤型号能力表](../../chips/freqchip/README.md)、[FR8029D 板载功能与实测状态](../../boards/fr8029d-evb/README.md)。

[整机测试矩阵](test-matrix.md)按镜像列出离线用例、已有板测和待补场景。

## 组合故障离线回放

`670040e` 加本轮测试修改，Rust 1.100.1，主机 `aarch64-apple-darwin`。在 Python 3.11 环境从仓库根目录运行 `make fr29-combo`。若系统默认 Python 较旧，使用 `make fr29-combo PYTHON=python3.11`。该入口依次执行以下两条命令，任一失败即停止。每个种子覆盖 A→B、B→A 各 13 个复位点。每次调用另跑一次普通包和一次启用 DLE 的缓冲耗尽测试。失败时用日志中的种子和相同线程数指定 `--rounds 1` 复现。

```sh
python3 -B scripts/assurance.py fault-replay --seed 0x8029d001 --rounds 8 --threads 8
python3 -B scripts/assurance.py fault-replay --seed 0xffffffff --rounds 2 --threads 1
```

两次回放共 260 个复位点通过。MIC1 分段采集、配置交接和旧 ACK 跨连接回放的判据见[框架矩阵](../../../docs/plans/2026-12-16-moteframe-test-matrix.md#16-组合故障离线回放)。`profile mic1` 另通过裸机与 FreeRTOS 链接。[共享 NOR 用例](tests/common/mic_ota.rs)使用 `ble-ota-role-switch,qspi-config` 的主机测试入口，真实的采集会话逻辑连接模拟 ADC 和配置后端。停采后只写一次 2 B 末值。向非活动槽提交 4,500 B 时，下载和挂起状态均拒绝退出。取消后拒绝旧 RESUME(4096)，全片比对 17 个完整页和擦除尾区，确认只增加 2 擦、17 写。立即复采，再丢弃模拟 RAM、从同一片 NOR 恢复并复采，核对两批样本和擦写计数。

固件仍禁止同时启用 MIC1 采集和 OTA。这里按顺序调用各模块，未验证中断抢占、实际采样速率、真实无线链路或物理掉电。依赖 ARM 镜像的升级回放单列，不计入 260 个复位点。

## 构建与检查

在本目录运行。

```sh
rustup target add thumbv8m.main-none-eabi
cargo fmt --check
cargo test --offline --locked
cargo clippy --offline --locked --all-targets -- -D warnings
cargo clippy --offline --locked --release --features probe --target thumbv8m.main-none-eabi -- -D warnings
cargo build --offline --locked --release --features probe --target thumbv8m.main-none-eabi
```

产物为 `target/thumbv8m.main-none-eabi/release/fr8029d-bringup` ELF。可用 `llvm-objdump --private-headers --section-headers --syms -s -j .vectors <ELF>` 检查段和向量，再用 `llvm-objdump -d <ELF>` 查看入口和栈帧。

Rust 1.100.1 下，FR8029D 的 BLE release 镜像和设备 CI 使用同一构建入口。例如在本目录构建两种事件驱动长包 SRAM 固件：

```sh
sh build-radio.sh --features ble-gatt-board,ble-gatt-event-driven,ble-gatt-dle
sh build-radio.sh --features ble-gatt-freertos,ble-gatt-event-driven,ble-gatt-dle
```

脚本沿用 Cargo 的 `s` 和 LTO，仅向最终的 `fr8029d-ble-adv` 传入 LLVM 参数 `-enable-machine-outliner=always`，把重复指令提取成共用子程序。FreeRTOS 内核路径及 OTA 构建所需的设备标识、目标 ELF 仍按各配置提供。升级 Rust 或 LLVM 时应重新比较镜像大小，并在板上复测 BLE 时序和栈水位。

## 离线测试包与恢复验证

在本目录运行打包工具。两个输入是同一块板的两份 1 MiB 只读 Flash XIP 采集，输出目录由脚本新建。

```sh
python3 -B -m unittest discover -s tools -v
python3 -B tools/pack_probe.py \
  --original "$first_capture" \
  --repeat-capture "$repeat_capture" \
  --elf target/thumbv8m.main-none-eabi/release/fr8029d-bringup \
  --output "$package_dir"
```

工具依据实测的主启动头格式更新应用长度、应用 CRC 和头 CRC。输出 `sector-02000-probe.bin` 和 `sector-00000-probe.bin` 对应物理 Flash 偏移 `0x2000` 和 `0x0`，各 4 KiB。每个扇区配有 `-restore.bin`，对应原厂字节。OTA 元数据扇区 `0x1000` 保留。输出文件是按地址使用的扇区数据。

新生成的安装包在启动头首个 256 B 页的偏移 `0xDC..0xFF` 写入 `MF01` 和原始 **1 MiB** 备份的 SHA-256。打包要求这 36 B 原先均为擦除值。安装与恢复时均须保留准备工具使用的原始备份文件。每次事务在访问板卡前读取一次完整备份，从同一份字节计算 SHA-256 并提取两个恢复扇区；只有摘要和两个扇区都与包中记录一致才继续。实际恢复和安装失败回滚均使用此次提取的扇区。安装时，工具在主机核对其 SHA-256，再通过 OpenOCD 核对板上完整镜像，之后才允许擦写。恢复前读取标记并匹配备份摘要，匹配后仍须通过 OTA 和扇区状态检查。已开始改写启动头、Flash 标记暂不可用时，脚本还会核对诊断区 `0x20006F40` 的 SRAM 副本；掉电丢失副本且仍需写入时会停止。旧版未绑定摘要的试验包不能直接用于新版脚本，首次安装请从已核实的原始镜像重新打包。

首轮产物在本地仓库 `target/fr8029d-probe-package-20261124`。已从落盘的扇区文件重新验证探针 CRC，并将恢复扇区回填到离线镜像，结果与原厂 1 MiB 备份逐字节一致。J-Link 重新读回板上的 `0x10000000..0x10003000`，与生成测试包时使用的原厂备份一致。

## Flash 冷启动试验

OpenOCD 通过 J-Link 操作 QSPI 控制器，并在 SRAM 运行 `tools/program_flash_page.s`，每次写入一个 256 B 对齐页。脚本只擦写 `0x0000` 和 `0x2000` 两个 4 KiB 扇区。实机预检验证了临时解除保护并恢复，以及 SRAM 例程拒绝 `0x1000` 的 OTA 扇区地址。试验脚本在每次擦除和编程后检查 Flash 状态并读回内容，先验证应用扇区，再更新启动头。写保护恢复后才复位。

离线输入可用 `xcrun clang --target=thumbv8m.main-none-eabi -mcpu=cortex-m33 -c tools/program_flash_page.s` 构建页写入目标文件，再用 `python3 -B tools/prepare_flash_trial.py --help` 查看所需的备份、ELF、打包清单及目标文件参数。生成的 Tcl 数据与实机使用的输入一致。已验证的 SWD 连接配置在 `tools/fr8029d_openocd.cfg`，擦写逻辑在 `tools/flash_trial.tcl`。用 `tclsh tools/test_flash_trial.tcl` 验证地址限制、回滚的扇区顺序及诊断字段检查。

安装前，脚本先查询 CPU 的运行状态，再将其暂停。若只读检查发现 CPU 正在处理异常或系统看门狗已启用，脚本会让原本运行的 CPU 从暂停处继续，并报告拒绝安装的原因。原本已暂停、初始状态未知、读取 CPU 状态失败或已向外设或 SRAM 发出写入时，预检失败会保留暂停状态。恢复操作遇到预检失败也会保持暂停。这些分支已用离线模型验证。

离线测试还覆盖了恢复中断后的重试。恢复操作先与同一测试包的原厂和探针扇区逐字比较，跳过已经恢复的扇区。若一个扇区已擦空，或其前部是完整的原厂页、后部全为擦除值，脚本可以从头重写该扇区。恢复应用时，启动头须完整匹配原厂或探针版本。安装中断时，原厂启动头配合探针应用的完整页前缀，或完全擦空的启动头扇区配合完整探针应用，均可在 SRAM 标记匹配后恢复。启动头已擦空时也可重试中断的应用恢复。若调试连接中断时 Flash 已解除保护，恢复操作也接受空闲状态 `SR1=0` 或写使能后中断留下的 `SR1=2`，两者均要求 `SR2=2`。后一种情况先核对 OTA 和两个扇区，再清除并回读写使能锁存位。扇区及 OTA 校验通过后，即使原厂数据已完整，也会恢复写保护并读回确认，再执行复位。遇到无法匹配的页内容、OTA 元数据变化或其他保护状态，预检会停止。真实断电可能留下不完整的擦除或页写入，此类状态的恢复未经过实机验证。

**SDK v0.3.6 恢复中断实测（2026-11-26）。** 恢复应用扇区（物理偏移 `0x2000`）时，第一个 256 B 页写完并通过读回校验后，测试脚本主动中断恢复。开发板全程保持供电。中断时逐字核对，该页与备份一致，其余 15 页均为擦除值 `0xFF`，启动头仍与探针版本一致。

重新建立 J-Link 会话后，使用**同一份测试前备份**重试恢复。应用扇区和启动头均通过校验，开发板复位并启动 SDK v0.3.6。复位后读回的完整 1 MiB Flash 与测试前备份、SDK v0.3.6 留档逐字节一致，SHA-256 均为 `072524958e690a560a70e50ef64ac6d3992aaa8c908ff240d7042cc0d577b5ed`。写保护寄存器读回为 `SR1=0x7C`、`SR2=0x02`，确认全片写保护已恢复。

### 待写数据校验与安装中断恢复实测（2026-11-27）

三轮测试均保持 FR8029D 供电，在指定状态终止 OpenOCD 会话，再通过 J-Link 重新连接。后两轮分别把板上 SRAM 标记改错 1 bit 和清零以模拟标记丢失，最后放回中断前读出的正确标记。

| 中断位置 | 重连后的拒绝与恢复结果 |
|---|---|
| 恢复时首次 WREN 后，应用扇区尚未擦除 | 分别翻转待写启动头（`0x0000`）和应用扇区（`0x2000`）数据中的 1 bit。两次都在清除写使能锁存位（WEL）前被拒绝，`SR1` 保持 `0x02`，零擦除、零编程。换回正确数据后恢复成功。 |
| 安装时探针应用仅写完首个 256 B 页 | 回读确认后续 15 页仍为擦除态，原启动头完整。SRAM 标记错误或清零时均拒绝恢复，零擦写；正确标记恢复后，应用扇区恢复成功。 |
| 安装时启动头刚擦空 | 回读确认探针应用完整，启动头整个 4 KiB 扇区处于擦除态。SRAM 标记错误或清零时均拒绝恢复，零擦写；正确标记恢复后，应用和启动头均恢复成功。 |

每轮恢复后均独立读回完整 1 MiB Flash，与测试前备份及 SDK v0.3.6 留档逐字节一致。三轮全片 SHA-256 均为 `072524958e690a560a70e50ef64ac6d3992aaa8c908ff240d7042cc0d577b5ed`，写保护均读回 `SR1=0x7C`、`SR2=0x02`。回读后已恢复 CPU 运行。

### 此前的备份标记与恢复中断实测

**候选扇区校验与启动头第一页写完后中断实测（2026-11-27）。** 安装前，分别翻转候选应用扇区（`0x2000`）和启动头（`0x0000`）中的 1 bit。两次均因候选镜像 SHA-256 不匹配，在首次 WREN 前被拒绝，零擦除、零编程。

中断测试使用第二页含非空数据的候选启动头。第一页写完后，回读确认前 256 字节与候选数据一致、其余页仍处于擦除态，随后终止 J-Link 的 OpenOCD 会话，开发板保持供电。重连后分别使用与板上标记不匹配的备份，以及预期第一页前缀错 1 bit 的恢复包。两次均被拒绝，命令监测和扇区回读确认零擦除、零编程。换回正确备份和候选数据后恢复成功，1 MiB 全片回读与 SDK v0.3.6 留档逐字节一致，SHA-256 为 `072524958e690a560a70e50ef64ac6d3992aaa8c908ff240d7042cc0d577b5ed`。最终读回 `SR1=0x7C`、`SR2=0x02`，全片写保护已恢复。

**SHA-256 备份标记与应用扇区首次 WREN 中断实测（2026-11-27）。** 安装探针后，两次直接读取标记地址遇到 SWD 读错误。随后通过预检回读完整启动头，确认 `MF01` 后的 32 字节与安装前全片备份的 SHA-256 一致。在恢复发出第一次 WREN、应用扇区尚未擦除时，确认应用和启动头仍为探针内容，随即终止 OpenOCD 会话。开发板保持供电，重新连接 J-Link 后读到 `SR1=0x02`、`SR2=0x02`。

先使用同一探针、不同原始备份生成的恢复包。板上摘要校验失败，命令监测确认零擦除、零编程，写使能仍然置位。随后用安装时的正确备份重试，应用和启动头均恢复并通过校验。复位后读回完整 1 MiB Flash，与测试前备份及 SDK v0.3.6 留档逐字节一致，SHA-256 为 `072524958e690a560a70e50ef64ac6d3992aaa8c908ff240d7042cc0d577b5ed`。最终读回 `SR1=0x7C`、`SR2=0x02`，确认全片写保护已恢复，随后恢复 CPU 运行。

**启动头扇区 WREN 后、擦除前中断实测（2026-11-27）。** 应用扇区恢复并校验后，测试脚本向 Flash 发出写使能命令（WREN），在发出启动头扇区擦除命令前终止 OpenOCD 会话。开发板保持供电。重新连接 J-Link 后读到 `SR1=0x02`、`SR2=0x02`，写使能锁存位仍然置位。

先用一份扇区内容不匹配的备份尝试恢复。预检拒绝该备份，命令监测确认没有发出擦除、编程或修改 Flash 状态的命令。再用同一份正确的测试前备份重试，脚本跳过已恢复的应用扇区，恢复并校验启动头，重新开启写保护后复位。首次全片回读遇到 SWD 读取错误；暂停 CPU 后重新读完 1 MiB，与测试前备份及 SDK v0.3.6 留档逐字节一致，SHA-256 为 `072524958e690a560a70e50ef64ac6d3992aaa8c908ff240d7042cc0d577b5ed`。最终读回 `SR1=0x7C`、`SR2=0x02`，确认全片写保护已恢复，随后恢复 CPU 运行。

实机写入和逐扇区读回后，先用系统复位确认 Rust 探针运行，再清除 SRAM 标记。用户给开发板断电再上电后，通过 SWD 读到新的 `FR29`、版本 `1`、结果码 `1` 及 `VTOR=0x10002000`。随后回填原厂扇区并启动原厂应用。复位后写保护读回为 `SR1=0x7c` 和 `SR2=0x02`。最后以 1 MHz SWD 读回整片 1 MiB Flash，与原厂备份逐字节一致。实机记录位于本地 `target/flash-trial/cold-power-on.log`、`restore.log`、`stock-protection.log` 和 `restore-verification.json`。

QSPI 配置寄存器 bit 31 是实时 idle 标志，XIP 取指期间可为 0。诊断验证会单独忽略这一位，并检查其余 QSPI 配置、容量配置和重映射值。

## SRAM 启动预检

可先构建由调试器从 SRAM 运行的版本，复用同一启动入口和诊断代码。

```sh
cargo build --offline --locked --release --features ram-probe \
  --target thumbv8m.main-none-eabi --target-dir target/sram
```

SRAM 版 ELF 只有一个可加载段，向量与代码位于 `0x20003000..0x20004000`，应用数据区从 `0x20004000` 开始。当前 628 B 负载的 Thumb 入口是 `0x20003141`，MSP 为 `0x20008000`。打包工具会拒绝该 ELF；原 Flash 版与测试包中记录的 ELF 指纹一致。

实机预检在原厂应用已建立 Flash XIP 后进行。暂停 CPU，将 ELF 的负载写入 SRAM 并读回核对，再设置栈与 Thumb 入口。读到诊断区的 `FR2R` 和结果码 `1` 后，复位回原厂应用并核对原厂向量和启动区。SRAM 预检只验证探针在芯片上执行的路径，Boot ROM 对试验镜像的冷启动还需验证。

实机预检已通过 J-Link/SWD 完成。SRAM 负载读回一致，诊断返回 `FR2R`、版本 `1`、结果码 `1`，VTOR 曾切换到 SRAM 的 `0x20003000`。系统复位后，VTOR 恢复为 `0x10002000`。完成全部预检后以 1 MHz SWD 读回完整 1 MiB Flash，与原厂备份逐字节一致。记录位于本地 `target/sram/ram-acceptance-openocd.log` 和 `target/sram/stock-postflight.json`。

QSPI 的两次 JEDEC ID 读取一致，字节顺序为 `85 60 14`，对应 Puya P25Q80 系列的 8 Mbit（1 MiB）Flash。状态寄存器读数 `SR1=0x7c`、`SR2=0x02` 对应该系列保护表的全片写保护。记录位于本地 `target/sram/flash-status-openocd.log`。 [Puya P25Q80U 数据手册](https://www.puyasemi.com/download_path/%E6%95%B0%E6%8D%AE%E6%89%8B%E5%86%8C/Flash/P25Q80U_Datasheet_V1.8.pdf)

### 穿戴协议修订 2 的 SRAM 验证

在本目录单独构建有线测试镜像。它通过真实的协议端点运行手册 §14 的公开认证向量，使用固定的台架业务数据检查设备、活动、健康、历史、查找和 OTA 权限回复。全程通过 SWD 读取结果，射频保持关闭。每轮使用新的输出目录，脚本会保存前后各 1 MiB Flash、复位并核对驻留固件。

```sh
cargo build --locked --offline --release --features wearable-vector-probe \
  --target thumbv8m.main-none-eabi --bin fr8029d-bringup
rust_host=$(rustc -vV | sed -n 's/^host: //p')
"$(rustc --print sysroot)/lib/rustlib/$rust_host/bin/rust-objcopy" -O binary \
  target/thumbv8m.main-none-eabi/release/fr8029d-bringup target/wearable-vectors.bin
openocd -f tools/fr8029d_openocd.cfg -f tools/gatt_notify_sram_trial.tcl \
  -f tools/wearable_vector_sram_trial.tcl \
  -c 'run_wearable_vectors target/wearable-vectors.bin target/wearable-wired-run' -c shutdown
```

无线访客镜像保留独立的台架回显服务。修订 2 测试服务使用 `2F8029F0-7FF7-48B0-A64E-D6EBC735B251`，控制写、控制通知、数据通知依次使用 F1、F2、F3 尾号（首个 UUID 字段）。测试厂家 ID 为 `FFFF`，随后为修订字节和 6 B 台架设备标识。此镜像没有配置设备根密钥，读取真实连接的加密状态及控制通知订阅状态。未加密连接可订阅控制通知、写入控制请求，数据订阅返回 ATT 0x08，业务数据保持关闭。SDK v0.3.6 提供独立的 TRNG 驱动和 SMP 加密状态事件；当前 Rust 控制器支持的加密能力见本页板端链路说明。

```sh
sh build-radio.sh --offline --features wearable-guest-probe,ble-gatt-board,ble-gatt-event-driven,ble-gatt-mac-probe
python3 -B tools/gatt_notify_memory.py pack \
  target/thumbv8m.main-none-eabi/release/fr8029d-ble-adv target/wearable-guest.tcl
openocd -f tools/fr8029d_openocd.cfg -f target/wearable-guest.tcl \
  -f tools/gatt_notify_sram_trial.tcl \
  -c 'run_notify_trial 100 target/wearable-guest-before.bin 2' -c shutdown
```

看到 `NOTIFY_ADVERTISING` 后，在另一个终端运行 `swift ../../scripts/ble_wearable_guest.swift`。FreeRTOS 构建把 `ble-gatt-board` 换成 `ble-gatt-freertos`，Mac 命令加 `--freertos`。这两份台架镜像的地址分别以 CE、CF 结尾，GATT 表包含穿戴测试服务和独立回显。常规固件继续提供 SDK 的 FFF0 服务。

同一台 Mac 对裸机和 FreeRTOS 的 SRAM 镜像各完成两次连接。每次都发现三个穿戴特征，订阅控制通知，写入挑战和电量查询。两笔 ATT 写都有应答，随后 5 秒控制通知保持静默。Mac 另向回显特征写入本轮专属值并逐字节核对通知，J-Link 各记录了两个连接的 Notify ACK。数据特征的订阅拒绝单独验证，Mac 工具可加 `--check-data-denial`，要求订阅保持关闭，并记录 CoreBluetooth 返回的安全错误。裸机和 FreeRTOS 各有两条连接完成这项补测，板端发送描述符均为 ATT Error Response（写入句柄 `0x0013`，错误 `0x08`）；Mac App 均收到 `CBATTErrorDomain` 的 `0x0F`，随后独立回显正常。

| 访客台架镜像 | SRAM 镜像载荷 | 实测栈预留 / 触及 / 剩余 | XIP 构建载荷 | XIP 静态 RAM |
| --- | ---: | --- | ---: | ---: |
| 裸机 | 67,880 B | MSP 19,200 / 13,268 / **5,932 B** | 68,432 B | 600 B |
| FreeRTOS | 71,052 B | BLE 任务 16,896 / 13,312 / **3,584 B** | 71,460 B | 944 B |

FreeRTOS 的 IRQ 主栈另剩 368 B，Idle 栈剩 944 B。表中水位取两组共四次连接中的最大触及值；常规访客测试中 BLE 任务剩余 3,620 B，增加受保护数据订阅拒绝后剩余 3,584 B。XIP 两列取 `ble-gatt-xip-compact,ble-gatt-event-driven` 的链接结果。独立有线探针通过 17 项协议检查，认证向量使用公开测试密钥和注入的链路状态。完成两版无线测试后，驻留的 SDK v0.3.6 处于运行态，前后 1 MiB 全片 SHA-256 均为 `072524958e690a560a70e50ef64ac6d3992aaa8c908ff240d7042cc0d577b5ed`，写保护读回 `SR1=0x7C`、`SR2=0x02`。访客镜像用于未授权访问检查。认证和升级授权使用下面的加密连接配置。

### 穿戴协议的加密连接验收

**2026-12-03 离线链接复验。** 固件源码为 MoteFrame 提交 `54e100dea2b9ebb4dc96cd3e1c166594637e1f0a`，TrouBLE 修订为 `91bb97c`。本机按设备 CI 步骤生成裸机和 FreeRTOS 各自的 OTA 输入，再用同一组临时凭据构建四份安全固件。工具链为 Rust 1.100.1，目标为 `thumbv8m.main-none-eabi`，使用 `release` 和 `build-radio.sh`。FreeRTOS 内核为 V11.2.0（`0adc196d`）。

| 运行时 | 功能（均启用 `wearable-secure-probe`） | XIP 映像载荷（B） | 本次 ELF 的 SHA-256 |
| --- | --- | ---: | --- |
| 裸机 | 短包 | 140,860 | `40b48e4c9bc62c9cc656e148656edb1299fbee3c1cde324d2447f5f9ea029ca0` |
| 裸机 | 长包（`ble-gatt-dle`） | 144,372 | `b1769a21ab946806bac42ecee207ed7b5f956852bd5e85da8fe2b9df8c97a167` |
| FreeRTOS | 短包（`ble-gatt-freertos`） | 143,896 | `030db227b76de7d9ceb9e9cae8341dab5bfa7fc9524ddd6de953fd3f2850cbe0` |
| FreeRTOS | 长包（`ble-gatt-freertos,ble-gatt-dle`） | 147,424 | `de28047a3e9d40b7d809a4a803d09fec7b654c7bfc795b75f297d7bb59e1df13` |

私有验收记录 `fr29-secure-link-54e100d-d_4apuyw` 保留四份 ELF，均已按表中摘要复核。重新生成测试凭据会改变镜像摘要。主机回归另覆盖同一把 IRK 的私有地址生成与解析。此源码版本的板端配对、加密 OTA 和运行栈水位仍待实测。

`wearable-secure-probe` 生成名为 `FR29-SMP` 的 XIP 测试固件。TrouBLE 使用 LE Secure Connections Just Works 配对，FR8029D 的 TRNG 给配对和 App 挑战提供随机数，基带处理链路 AES-CCM。每次连接重新配对，临时 LTK 随连接释放。Just Works 不提供抗中间人认证。App 身份由设备单独校验安装实例的 AES-CMAC 证明。F1 控制写和 F2 通知订阅均要求链路加密。

此配置的电量回复是 80%、未充电的台架值。OTA E1 使用布局 v1 的真实接收器。每次写入都检查当前安装实例的升级权限，接收器按构建时许可的长度、CRC-32 和 SHA-256 核验镜像。该配置的实测范围不含布局 v2 的 A/B 回退。

在仓库根目录执行以下命令。`FR29_OTA_IMAGE` 应指向已经核准、适合本板布局 v1 的下一版应用文件。含测试根密钥的固件和凭据保存在工作树外的私有目录。

```sh
lab=$(mktemp -d)
export CARGO_TARGET_DIR="$lab/build"
cargo build --manifest-path devices/Cargo.toml --locked --offline \
  -p moteframe-wearable-protocol --example bench_credentials
helper="$CARGO_TARGET_DIR/debug/examples/bench_credentials"
"$helper" provision "$lab/credentials"
export FR29_WEARABLE_CREDENTIAL="$lab/credentials/board.bin"
sh devices/firmware/fr8029d-bringup/build-radio.sh --offline --features wearable-secure-probe
swiftc -warnings-as-errors devices/scripts/ble_wearable_secure.swift -o "$lab/central"
"$lab/central" --self-test
```

FreeRTOS 使用相同凭据和升级镜像，指定 `FREERTOS_KERNEL_DIR`，并增加 `ble-gatt-freertos`。分别启动两版后，通过下面的命令验收，在 Mac 弹出该设备的配对请求时点「配对」。Mac 按广播中的测试设备标识选择目标。使用 `finish-retry` 时分别为首次连接和重连确认配对。

```sh
"$lab/central" both "$lab/credentials/ordinary.app" "$lab/credentials/upgrade.app" \
  "$helper" "$FR29_OTA_IMAGE"
"$lab/central" finish-retry "$lab/credentials/upgrade.app" "$helper" "$FR29_OTA_IMAGE"
```

`finish-retry` 在 App 层忽略第一次成功的 FINISH 回调，主动断开；重连时重新完成配对和 App 认证，只重发 FINISH。工具要求第二次收到成功的 ATT 写响应，且第二条连接没有 BEGIN 或 DATA。

同一条连接依次检查认证前拒绝 OTA、普通安装通过认证并读取电量但升级被拒绝、有升级权限的安装以新挑战重新认证后完成 BEGIN、DATA 和 FINISH。每次 App 认证都核对控制通知的 CRC 和命令，FINISH 要收到带响应写的成功回执。链路侧可从对应 ELF 定位 `FR29_ENCRYPTION_OBSERVATIONS`，独立核对对端首个通过 MIC 的响应、最后回复的 ACK 和提交给 Host 的加密事件。实机结束后恢复 SDK，分别核验保护寄存器和整个 1 MiB 的内容。

**2026-12-02 实机结果。** 同一台 Mac 分别与裸机和 FreeRTOS 的 Flash 版完成配对和链路加密。每版均在认证前拒绝 OTA。普通 App 凭据认证后读到台架电量 80%、未充电，升级请求被拒绝。切换到有升级权限的凭据并重新认证后，每版均传完 5,120 B 镜像，Mac 收到 FINISH 成功回复。J-Link 核对两版的链路加密完成事件、设备接收器提交计数、暂存镜像及 ROM 安装头，FlashEnv 和配置 A/B 逐字节与备份一致。FreeRTOS 本轮首次传完。裸机首轮在 Mac 已确认 1,995 B、等待至 2,052 B 时超时，FINISH 提交计数为 0。重连后重新配对和认证，从字节 0 重传成功。两版的射频调度看门狗重启计数和硬件 MIC 错误计数均为 0。裸机首次超时的具体原因尚未定位。

结束后重新连接 J-Link，独立回读 SDK v0.3.6 全部 1,048,576 B，与测试前备份逐字节一致，SHA-256 为 `072524958e690a560a70e50ef64ac6d3992aaa8c908ff240d7042cc0d577b5ed`。写保护为 `SR1=0x7C`、`SR2=0x02`，SDK 已恢复运行。

### 216 KiB 加密 OTA 的 FINISH 重试

同一台 Mac 分别连接裸机和 FreeRTOS 的 `wearable-secure-probe,ble-gatt-dle` Flash 版，FreeRTOS 另启用 `ble-gatt-freertos`。验收镜像由已知可启动的应用加确定性填充构成，共 221,184 B。两版均在 App 认证前拒绝 OTA，认证后读到台架电量 80%。每版上传 926 次 DATA，每次最多 239 B；设备发布安装头后，Mac 工具故意忽略第一次成功回调，再断开、重新配对并通过新的 App 挑战。第二条连接只写一次 FINISH，重发 DATA 为零。J-Link 在各版分别计到一次 BEGIN、两次成功 FINISH。

| 运行时 | 首条 DATA 到末条 DATA 应答（秒） | 首次 FINISH（秒） | 重连后的 FINISH（秒） |
| --- | ---: | ---: | ---: |
| 裸机 | 141.977 | 7.425 | 7.425 |
| FreeRTOS | 142.007 | 8.700 | 9.240 |

两版均命中 ROM 搬运后的应用入口。J-Link 物理回读的暂存区与安装目标区逐字节等于验收镜像，搬运前后的 FlashEnv 和配置 A/B 共 24,576 B 与原始备份一致。FreeRTOS 经过两次认证及 FINISH 后，BLE 任务栈余量为 18,912 B（预留 44,032 B），空闲任务剩 944 B。以上为 2026-12-02 的复测结果；早一轮 FreeRTOS 在首次加密订阅时收到 ATT 认证不足，重新连接后通过。另有两轮成功上传在台架的栈取样或 ROM 入口取样时提前恢复 SDK，其蓝牙结果单独留档。最终恢复 SDK v0.3.6，独立 1 MiB 回读与测试前备份逐字节一致，写保护为 `SR1=0x7C`、`SR2=0x02`。

### 裸机加密 OTA 的跨页写入

2026-12-02，裸机首次超时发生在 App 已收到前 1,995 B 的写回复后。下一条 DATA 从偏移 1,995 开始，长 57 B，截至偏移 2,052（不含）。Mac 蓝牙守护进程于 07:38:33.062879 收到客户端的写入调用，约 765 ms 后记录连续 23 次接收不同步。App 未收到这条写入的成功回调。原记录中既没有逐包的板端偏移，也没有保留对应的 HCI 帧，无法确认原请求到板或原响应离板。

两项回归复现了可导致接收窗口错过的条件。第一个用例在射频窗口不足时提交该 DATA，旧实现仍向暂存页 `0x42700` 写 256 B。安全配置现按实际射频截止时间安排写入，普通页预留 5 ms，擦扇区并写首个页预留 28 ms，等待时保留原请求并重新检查授权。第二个用例模拟同一连接事件内首包 CRC 出错后收到有效重传。旧实现会把下一次窗口推迟 1.25 ms。现在用首个已同步包的时刻定位锚点，收到有效包才刷新连接监督计时。上述两项均通过离线回归，历史故障的具体触发原因仍未确定。

台架可在构建时设置 `FR29_OTA_TRACE_OFFSET=1995`，由 J-Link 在断连后读取 `OTA_DATA_FOCUS`。其中分别保留包到达、处理结果和 ATT 响应进入本机发送队列的时刻。Mac 验收程序设置 `FR29_TRACE_OTA_DATA=1` 后按偏移记录请求和 CoreBluetooth 回复，便于与板端核对。

仅加诊断的旧版在对照轮完成了全部 90 条 DATA，偏移 1,995 的写入在 89.9 ms 后收到回复，FINISH 成功，ROM 搬运的 5,120 B 经实物回读一致。修复版第一次尝试在 macOS 配对阶段结束，板端未收到 DATA。

随后使用同一台 Mac 和同一份裸机修复镜像完成连续三轮加密 OTA。每轮从 SDK 基准重新安装该接收端，经 BLE 上传同一个 5,120 B 验收镜像。每轮 90 条 DATA 均收到带响应写入的成功回调，FINISH 成功。偏移 1,995 的 57 B 在三轮均到达板端，Mac 收到回复分别耗时 148.4、149.7、225.3 ms。从板端收到这一包到 ATT 回复进入本机发送队列，三轮分别为 8、8、8 ms。每轮暂存区与 ROM 搬运目的区逐字节匹配验收镜像，FlashEnv 和配置 A/B 共 24,576 B 与初始备份一致。末轮恢复 SDK v0.3.6，1 MiB 全片回读与备份逐字节一致，写保护回读为 `SR1=0x7C`、`SR2=0x02`。

## 启动和内存

FR8029D 板型由板主确认。只读 SWD 记录中的 CPUID `0x410fd210` 对应 Cortex-M33，运行中的 VTOR 为 `0x10002000`。原固件向量内的 MSP 为 `0x2000b058`，Thumb 入口为 `0x10002121`。ROM 的 `0x7420..0x744c` 将应用向量地址写入 VTOR，取首字写入 MSP，再通过 `0x7574..0x757c` 跳转第二个向量。Flash XIP 取样在 `+1 MiB` 处镜像，链接上限与后来通过 JEDEC ID 确认的 1 MiB 容量一致。采集记录在本地 `target/fr802x-readonly/fr8029d-board-20261124-d67yknib`。

| 区域 | 半开区间 | 用途 |
| --- | --- | --- |
| Flash XIP | `0x10002000..0x10100000` | 向量表、代码、只读数据和 `.data` 初值。跳过基址后的 8 KiB 启动区 |
| 应用 SRAM | `0x20003000..0x20006f00` | `.data`、`.bss`。下方保留给 ROM，实测 ROM 初始 MSP `0x20002818` 落在保留区内 |
| 诊断区 | `0x20006f00..0x20007000` | 保留 256 B，当前格式占用 32 B，不随 ELF 加载 |
| 栈 | `0x20007000..0x20008000` | 保留 4 KiB，MSP 初值为 `0x20008000` |

当前 release ELF 的 Flash 加载段为 **628 B**，`.data` 和 `.bss` 均为 0 B。反汇编中的 Rust 诊断入口固定栈帧为 **48 B**，另有 Cortex-M33 异常入栈等潜在开销。4 KiB 是链接预留的栈空间。

## SRAM 诊断格式

启动入口保存交接时的 VTOR，安装本固件的向量并初始化应用内存。探针只读取 CPUID 和 QSPI0 配置，屏蔽可屏蔽中断，完成后进入 `WFI`。以下字段按 32 位小端顺序从 `0x20006f00` 排列。

| 字索引 | 内容 |
| --- | --- |
| 0 | 最后写入的完成标记。Flash 版为 `0x39325246`（`FR29`），SRAM 版为 `0x52325246`（`FR2R`） |
| 1 | 格式版本 `1` |
| 2 | 结果 `1` 表示启动寄存器符合预期，`2` 表示 CPU 不符，`3` 表示交接 VTOR 不符，`4` 表示 QSPI0 配置不符 |
| 3–4 | CPUID、交接时的 VTOR |
| 5–7 | QSPI0 配置、设备大小配置和重映射寄存器。CPU 或交接 VTOR 不符时这三项为 `0` |

样本的 QSPI0 寄存器依次为 `0x80890087`、`0x00101002` 和 `0`。探针验证直接访问已启用、AHB 重映射已禁用、重映射地址为零、命令地址字段使用 3 字节。

## BLE 基带取证

以下来自本机重复读取一致的 256 KiB ROM，SHA-256 为 `af28da3883ea49629e416e9ec61f6398d80c8d4fc4aa0542d97a062372731e11`。这些值用于确定后续硬件适配的边界。

| 项目 | 已确认的 ROM 行为 |
| --- | --- |
| 连接控制区 | `0x9ec0..0x9ef2` 以 `0x94`（148 B）乘连接相关配置计数，为每项预留空间。补丁的连接事件更新路径也按此步长寻址 |
| RX 描述符区 | `0x9f0c..0x9f3c` 把 RX 区偏移写到 `0x200006f4`，再按每项 `0x24`（36 B）计算下一段的位置 |
| 另一组槽位 | `0x1dcb4..0x1dcca` 使用 Packet RAM 基址 `0x40010000`、表中 `0x200006f6` 对应的偏移和 `index << 4`。该路径支持 16 B 步长，字段及归属待确认 |
| 基带中断 | `0x38b14..0x38b84` 读取 `0x4000001c`，分别检测位 5、6、0，并往 `0x40000020` 写 `0x20`、`0x40`、`0x01` |
| 发射测试路径 | ROM `lld_test_start` 在 `0x339b4..0x339ca` 分配发送缓冲，把其偏移写入上述槽首项 `+0x04`，在 `0x33c28..0x33c32` 把槽字节偏移右移 2 后写入控制区 `+0x24`。该单位转换属于此路径，普通广播的字段和所有权仍待核对 |
| 时间读取 | ROM `rwip_time_get` 在 `0x3902c..0x39078` 向 `0x40000100` 置 bit 31 后读取快照，并对 `0x40000104` 的读数做 `0x270 - 值` 的转换。独立实现仍需确认完成条件和等待上限 |
| RF 校准 | SDK `patch_rf.o::rf_init_patch+0x164` 调用 `rf_calibration`。后者调用 TX/RX 校准并配置发射功率表，仍需结合板上观测确认本型号的时钟配置、校准完成条件和失败处理 |

主机测试覆盖 16 KiB Packet RAM `0x40010000..0x40014000` 内的 RX 和连接控制区寻址，以及对齐、溢出、越界和最后一项边界。探针固件未访问 Packet RAM 或基带寄存器。

早期实验先确认 RF 上电、校准、广播描述符和所有权，再处理连接中的 SN/NESN、ACK、重传、去重及中断时序。后续事件驱动工作见 [当前里程碑](../../docs/superpowers/plans/2026-11-25-fr8029d-event-driven-runtime.md)。

在仓库根目录运行 `cargo test --locked --manifest-path devices/Cargo.toml -p ble-controller -p ble-host-trouble`。测试覆盖匹配的空口 ACK 完成事件，以及通过脚本后端实现的 GATT MTU、读写、订阅和通知。

## BLE 1M 广播探针

```sh
cargo test --offline --locked
cargo build --offline --locked --release --target thumbv8m.main-none-eabi \
  --features ble-adv-probe --bin fr8029d-ble-adv
```

实验从 SRAM 执行，沿用原厂启动后留下的 RF 校准状态。原厂 CPU 调度停止后，由 Rust 写入广告数据、TX 描述符和调度槽，使用队列提交寄存器提交事件，随后读回匹配槽号与结束状态。链接中只有 SRAM 加载段，直接调用目标均在该段内。实验期间保持原厂 Flash 内容，结束后复位回原厂应用。

目标为 1M legacy `ADV_NONCONN_IND`，本地名 `FR8029D-1M`，测试静态随机地址 `C3:25:01:29:80:9D`。基带事件结束状态只用于验收调度队列。诊断区 `0x20006f00` 的前三字为 `FA1M`、版本和状态，后续记录提交数、结束数、时间、结束状态和槽号。

实机对比中，原厂广播 `802x_Ble_Periphreal` 能被复用自 `scripts/ble_scan.swift` 的 Mac 接收程序扫到，RSSI 为 −51 dBm。Rust 探针在独立扫描期间提交并收到 192 次基带事件结束，Mac 同时处理了 285 条 BLE 回调，目标名出现 0 次。仅替换调度、保留原厂控制和 TX 描述符的对照同样未收到目标。复位回原厂应用后，Mac 再次扫到原厂广播。

本地取证位于仓库根目录的 `target/fr8029d-adv-stage3`。重点记录为 `stock-scan-diagnostic.log`、`compare-schedule-scan.log`、`detach-receiver.log` 和 `detach-finish.log`。Mac 接收使用 CoreBluetooth，频道和原始 CRC 需用独立空口抓包设备确认。

### J-Link 发射使能与包格式对照

临时将 PC5 复用为 `ANT_TXEN`，通过 GPIO 上升沿锁存观察短脉冲，再用 J-Link 读取。普通 GPIO 输入对照为 0/80。下表统计出现过上升沿的观察窗口，一个窗口可能包含多次发射使能。

| 调度与数据 | 锁存到发射使能的窗口 | Mac 扫描结果 |
| --- | ---: | --- |
| 原厂调度与原厂广播 | 151/1200 | 2 条目标回调，RSSI −53、−54 dBm |
| Rust 调度与 Rust 广播 | 146/1200 | `FR8029D-1M` 0 条 |
| Rust 调度与原厂控制块、TX 描述符和广播数据 | 146/1200 | 原厂目标 0 条 |
| 原厂调度与 Rust 包头、地址和广播数据 | 226/1800 | `FR8029D-1M` 0 条 |
| 原厂调度与原厂地址和数据，仅将包头改为 `ADV_NONCONN_IND` | 271/2200 | 原厂目标 0 条 |

Rust 探针的 Packet RAM 读回包头为 `42 15`，对应 `ADV_NONCONN_IND`、随机地址位和 21 字节载荷。载荷包含 6 字节静态随机地址与 15 字节广播数据，Flags 和完整设备名字段的长度均匹配。原厂对照的控制块、16 字节 TX 描述符及 7 字节广播数据均与原厂快照逐字节一致。

两组 Rust 调度均触发了 `ANT_TXEN`，保留原厂 PDU 后 Mac 仍未收到目标。反向对照中，原厂调度只将包头从 `60 0d` 改为 `42 0d`，同样触发了 `ANT_TXEN`，Mac 仍未扫到原厂目标。优先核对基带广播事件模式与 TX 描述符中 PDU 类型的配合，以及 Rust 调度所需的 RF 状态。实际空口波形、广播频道、白化、CRC 和手机发现仍待验证。试验结束后复位恢复原厂应用和 PC5 配置，Mac 重新扫到原厂广播。

本地取证位于 `target/fr8029d-tx-trigger-20261125`。各组实验分别保留 J-Link 和 Mac 扫描日志，Packet RAM 解析见 `packet-ram-and-tx.json`。

### 广播模式复核

延长 Mac 扫描后，Rust 调度沿用原厂 `ADV_IND` 描述符时收到两次原厂目标回调。Rust 提交前读到 `0x4000001c` 的 bit 5 置位，原厂处理程序会确认该调度计时器中断。单独清掉该位时 Mac 收到一次原厂目标回调，保留该位时也能收到。这次对照修正了前一轮短窗口里未收到目标的观测。

让原厂 GAP 流程生成不可连接广播时，原厂写入 Packet RAM 的描述符字是 `0x1562`，同名包的事件槽 `+0x0a` 为 `0x0895`。Rust 初版对应 `0x1542` 和 `0x0acf`。只把 Rust 描述符改成 `0x1562` 后，Mac 在该轮仍未报告目标，但上报了 18 条其他不可连接广播。描述符字是芯片的内存接口，空口位值仍需独立确认。

手机先扫到原厂对照和 Rust 探针都用过的 `FR8029D-1M`，RSSI 约 −61 dBm。随后只在 Rust SRAM 探针中使用 `FR29-RUST1`，保留原包头 `0x1542` 和事件槽配置，手机扫码截图确认该新名字，RSSI 约 −58 dBm。J-Link 在 5600 个窗口中有 680 个锁存到 `ANT_TXEN`，Rust 在观察期间完成了 680 个基带事件。Mac 在同一轮扫描中收到 603 条回调，其中 77 条为不可连接广播，探针目标回调为 0 条。手机已验证借用原厂 RF 校准状态的最小 Rust 广播。Mac 未上报的具体原因、原始空口帧和独立 RF 初始化仍待验证。

实验完成后复位回原厂固件，Flash 起始 12 KiB 与实验开始前读回一致。详细日志位于 `target/fr8029d-rf-diagnosis-20261125`，其中 `rust-unique/` 对应手机确认的 Rust 专属广播试验。

### 原厂应用前的 RF 初始化试验

`ble-adv-cold` 启用 SRAM 探针的独立初始化路径。在原厂入口 `0x10002120` 的第一条指令前停住，确认基带 ID 尚未可读，再写入 Rust 探针并跳转。Rust 自行读取 Puya P25Q80 安全区的版本 2 出厂校准，校验 CRC 及 RF 有效位，加载合成器、调制、RX 直流偏置和功率表，再配置基带时钟、Packet RAM 和广播调度。构建不链接厂商库。该路径使用芯片固有 Boot ROM 的交接和本机的出厂校准数据。

```sh
cargo build --offline --locked --release --target thumbv8m.main-none-eabi \
  --features ble-adv-cold --bin fr8029d-ble-adv
```

基带寄存器 `0x400000e0` 是启动对照中定位到的必要配置。加入 `0x014000dc` 之前，首个事件以诊断 `15` 和状态 `0x800` 退出。补写后，基带连续完成广播事件，J-Link 也观测到 `ANT_TXEN`。单频道试验 `FR29-CLD02` 在手机和 Mac 上均未被发现。恢复三个主广播频道后，手机扫到专属名称 `FR29-CLD03`，RSSI 约 −63 dBm。J-Link 在 7500 个窗口中有 886 个锁存到 `ANT_TXEN`，探针在这段时间完成 888 个基带事件。Mac 当轮目标回调为 0 条。

`ble-adv-cold-xip` 构建独立启动的候选镜像，专属广播名为 `FR29-BOOT1`。启动代码把 QSPI 命令例程复制到 SRAM，操作安全区时不会从 Flash 取指。3892 字节的镜像临时写入启动头和应用入口所在的两个 4 KiB 扇区，两个扇区均读回一致。软件复位后，Rust 从 Flash 启动，基带完成 2500 个广播事件。

冷启动复测时，仅断开开发板供电，J-Link 仍测得约 3.06 V，广播计数继续增加。断开 J-Link 的 USB 并等待 10 秒后，单独给开发板上电，手机重新扫到 `FR29-BOOT1`，原厂广播 `802x_Ble_Periphreal` 未刷新。重新连接 J-Link 后读到 Rust 的 Flash 启动向量和重新生成的 `FA1M` 标记，广播完成计数从 743 增至 748。Rust 通过芯片 Boot ROM 从 Flash 启动，并使用板载出厂校准数据初始化射频，无需先运行原厂应用。

试验结束后恢复了原厂固件及写保护，整片 1 MiB Flash 读回与试验前备份逐字节一致。

本地取证位于 `target/fr8029d-cold-rf-20261125`。`pre-app-v2-trim.log` 和 `pre-app-timing-word.log` 为基带时序配置对照，`phone/` 为单频道实验日志，`three-channels/` 对应手机验收的三频道实验。`xip-boot1/retest.IcWsZb/` 对应 Flash 冷启动复测、写保护检查和完整读回校验。

## BLE 1M 被动扫描探针

`fr8029d-ble-scan` 是独立的 SRAM 接收探针。它复用 FR8029D 出厂射频校准和 FR802x 的六项接收环，以 25 ms 间隔安排 12.5 ms 的 LE 1M 窗口，最多运行 1,024 次。基带控制记录的 TX 指针保持为零。收到错误包仍归还描述符，基带错误或完成超时会停止并重置调度器。探针只记录计数，不记录对端地址和载荷。

```sh
cargo build --locked --offline --release --target thumbv8m.main-none-eabi \
  --bin fr8029d-ble-scan --features ble-passive-scan-probe
```

SRAM ELF 从 `0x20003000` 装载 3,896 B，静态诊断区 256 B，主栈预留 4 KiB。诊断首字为 `FS1M`，字 1 显示进行中（1）、完成（6）或错误码。字 2 到 6 分别是提交、完成、有效广播、匹配 Mac 测试服务 UUID 和丢弃的计数。字 7、8、10、11 记录最后的调度状态、故障值、槽结束标志和调度器复位错误。

扫描窗口字段已对照归档的 FR8029D ROM。ARM ELF 在寄存器模型里跨粗时钟回绕跑完 1,024 个窗口，收下 878 条匹配广播，丢弃 146 条注入的 CRC 错误，另验证了超时与基带故障后重置调度器。首板仍需用 Mac 测试外设和 J-Link 确认空口收包及频道 37、38、39 的覆盖。[探针源码](src/fr8029d_ble_scan.rs) · [Mac 外设工具](../../scripts/ble_peripheral.swift)

## BLE 1M 主机建链记录

`ble-central-radio-records` 提供单连接、已知对端的 LE 1M CSA1 发起记录。离线回归逐字核对控制记录、调度槽和发送描述符，覆盖公开或随机对端、连接间隔和粗时钟回绕。对照的 ROM 把 22 B 链路参数交给发送描述符，并在控制记录单独保存两端地址。逻辑请求由固件编码并校验，再交给系列层形成硬件记录。

首个数据锚点可用实际 `CONNECT_IND` 结束时间和空口窗口计算，也可按 ROM 的零相位调度表，从同一时隙的匹配广播、归还的 TX 描述符和控制记录中的最小调度提前量推算。ROM 指令模型覆盖 TX 描述符尚未归还、调度提前量不足而推迟一个周期、粗时钟回绕。Rust 回归另外覆盖地址、PHY 和广播类型不匹配，以及带接收错误的候选包。SRAM 探针已接入事件结束和取消路径，空口首包待实机核对。[系列基带记录](../../chips/freqchip/fr802x/common/src/radio/initiator.rs) · [首包时序](src/connection.rs)

数据频道采用先发后收。归档 FR8029D ROM 的连接初始化和调度回调在指令模型里生成了主机控制记录、两项空 TX 描述符及事件 0 的时隙。短包时隙预算为 966 µs，覆盖 7.5、15 和 30 ms 三种间隔和粗时钟回绕。Rust 的连接层固定使用首个数据锚点派生后续时隙，并单独回归了 16 位事件计数回绕和对应的 CSA1 频道状态。[主机数据事件](../../chips/freqchip/fr802x/common/src/radio/connection/central.rs)

在本目录运行以下回归。

```sh
cargo test --locked --offline --manifest-path ../../Cargo.toml \
  -p fr802x-common --features radio-initiator --test direct_initiation
cargo test --locked --offline --features ble-central-radio-records --test connection
```

## BLE 1M 主机 SRAM 探针

`fr8029d-ble-central` 从 FR8029D SRAM 启动，先扫描指定外设并建立 LE 1M、CSA1 连接。收到首个有效数据包后，经固定 ATT 通道发送 MTU 请求。本端使用 23 B，收到有效 MTU 响应且发送描述符归还后，主动发送 `LL_TERMINATE_IND` 并等对端确认。

被动扫描和连接发起各最多 64 个窗口。窗口每 25 ms 开始一次，每次监听 12.5 ms。发起预算约 1.6 秒，覆盖发现对端后的后续广播。该配置只由本 FR8029D SRAM 独立探针选用，FR8029DP 的默认 8 窗口和 FR8029D HCI 后端不变。发射描述符已归还却找不到匹配广播时停机。建立连接和交换 MTU 分别最多等待 8 和 16 个数据事件。若对端发起版本交换，探针回复一次版本指示。若外设发起能力查询，探针回复不启用任何可选特性的掩码。若对端请求改变连接参数，固定时序探针回复扩展拒绝并沿用当前参数。已按时完成 MTU 交换时，最多再等待 4 个事件发完这些控制回复并确认，不延长 MTU 响应期限。等待主动断开确认时沿用本连接的 5 秒监督超时，从事件边界计入。取消时，如果连接已建立且之前发送的包已收到确认，探针先主动断开。发送持续未确认或调度失败时复位本地基带，外设可能要等监督超时才能恢复广播。

```sh
cargo build --locked --offline --release --target thumbv8m.main-none-eabi \
  --bin fr8029d-ble-central --features ble-central-sram-probe
```

调试器按 ELF 装载 SRAM，在特权 Thread mode 用 ELF 向量中的 MSP 和入口启动。原向量需指向 SDK 应用入口 `0x10002000`。在启动前把以下测试输入写入从 ELF 取得的 `__diagnostics_start`。字序从 0 开始，每字 32 位。对端填写当前实际广播地址，字节顺序按空口排列。每轮用新的随机数据接入地址和 24 位 CRC 初值。

| 字序 | 输入 |
| --- | --- |
| 16 | ASCII `TX1M` 的小端整数，最后写入，授权本轮发起 |
| 17 | 对端地址前 4 字节 |
| 18 | 低 16 位为对端地址末 2 字节，第 16 位为地址类型，公开为 0，随机为 1 |
| 19、20 | 数据接入地址、CRC 初值 |
| 21 | 从 0 开始。调试过程中写入 ASCII `STOP` 的小端整数可取消 |

表中的输入会在探针结束前清除。结果首字为 `FC1M`。字 1 为状态。

| 状态 | 含义 |
| --- | --- |
| 1、6 | 运行中。MTU 已交换且主动断开已确认。 |
| 4、15、17、18 | 事件超时、基带故障、接收描述符异常、错过调度时刻。 |
| 21–27 | 输入无效、建链参数无效、发送描述符已归还但无匹配广播、未扫到对端、连接请求未完成、未收到有效数据、已取消。 |
| 28–31 | MTU 交换超时、主动断开未获确认、对端主动断开、发送队首或描述符异常。 |

字 2–6 为扫描、发起、数据时隙、有效数据和丢弃计数。字 7、8、10、11 记录调度状态、故障、槽标志和复位错误。字 12–14 记录首个锚点、发起描述符归还次数和首个有效数据包的事件编号。字 22–26 记录数据阶段提交、描述符归还、对端 ATT MTU、主动断开是否收到确认及对端主动断开的原因。 字 22、23 也包括链路层控制回复。

基于 `14cbf18` 开发工作树的 Cortex-M33 release ELF 装载量为 9,112 B，诊断区 256 B，主栈预留 4 KiB。ARM 指令和寄存器模型共通过 23 个场景，包括正常交换、响应早于 ACK、重复响应、错误通道或 MTU、无发送确认、取消、对端主动断开和基带故障。运行编号为 `fr29-central-exchange-2postdts`，ELF SHA-256 为 `e8f2ef8ab9e7a366216e43bf0608bc8469b0721d0ff3188a17fe6892eb59b901`。当时的 FR8029D 实机和栈水位均未验收。[探针入口](src/fr8029d_ble_central.rs) · [系列连接态收发](../../chips/freqchip/fr802x/common/src/radio/hardware/central_probe/exchange.rs)

**FR8029D DEV0.2 / Mac 1M 复测。** 运行编号 `fr29d-central-diag.nvbnb6vY`，基准提交 `14cbf18`。旧探针在不同的已同步连接中先后漏回版本指示、连接参数请求和外设能力请求，发送描述符能归还，但未收到 ATT MTU 响应。更新后 ARM 指令及寄存器模型通过 32 个场景，包含迟到控制请求、前一帧仍未确认和有界结束。最终实测使用带首批 RX 记录的裸机 SRAM release ELF，SHA-256 `dd0a91de76f3eba57d76b7d98839154822d244b2947a19cca906ee119b997bfc`，同一台 Mac 共完成 4 轮发起。3 轮收到版本和能力请求，4 个发送描述符均获确认，完成 MTU 23 B 交换和主动断开。另 1 轮在发起阶段未完成，尚未进入 ATT。

参数请求拒绝已过模型回归，最终 4 轮未再次收到该请求，不能算实机通过。完整 GATT 的服务发现、特征读写、Notify、稳定重连和实测栈水位尚未验收。全程未写 Flash，退出探针后恢复运行 SDK v0.3.6。1 MiB 全片回读与试前基准逐字节一致，SR1/SR2 为 `0x7C/0x02`。

**发起窗口复测。** 运行编号 `fr29d-init-window.XduoRvnX`，基准提交 `14cbf18`。旧版 8 个发起窗口从第一窗到最后一窗结束共 187.5 ms，短于此前 Mac HCI 记录中的一组 270 ms 可连接广播间隔。相同的 ARM 指令与寄存器模型中，旧版返回 25，修复版在第 11 个窗口发起成功。最终 ELF 的 SHA-256 为 `e63664061f3a1b6024626d1c49a5f13840bf0e3b75d47dfa4667bcd274b0ea4f`。34 个模型场景全通过，含第 9 窗口取消、64 窗口结束和异常描述符归还。FR8029DP 的裸机、FreeRTOS 构建及 GATT Client 任务模型通过，默认窗口不变。

同一块 FR8029D DEV0.2 和同一台 Mac 交替跑旧、新 SRAM 探针各 6 轮。旧版 3 轮状态 25、3 轮状态 26。新版 6 轮均完成连接请求发送，其中 1 轮完成 MTU 23 B 交换及主动断开，另 5 轮仍是状态 26。受控补测让前 8 个窗口不发起，3 轮均在被动发现后的 367.5–764.4 ms 收到目标广播并完成连接请求发送，随后仍未收到首个有效数据包。延长窗口只修复等广播的预算，不修复首次同步。镜像和逐轮记录在运行清单中。全程未写 Flash，SDK v0.3.6、1 MiB 全片回读与 `0x7C/0x02` 写保护保持一致。

**首个数据事件定位。** 运行编号 `fr29d-first-sync.U8NvMUx1`，基准提交 `14cbf18`，FR8029D DEV0.2 与同一台 Mac 固定 LE 1M，仅运行 SRAM 探针。22 轮中，17 轮已完成连接请求发送但未同步，1 轮未完成请求发送，4 轮至少收到首个有效数据包。Mac 同一测试地址的建链日志只出现在这 4 轮。链路状态 26 的轮次没有进入 ATT，不能据此归因于 Mac 应用。探针实测的 CSA1 前八个频道为 11、22、33、7、18、29、3、14。连接请求 TX 缓冲的 WinOffset 模板仍为 0，这一回读不能证明基带实际发出的 WinOffset。

首个数据锚点交替试 `0`、`±625 µs`、`±1,250 µs`，未得到稳定改善。发射优先模式将 RX 控制字由 `0x000E` 试为 `0x004E`，三轮仍不能同步。失败时测到的 ANT_RXEN 高电平约 147–153 µs，没有随预期明显拉宽。两处都只改实验镜像，未改固件默认参数。下一步需核对实际空口的 CONNECT_IND、首个数据帧和外设响应。三组实验退回 SDK v0.3.6 后，1 MiB 全片回读均与基准一致，写保护 `0x7C/0x02`。各组 ELF 摘要和实测数据见运行清单。

**发起连接的发射功率索引。** 运行编号 `fr29d-anchor-replay.OBdWL7Er`，FR8029D DEV0.2 主机、同一台 Mac 外设、LE 1M。SDK v0.3.6 的 `rf_init_custom` 将 `max_txpwr_index` 写入 `rf_api + 0x2e`，ROM 在发起连接前将它写入控制记录的字节偏移 `0x1a`，板端读到索引 7。原 Rust 发起流程从被动扫描复制控制记录，此处为 0。现将发起时的索引设为与这块板的 SDK、Rust 连接态相同的 7。该值为索引，实际发射功率未测量。SDK 在同一块板上临时从 SRAM 调用原厂建链接口，板端收到成功指示，Mac 也记录到建链。另用 ROM 指令复算此前 21 个已发出请求的轮次，在 30 ms 单连接条件下，未偏移的首个锚点全部与 Rust 一致。

两批共 12 对实测，每对复用相同的访问地址和 CRC 种子，不同对更换种子，并交替旧、新镜像的执行顺序。每轮复位后通过 J-Link 加载 SRAM 探针，按实际测试地址对齐 Mac 建链日志。

| Rust 发起控制记录 | 已完成请求发送 | 板端收到有效数据且 Mac 报建链成功 | MTU 23 B 交换完成并确认主动断开 |
| --- | ---: | ---: | ---: |
| 原索引 0 | 12/12 | 1/12 | 1/12 |
| 修复后索引 7 | 12/12 | 12/12 | 10/12 |

修复版另两轮在首次同步后分别返回 28（MTU 交换超时）和 4（等待超时），两轮均提交了 3 个发送描述符，仅 2 个归还。Mac 在建链后约 5.34 s 和 5.11 s 记录断开。该探针只交换 MTU 并主动断开；完整服务发现、特征读写、Notify 及同一固件运行中连续重连仍待实机验收。修复镜像 SHA-256 为 `8853dd02617971cb5d72ff784056c92308bc3fc48a4359a136a5c600fd6a67da`。两批结束均恢复 SDK v0.3.6，1 MiB 全片回读逐字节一致，SR1/SR2 为 `0x7C/0x02`。

**建链后第 3 个发送描述符。** 运行编号 `fr29d-tx-third.BAdyB3xF`，FR8029D DEV0.2 为 Central，同一台 Mac 为 Peripheral，LE 1M、30 ms 连接间隔。上一批两条失败记录只保存了描述符计数。本次对重现的两条失败按连接时间和 HCI 句柄配对，结果如下。

| 板端 J-Link | 同一连接的 Mac PacketLogger |
| --- | --- |
| 第 1 个描述符是 ATT MTU 请求，第 2 个是连接参数拒绝，第 3 个是 6 B 的 `LL_VERSION_IND`。前两个已归还。第 3 个入队后，直到第 17 个事件结束都没有归还。 | 两轮都收到了 MTU 请求，读取对端版本分别在建链后 5.17 s、5.15 s 超时，断开原因均为 `0x08`。 |
| 另一轮的版本描述符在事件 15 归还。旧探针到达 MTU 等待期限，发起主动断开。 | 版本查询在建链后 462 ms 成功，随即查询对端能力，最后收到断开原因 `0x13`。 |

同一次采到射频门控的成功对照中，第 3 个描述符同为版本回复，事件 5 的 TX 使能脉宽约 235 µs，描述符随该事件归还。两条版本超时的 HCI 记录没有链路层空口帧；只能确认板端未观察到 ACK，无法判定当时版本帧是否发出或 ACK 是否在回程丢失。

现将探针的 ATT 等待与版本／能力回复的链路层重传分开。等待这类描述符归还时允许基带在一个连接监督周期内重传，归还后给 Mac 后续协商留出 16 个连接事件；普通空包不续期，重复请求也有总上限。离线回归覆盖迟到 ACK、版本成功后再查能力、始终无 ACK。运行 `cargo test --manifest-path devices/Cargo.toml -p fr802x-common --features radio-initiator --lib` 可重放这两类时序。

最终 SRAM 验收镜像关闭射频引脚采样，同一次开机连续发起 **12 轮**连接，使用逐轮变化的测试载荷。每轮均重新发现服务、特征及 CCCD，读到 `FR29READ`，订阅后写入 20 B，同时收到 Write Response 和逐字节相符的 Notify，最后主动断开并确认终止描述符归还。每轮都是 10 个描述符提交、10 个归还。之前的中间版在关闭门控采样的 8 轮中有 1 轮未收齐首个有效数据包，发生在 GATT 之前。这里验证了 Rust 射频后端上的独立 SRAM 程序。完整 TrouBLE Host 的板测见下节。最终验收 ELF 的 SHA-256 为 `632cae76cb2bc7a87a3eff6a6258624baba713f659a2915432b2b27c3e5fe0c8`。复位返回 SDK v0.3.6，1 MiB 全片回读与基准逐字节一致，SR1/SR2 为 `0x7C/0x02`。

### HCI 主机射频后端

可选的 `ble-central-board` 将 FR8029D 的 LE 1M 被动扫描、直接建链和 27 B 链路层收发接进现有 HCI 后端。寄存器夹具覆盖完整 31 B 广播数据、HCI Central 建链事件、ATT 载荷经 ACL 双向交付、描述符确认后归还发送额度、重复包过滤、无对端超时、断开后重新扫描和取消建链后切到从机广告。主机路径当前验证单连接和 CSA1，扫描提供未测得的 RSSI（127），未验证主动扫描、主机加密或 2M。

```sh
cargo test --locked --offline --features ble-central-board,ble-gatt-event-driven --test board_radio
```

现有裸机和 FreeRTOS 的普通 XIP 验收预算分别是 68 KiB 和 72 KiB。下面的 A/B 主从入口有独立的链接预算。FR8029D 主机实测见下表。FR8029DP 仍待实板验证。[寄存器夹具](tests/board_radio.rs) · [HCI 后端](src/central_board_radio.rs)


**FR8029D DEV0.2 完整主从固件验收。** 测试从 Flash 槽 A 启动主从镜像的 Central 角色，连接同一台 Mac 提供的 GATT 外设。每轮重新扫描、建链并发现服务及特征，验收客户端额外读回 8 B 的 `FR29READ`。随后订阅、带响应写入逐轮变化的 20 B，逐字节比对 Notify，并核对后续 20 + 7 B 的两条通知。每版从启动起计前 12 次尝试，期间暂停 SWD 轮询，最后一次性取回板端结果。

| Flash 验收镜像 | 完整交换 | Mac 读取 / 20 B 带响应写入 | 验收 ELF SHA-256 |
|---|---:|---:|---|
| 裸机 + TrouBLE | 12/12 | 12 / 12 | `3a4095bdb6359ac3fb1958f56176845f85e1127562d5df61d9dd8b48ef71b1d7` |
| FreeRTOS + TrouBLE | 12/12 | 12 / 12 | `c64ddbdf2ddea063bc75be818c278e72cb0567da577bd40d26ee436141941620` |

发起时隙的描述符准备可能耗尽剩余提前量。共享后端现在预先准备独立的数据连接控制区，在提交时重新读取基带时钟，取得锚点后立即安排第一个数据事件。若 E0 已过期，按原锚点和跳频序列尝试下一个连接事件，收到对端有效包后才报告已连接。FreeRTOS 故障注入的 12 轮都抑制了 E0，11 轮在 E1 收到首包，1 轮在 E2 收到，全部完成读写回显。Mac 对照期间有 15 ms 周期的其他蓝牙连接。回显验收客户端选用 31.25 ms 连接间隔，保留 720 ms 链路监督和 5 秒整轮交换上限。板上门控探针和正式验收分别运行。临时引脚采样能观测收发使能，无法还原历史故障的空口包。

本地证据编号 `fr29d-central-schedule.ipG0ZkyY`，源码基线 `14cbf1848d861d7c68da005c20fccb95dcb243c8` 加本地修改。两份镜像均由 `build-radio.sh --role dual --offline` 的 release 配置构建，特性为 `boot-slot-a`，FreeRTOS 另启用 `ble-gatt-freertos`。验收副本包含读取断言和逐轮结果计数。本地 `make check`、射频和主从角色离线回归、两种运行时的 release 构建均通过。测试后恢复 SDK v0.3.6，写保护全字节回读 SR1=`0x7C`、SR2=`0x02`，1 MiB 全片与备份逐字节相同，SHA-256 为 `072524958e690a560a70e50ef64ac6d3992aaa8c908ff240d7042cc0d577b5ed`。

归档中的 `rounds.tsv` 在两版第 1 至 12 轮均记录板端完成码 `0x3000`。下表按轮次列出 Mac 应用日志中从回复 8 B 读取到回复 20 B 写入的时间差（ms），其中包含订阅步骤。

| 运行时 | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 | 9 | 10 | 11 | 12 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 裸机 | 252 | 341 | 283 | 283 | 282 | 188 | 188 | 189 | 283 | 187 | 344 | 282 |
| FreeRTOS | 343 | 312 | 188 | 187 | 188 | 218 | 189 | 219 | 283 | 184 | 285 | 282 |

合入时从主线单独重建了两种 release 镜像。槽 A 裸机 payload 为 116,416 B，FreeRTOS 为 119,464 B；工作树归档的对应常规镜像分别为 116,424 B 和 119,464 B。两组 payload 的摘要分别有差异。上表的空口结果对应表中两份带读取断言的验收 ELF。

#### 主机逐轮读取校验（2026-12-16）

[回显客户端](../../crates/ble-host-trouble/src/central_probe.rs)每轮重新发现服务、特征和 CCCD。特征必须可读、支持带响应写入和 Notify。先读取当前句柄，恰好返回 8 B 的 `FR29READ` 才能订阅。TrouBLE 报告实际复制的长度，缓冲多留 1 B，避免把前八字节相同的长值误判为通过。此约束只适用于回显验收服务。

在仓库根运行 [Mac 测试外设](../../scripts/ble_peripheral.swift)：

```sh
swift devices/scripts/ble_peripheral.swift --timeout 120 --rounds 12
```

`--rounds` 逐轮检查同一主机从偏移 0 读取、订阅、带响应写入 20 B、提交回显、再写入 2 B 触发 20 + 7 B 通知、取消订阅。省略 `--rounds` 仅用于交互调试。Mac 提交通知后，还要核对板端 `FR29_ROLE_STATUS` 的完成数和失败数。板端收到写响应并逐字节匹配所有通知才计成功。

离线回归覆盖漏读、读错一字节、短值、正确前缀带尾字节、ATT 拒读、换连接或换对端借用读取结果。[主从切换回放](tests/dual_runner.rs)第一轮成功，切回主机后更换句柄并返回错值，计数保持一次成功、增加一次失败，未写入 CCCD 或业务数据。

FR8029D DEV0.2 板测，源码基线 `0fe1dc6` 加本次读取校验改动，私有记录 `fr29-read-0fe1dc6-lmJiIEPv`。两版均使用 `build-radio.sh --role dual --offline --features boot-slot-a` 的 release 镜像，FreeRTOS 追加 `ble-gatt-freertos`。固定 LE 1M、短包，同一台 Mac，每版从启动后的首次尝试开始计数，交换期间不轮询 SWD。

| 槽 A 主机 | 发现并读取 | 20 B 写响应和回显 | 20 + 7 B 通知 | 板端成功 / 失败 | 应用载荷 | ELF SHA-256 |
|---|---:|---:|---:|---:|---:|---|
| 裸机 | 12/12 | 12/12 | 12/12 | 12 / 0 | 117,824 B | `d853b33ef70377069e2d2440ea71278be1f5e6e0030550d0759dc48008dc458e` |
| FreeRTOS | 12/12 | 12/12 | 12/12 | 12 / 0 | 120,880 B | `f97d7a42d60acee6699b0b1afd92b95ef8a7ded8955fa552e9cdcf21e41adc11` |

每版 Mac 记录 12 次读取、24 次写响应（20 B 和 2 B 各 12 次）、36 次通知入队及 12 次取消订阅。两版序号均连续为 1 至 12。J-Link 读到的槽 A 向量表地址均为 `0x10006000`，故障寄存器 CFSR 和 HFSR 均为 0。

两版分别恢复 SDK v0.3.6 并复位。测试前与两次恢复后，Flash 空闲时 SR1/SR2 均为 `0x7C/0x02`（掩码均为 `0xFF`）。两次独立物理回读均为 1,048,576 B，与测试前全片备份逐字节一致，SHA-256 为 `072524958e690a560a70e50ef64ac6d3992aaa8c908ff240d7042cc0d577b5ed`。本次 `make check`、主机及角色回归、16 项板级射频回放与 Swift 自测均通过。漏读和错值在离线回归中注入。

#### 下载中退出维护与主动取消（2026-12-16）

FR8029D DEV0.2，源码 `1be7e6b`，私有记录 `fr29-handoff-1be7e6b-Jh7DfLBx`。两版均从槽 A 启动，使用[逐轮读取校验](#主机逐轮读取校验2026-12-16)中的主从版 release 配置和相同 ELF，固定 LE 1M、短包。每版执行一次完整切换，中途不复位。下表的三个状态字依次是角色阶段（1 主机、3 维护）、成功数、失败数。Mac 先作回显外设，再作 OTA 客户端，最后重新提供回显服务。

| 检查点 | J-Link 操作与板端状态 | Mac 结果 |
|---|---|---|
| 主机基线 | `FR29_ROLE_STATUS` 为 `[1, 1, 0]`。向 `FR29_ROLE_REQUEST` 写 `1` 后进入维护 | 完成第 1 轮回显，随后连接维护服务 |
| 下载中 | 已应答 4,110 B 时写 `2`，请求已消费，仍为 `[3, 1, 0]` | 原连接继续写到 4,410 B，主动断连 |
| 断连挂起 | 再写 `2`，请求已消费，仍为 `[3, 1, 0]` | 重连，`RESUME(4096)` 成功，继续到 4,621 B 后再次断连 |
| 显式取消 | 确认仍在维护，写 `3` 丢弃挂起的未发布传输，返回 `[1, 1, 0]` | 重新广播，在回显特征前增加只读特征 |
| 恢复扫描 | 主机重新连接，最终 `[1, 3, 0]`，CFSR 和 HFSR 均为 0 | 第 2、3 轮均重新发现服务，读取 `FR29READ`、订阅、20 B 带响应写入及 Notify 回显、20 + 7 B 分片通知通过 |

每次请求退出后约 0.37 s 和 1.18 s 各采一次状态，结合续传确认进度未丢失。使用 [OTA 工具](../../scripts/ble_ota.swift)的台架副本，每次写 15 B 数据，在指定进度暂停并控制断连。取消通过板端调试入口发起，未发送 `FINISH`。切回主机后，[回显工具](../../scripts/ble_peripheral.swift)的台架副本在同一服务内先注册 `2f8029d4…b251` 再注册原特征。实机验证了服务表变化后的读写，未抓取 ATT 句柄数值。换句柄断言见[离线回放](tests/dual_runner.rs)。

| 槽 A | 应用载荷 | 静态 RAM（.data + .bss） | 栈预留 | 安装全片 SHA-256 |
|---|---:|---:|---|---|
| 裸机 | 117,824 B | 1,576 B | MSP 30,464 B | `1060256523079d10e076e7c5969d373e32476bf648fcae8ed180911d6d58dc33` |
| FreeRTOS | 120,880 B | 1,924 B | MSP 1,792 B，BLE 29,696 B，Idle 1,024 B | `ccdb29d4029414d98211f02e2c75beac41e3c2649c901ccd253d48270e0d3362` |

两版都另有 256 B 诊断区。本次未测运行时栈水位。离线通过 57 项，其中 2 项镜像回放使用本次主从版槽 A 及归档配套镜像。

裸机切换验证结束后，额外尝试从映射地址读取临时镜像，在 `0x10000004` 读取失败。本轮不对取消后 B 槽残留数据的内容作结论。每版分别恢复 SDK v0.3.6 并复位，独立物理回读 1,048,576 B，与测试前备份逐字节一致，SHA-256 为 `072524958e690a560a70e50ef64ac6d3992aaa8c908ff240d7042cc0d577b5ed`。写入前和两次恢复后均在 Flash 空闲时核对 SR1/SR2 为 `0x7C/0x02`，掩码均为 `0xFF`。

#### 被动扫描窗口超时与 OTA 维护切换（2026-12-08）

在 FR8029D DEV0.2 上，从 `3c67d07` 构建裸机和 FreeRTOS 两份主从版 Flash 槽 A release 验收镜像。通过 J-Link 置位一次性开关，等基带实际报告一个扫描窗口完成，再对驱动屏蔽该窗口的完成通知，直到固件自身的超时处理触发。两条故障路径分别复位后测试，每版每条路径只注入一次。Mac 在扫描恢复测试中广播测试服务，在维护测试中扫描并连接开发板。

| 运行时 | 正常对照 | 丢失一次完成通知后重新发现 Mac | 超时后切入 OTA 维护供 Mac 连接 |
|---|---|---|---|
| 裸机 | 完成一次 GATT 交换，另行切换维护后 Mac 连上并发现可写 OTA 特征 | 失败，24 秒内后续完成窗口为 0 | 失败，维护请求仍挂起，Mac 扫描超时 |
| FreeRTOS | 完成一次 GATT 交换，另行切换维护后 Mac 连上并发现可写 OTA 特征 | 失败，24 秒内后续完成窗口为 0 | 失败，维护请求仍挂起，Mac 扫描超时 |

两版都记录射频后端错误 `18`、应用故障 `4` 和停止状态 `0x80000000`。角色心跳在两次采样间保持不变，维护请求读回仍为 `1`。扫描超时清理射频后，[后端](src/central_board_radio.rs) 因扫描态没有连接事件而返回错误，[角色循环](src/ota_roles/runner.rs) 随之退出。此次注入验证了漏报后的软件行为；自然发生频率待测。

私有验收记录 `fr29-dual-scan-3c67d07-rCmZTeHy` 含注入补丁、Mac 日志、J-Link 快照和回读。槽 A 验收载荷 SHA-256 分别为裸机 `590c84cdce53231300a1c7bc59f3aca290c740df8127c834af068de62e12b3fb`、FreeRTOS `1a24271b94e01b07d43e99afd053645799c02e25db70f72d6a5ac2c3c6ab213f`。

两版测完分别恢复 SDK v0.3.6。每次经 J-Link 独立回读 1,048,576 B，全片均与测试前备份逐字节一致，SHA-256 为 `072524958e690a560a70e50ef64ac6d3992aaa8c908ff240d7042cc0d577b5ed`。两次最终空闲写保护状态均为 SR1=`0x7C`、SR2=`0x02`。

#### 被动扫描超时恢复复测（2026-12-08）

在 `3c67d07` 上应用本次修复。窗口超时后，共享后端复位基带调度器，用原扫描参数重建控制记录和接收队列，并从当前时钟安排下一窗口。扫描期间的 HCI 会话继续有效。发起连接和已连接数据时隙保留各自的故障处理。

FR8029D DEV0.2 使用 Flash 槽 A 的 `--role dual` release 镜像，FreeRTOS 另启用 `ble-gatt-freertos`。同一台 Mac 与 J-Link 先验证正常扫描和维护连接，再分别复位、对单个被动扫描窗口屏蔽完成通知，独立测试重新发现 Mac 和转入 OTA 维护。注入点只存在于验收副本。下表的窗口数取自恢复后完成一轮 GATT 交换时的快照。

| 运行时 | 后续完成窗口数 | 与 Mac 的 GATT 交换 | 超时后 Mac 访问 OTA | 验收槽 A 载荷 SHA-256 |
|---|---:|---:|---|---|
| 裸机 | 21 | 1/1 | 已连接并发现可写特征 | `bbc7724d0a298421b42efc103135318c6f8a39c3e60a14bd75382041afbccbca` |
| FreeRTOS | 13 | 1/1 | 已连接并发现可写特征 | `4bbf883927737ead24cbd49176478bb9700776b696927de9321047a2c6324412` |

FreeRTOS 前两次采集分别因 SWD 快照读取失败和探针重新连接失败而中止，两次均恢复 SDK 并回读。最终使用持续连接的 J-Link 采集状态，保留同一镜像和一次性注入开关。两版的维护请求均被消费，Mac 发现维护广播、连接并发现可写 OTA 特征；角色心跳继续推进，后端和应用故障码均为 0。本次维护验收止于特征发现。每版结束后恢复 SDK v0.3.6，独立回读 1,048,576 B，均与备份逐字节一致，SHA-256 为 `072524958e690a560a70e50ef64ac6d3992aaa8c908ff240d7042cc0d577b5ed`；写保护 SR1=`0x7C`、SR2=`0x02`，均按全字节核对。

新增两条板级 HCI 离线回归，修前均返回 `Backend(18)`，修后覆盖丢弃过期接收数据、再次上报对端和停止扫描后启用维护广播。16 项射频回归、4 项角色回归、两份常规主从 release 构建通过。私有验收记录 `fr29-scan-recovery-3c67d07-DQQnHYxK` 含镜像、注入补丁、Mac 日志、板端快照和全片回读。

#### 20 B 带响应写入在链路层 ACK 前断开（2026-12-08）

基于 `8ed57f6`，FR8029D DEV0.2 的两份验收镜像均从 Flash 槽 A 启动，使用 `build-radio.sh --role dual` 的 release 配置，FreeRTOS 另启用 `ble-gatt-freertos`。板子作为 Central 向同一台 Mac 写入。J-Link 置位一次性开关，等待首个 20 B ATT Write Request 进入发送描述符，然后抑制该连接后续射频时隙。固件自身的 720 ms 监督超时触发断链。Mac 首次订阅后暂停广播，断开后重新广播，两次连接之间开发板保持运行。

| 镜像 | 旧 / 新发送令牌 | 抑制时隙数 | 重连前 Host 断开事件数 / 原因 | 旧 / 新 ATT 写成功数 | 验收槽 A 载荷 SHA-256 |
|---|---:|---:|---|---:|---|
| 裸机 | 10 / 20 | 23 | 1 / `0x08` | 0 / 1 | `97968fbbb0e82b2b8b9a2e7a571986d410c545563ff48a5c00bd3599b49207b5` |
| FreeRTOS | 10 / 20 | 23 | 1 / `0x08` | 0 / 1 | `5cb8452fb3284f2918a3075c8fd48796d40bc5df6f22da0f963fa8373a605ca5` |

两版的旧请求进入描述符时及清理前均为 `DONE=0`，旧令牌完成数为 0。Mac 在旧连接上收到 0 次写入、排入 0 条通知；板端交换失败。恢复广播后，两版都重新发现服务并订阅，改用序号 2 写入 `02 03 04 05 06 07 08 09 0A 0B 0C 0D 0E 0F 10 11 12 13 14 15`。新令牌完成一次，Mac 返回写响应并发送 Notify，板端校验了完整的 20 B 回显。此次注入覆盖提交后、首个可发射时隙前的断链。对端已经执行写入但返回的空口 ACK 丢失，属于另一种交付结果不确定的场景。

两版测试后分别恢复 SDK v0.3.6，独立回读 1,048,576 B，与试前备份逐字节一致，SHA-256 为 `072524958e690a560a70e50ef64ac6d3992aaa8c908ff240d7042cc0d577b5ed`。试前和两次恢复后的空闲状态均为 SR1=`0x7C`、SR2=`0x02`（两寄存器掩码均为 `0xFF`）。私有验收记录 `fr29-ack-loss-8ed57f6-zHPINQxZ` 包含注入补丁、验收镜像、Mac 日志、J-Link 快照和全片回读。

### 裸机和 FreeRTOS 的两种 A/B OTA 镜像

板级验收入口用 `build-radio.sh --role peripheral` 或 `--role dual`。两个入口都使用 layout-v2 A/B OTA。预置摘要版默认使用 LE 1M 短包。签名版在 OTA 维护连接上默认协商 PHY 和包长，见[仅从机](#t3-签名长包实测)和[主从版](#t3-主从版签名长包)。主从版在同一个 Host 上先扫描 Mac 测试服务，再执行带响应写入和 Notify 校验。它用独立的 Flash 和栈预算。构建脚本对主从版固定使用 8 个 TrouBLE L2CAP 接收槽，对仅从机版固定使用 2 个。共享 GATT Client 的离线回归验证服务和特征发现、订阅、20 B 写入回显和连续两条通知。进出 OTA 后再连同一对端时，夹具更换特征和订阅句柄，验证重新发现及丢弃旧句柄通知。[共享客户端](../../crates/ble-host-trouble/src/central_probe.rs) · [角色联测](tests/dual_runner.rs)

在本目录执行。先准备要让本次实验接受的目标槽 ELF 和板级测试 ID，再选择当前镜像的槽。取 FreeRTOS 版本时，在同一组特性中追加 `ble-gatt-freertos`。构建脚本会验证目标 ELF 确实链接在对侧槽。

```sh
FR29_OTA_DEVICE_ID="$BOARD_ID" FR29_OTA_AB_ELF="$SLOT_B_ELF" \
  sh build-radio.sh --role peripheral --offline --features boot-slot-a
FR29_OTA_DEVICE_ID="$BOARD_ID" FR29_OTA_AB_ELF="$SLOT_B_ELF" \
  sh build-radio.sh --role dual --offline --features boot-slot-a
```

主从参考镜像默认请求 Central。板级测试通过 SWD 写入 ELF 符号 `FR29_ROLE_REQUEST`，`1` 进入维护并授权本次预置 OTA 镜像，`2` 在安全退出时恢复 Central，`3` 显式丢弃已挂起且未发布的传输后请求退出。`FR29_ROLE_STATUS` 的三个字依次是角色阶段、成功回显轮数和失败轮数。若启动日志暂不可用，板端进入维护广播，写入仍需本地授权。这个入口服务于开发板验收，产品需接入可操作的维护入口和独立的发布授权。

预置摘要参考版的四种组合在 A、B 槽分别链接并提取了 OTA payload。下表记录签名传输接入前的基线。A 槽复建时，仅从机版负载逐字节一致，裸机和 FreeRTOS 主从版分别增加 72 B 和 64 B。表中的静态 RAM 是 `.data` 起点到 `.bss` 末尾，栈是链接预留。另有 256 B 诊断区，FreeRTOS 两版另有 1,024 B 空闲任务栈。Host 的局部对象和收发队列所需的运行栈随主从版增加，需测实机水位。

| 运行时 | 角色 | Flash payload | 静态 RAM | MSP 预留 | BLE 任务栈预留 |
| --- | --- | ---: | ---: | ---: | ---: |
| 裸机 | 仅从机 | 80,840 B | 2,048 B | 22,272 B | — |
| 裸机 | 主从 | 115,716 B | 2,052 B | 30,464 B | — |
| FreeRTOS | 仅从机 | 83,872 B | 2,392 B | 1,792 B | 21,504 B |
| FreeRTOS | 主从 | 118,756 B | 2,396 B | 1,792 B | 29,696 B |

NOR 模型载入上述 8 份真实 payload，覆盖裸机和 FreeRTOS 的同角色升级、双向换角色、两种槽位方向和确认或回退，共 32 轮。每轮从 4 KiB 检查点续传，重发 FINISH，逐字节检查活动槽、FlashEnv、配置 A/B 和其他保留区。模型以当轮目标镜像生成授权摘要。开发板的 BLE 空口升级、写保护时序和栈水位仍待测。[角色入口](src/gatt_board_dual.rs) · [实际镜像回归](tests/ota_ab.rs)


### 独立发布签名清单

`ota-release-auth` 启用 FR8029D A/B 签名接收器。板端从已确认的运行槽派生目标槽和长度范围。部署方提供硬件类别、运行时、确认序号与 P-256 公钥。在接收器授权前，BEGIN、DATA、RESUME 和 FINISH 都会拒绝。FINISH 独立回读目标槽的 CRC-32 和 SHA-256，验证成功才发布试启动记录。

打包工具从 ELF 的链接符号取运行时、角色及目标槽。下面的命令在本目录执行，输出发布签名器使用的 72 B 正文。

```sh
python3 -B tools/pack_boot_v2.py release-manifest "$TARGET_ELF" "$CLASS_HEX" "$RELEASE_SEQUENCE" > release.manifest
```

| 字节偏移 | 字段 |
| --- | --- |
| 0–3 | Magic `MFU1` |
| 4–19 | 16 B 硬件兼容类别 |
| 20–21 | 布局编号，小端，FR8029D A/B 为 2 |
| 22 | 运行时，1 裸机，2 FreeRTOS |
| 23 | BLE 角色，1 仅从机，2 主从 |
| 24 | 目标槽，1 对应 A，2 对应 B |
| 25–27 | 保留，填 0 |
| 28–31 | 发布序号，小端，必须严格大于可信确认序号 |
| 32–35 | 镜像长度，小端 |
| 36–39 | 原始镜像 CRC-32，小端 |
| 40–71 | 原始镜像的 SHA-256 |
| 72–135 | ECDSA P-256 签名，32 B 大端 r 加 32 B 大端 s |

签名算法为 ECDSA P-256 与 SHA-256，签名前 72 B。每条签名分片使用 ATT Write Request，总值最多 20 B，格式为操作码、1 B 偏移、1–18 B 载荷。8 条分片组装完整的 136 B 签名包。

| 操作码 | 阶段 | 固件行为 |
| --- | --- | --- |
| `05` | 首次提交 | 收齐后回写响应。确认响应已由对端收到后请求断链，等控制器空闲再验签并重新广播。 |
| `06` | 每次重连复核 | 完整重放相同签名包。只做已验签包的指纹比对，复核成功才允许本连接的 BEGIN、DATA、RESUME 和 FINISH。 |

分片必须按偏移连续提交，同一份包的操作码须一致。断链清空部分分片并撤销连接的写授权。已接收的镜像仍可从 4 KiB 检查点续传。公钥验证发生在无活动连接的阶段，续传使用散列比对。

两种签名镜像分别通过 `ble-peripheral-signed` 和 `ble-dual-role-signed` 选择。构建时提供本镜像的 `FR29_RELEASE_CLASS` 和 `FR29_RELEASE_SEQUENCE`、65 B 非压缩 SEC1 P-256 公钥 `FR29_RELEASE_PUBLIC_KEY` 和测试板 ID `FR29_OTA_DEVICE_ID`。打包工具对照 ELF 拒绝重标硬件类别和序号。签名版按角色、运行时、A/B 槽及发布序号派生测试广播地址，便于 Mac 区分镜像并重新发现服务。

```sh
sh build-radio.sh --role peripheral --offline --features ble-peripheral-signed,boot-slot-a
sh build-radio.sh --role dual --offline --features ble-dual-role-signed,boot-slot-a
```

`ble-peripheral-signed` 与 `ble-dual-role-signed` 自动带上 `ble-gatt-dle`。OTA 维护连接从 LE 1M 开始，双方支持时可切换到 2M，链路质量下降时可请求回到 1M。调试时追加 `ble-gatt-1m-only` 固定 1M，仍支持长包。主从版在主机工作阶段仍按 LE 1M 调度，链路层数据载荷上限为 27 B。

[Mac 上传端](../../scripts/ble_ota.swift)每次发现 OTA 特征后重新计算 DATA 的固件字节数。取两种写入上限与 244 B 中的最小值，再减去 5 B 操作码和偏移。ATT MTU 为 23 / 247 时通常可发 15 / 239 B，中间值按实际容量发送，最后一包可更短。包长由本次连接的写入能力决定，不能从 PHY 推断。05、06 仍按上表分片，RESUME 按已提交的字节偏移续传。

构建 B 槽时改用 `boot-slot-b`，构建 FreeRTOS 时追加 `ble-gatt-freertos`。仅从机版正常广播，测试时通过 SWD 将 `FR29_OTA_ARM` 写为 `1` 开放 OTA 写入，写回 `0` 或复位即恢复关闭。主从版收到 `FR29_ROLE_REQUEST=1` 后暂停 Central 并进入从机维护。这个本地授权入口用于开发板。产品需接自己的维护和客户端授权入口。

同一硬件类别、A/B 布局和运行时可在两个角色之间双向升级。选择对侧槽镜像，发布序号必须高于当前确认版本。试启动失败时回退上一已确认槽及其角色。Mac 上传工具的 `--signed-proof FILE` 与原始槽镜像一起使用。Mac 先核对镜像长度、CRC-32 和 SHA-256，再提交签名分片。断线和重试时逐连接复核签名包。设备重启会丢失 RAM 中的验签缓存和续传上下文，需要重新提交签名包。

| 运行时 | 签名角色 | Flash payload（A／B 槽） | 静态 RAM | MSP 预留 | BLE 任务栈预留 |
| --- | --- | ---: | ---: | ---: | ---: |
| 裸机 | 仅从机 | 116,364／116,364 B | 2,048 B | 38,656 B | — |
| 裸机 | 主从 | 147,492／147,468 B | 2,052 B | 46,848 B | — |
| FreeRTOS | 仅从机 | 119,412／119,412 B | 2,392 B | 1,792 B | 37,888 B |
| FreeRTOS | 主从 | 150,516／150,556 B | 2,396 B | 1,792 B | 46,080 B |

以上数字取自基于 `14cbf18` 的开发工作树 Cortex-M33 release 链接结果。各镜像另有 256 B 诊断区，FreeRTOS 另有 1,024 B 空闲任务栈。仅从机配置的依赖图没有启用 Central、扫描或发起连接。复建时将外部接收队列环境变量设为 1，两个角色的构建入口仍分别采用 2 槽和 8 槽。8 份签名配置的槽镜像均通过链接，清单与 Rust 编码逐字节一致。这批回放曾用单代载荷和独立测试签名，仅作状态机记录。GATT 模型还覆盖混合分片拒绝、等待末片 ACK 后断链验签，以及纯从机丢失写响应后的重新广播和恢复写入。Mac 客户端通过离线自测。该批未做空口、计时和水位验收。新夹具的仅从机结果见下文，FR8029DP 产品待验。[签名 A/B 回归](tests/ota_ab.rs) · [主从 GATT 联测](tests/dual_runner.rs) · [从机 GATT 联测](src/gatt_runner/maintenance/tests/link.rs) · [共享签名接收器](../../crates/moteframe-ota/src/release.rs)

**T3 离线复核（2026-12-17）。** [签名夹具](tests/common/signed_images.rs)改用同一临时公钥构建序号 1 和 2 的两代镜像，并校验各自的发布清单和签名。32 条确认或回退路径通过。预置摘要版单独核对源镜像内的 40 B 清单。见[两代资源、反例和复跑入口](../../../docs/plans/2026-12-16-moteframe-test-matrix.md#13-t3-签名与回退)。上表保留原版本链接值。

### T3 签名升级实测

**旧版 1M 短包基线。** 2026-12-17，FR8029D DEV0.2，同一台 Mac 与 J-Link，记录 `t3-board-ff19a13-yuNhuXeD`。复用 `ff19a13` 工作树的 [T3 离线夹具](../../../docs/plans/2026-12-16-moteframe-test-matrix.md#13-t3-签名与回退)（`t3-offline-ff19a13-wO6RczPU`）。Rust 1.100.1、`thumbv8m.main-none-eabi` release、Flash XIP、仅从机 `ble-peripheral-signed`、`boot-slot-a` 或 `boot-slot-b`。FreeRTOS V11.2.0 另开 `ble-gatt-freertos`。两版各一次 Mac 完整上传，使用测试公钥和 SWD 维护授权。

| 运行时 | 槽 / 发布序号 | 载荷 | SHA-256 |
|---|---|---:|---|
| 裸机 | A / 1 | 116,428 B | `aa3b1e014c792a703c6f5ff87b7e91770e501db5009bc84a0480b65d5839986c` |
| 裸机 | B / 2 | 116,420 B | `193c936a4a444b37e391bfa297b683e2c4ddf30136bd357f734604fe5f403090` |
| FreeRTOS | A / 1 | 119,460 B | `c01ed528f091a40605c3e50e0f03eb549594cc613b091bc8f838242ed6373444` |
| FreeRTOS | B / 2 | 119,460 B | `9b6ab26e43b89290260d4857e3e7c03fecc4650d6b77d453c511b18d890e34b3` |

1. A 槽接收 136 B 签名包，断链验签，重连复核。数据每次最多 15 B。传至 4,500 B 主动断开，重连复核原包，从 4,096 B 续传到 FINISH。B 槽逐字节匹配目标。启动日志第 2 代仍确认 A，B 待试。
2. 启动管理器先记第 3 代已尝试，B 入口看门狗已开启。`confirm_running` 返回 1，关闭看门狗并确认 B。再单独发出 SYSRESETREQ，经复位入口重新进入 B（VTOR `0x10042000`）。两份 4 KiB 日志复位前后逐字节一致，最新仍为第 4 代。发布序号 2 由已确认槽摘要匹配的签名清单与 ELF 核对，与日志代次分开。
3. 回退分支只重放本轮 FINISH 后实读的两个启动日志扇区（`0x7C000..0x7E000`），未再上传镜像。在 B 入口确认看门狗处于复位模式，引导执行 SRAM 自循环，禁止应用确认。停止 SWD 轮询 13.6 秒后观察到 A（VTOR `0x10006000`），期间未手动复位。最新记录为第 3 代，确认 A，B 已尝试。13.6 秒是观察窗口。两条分支均核对整片，除启动日志外内容相同，FlashEnv、配置 A/B（合计 `0x3C000..0x42000`）与试前一致。

| 运行时 | P-256 验签 | Mac 断链至重发现 / 通道就绪 / 复核应答 | 数据上传含续传 | FINISH 应答 | 首次确认 |
|---|---:|---:|---:|---:|---:|
| 裸机 | 26,219,539 周期，1,092.48 ms | 1.619 / 3.071 / 4.272 s | 1,199.432 s | 4.499 s | 962,871 周期，40.12 ms |
| FreeRTOS | 33,860,741 周期，1,410.86 ms | 2.805 / 4.497 / 5.697 s | 1,230.269 s | 4.874 s | 977,464 周期，40.73 ms |

DWT 计数从 `verify_digest` 或 `confirm_running` 入口到返回地址，按 24 MHz 换算。首次确认在试启动时测量。首轮裸机 SWD 轮询未取得验签计数，两版均在回退后对同一签名包单独测验签，另用无断点的 Mac 授权流程计时至复核应答，未再发送 BEGIN。表中 Mac 计时从断链回调开始。若从发出第 8 片授权请求算到重新发现 OTA 特征并取得写入上限，裸机为 3.523 s，FreeRTOS 为 4.950 s，包含系统扫描和服务发现等待，无法据此确定板端恢复广播的精确时刻。每组一个样本，各段不可直接相加。

| 栈 | 预留 | A 启动到 FINISH 后剩余 | B 首次启动到确认后剩余 |
|---|---:|---:|---:|
| 裸机 MSP | 38,656 B | 11,124 B | 16,604 B |
| FreeRTOS BLE | 37,888 B | 10,312 B | 15,828 B |
| FreeRTOS MSP | 1,792 B | 1,648 B | 1,648 B |
| FreeRTOS Idle | 1,024 B | 944 B | 944 B |

MSP 在应用入口填充，任务栈用 FreeRTOS 填充值，按 4 B 扫描连续未改写区。BLE 任务栈两次均超过 512 B 门槛。水位只覆盖这两段运行，未测启动管理器和强制自循环的水位。

**探针异常。** 裸机 FINISH 和测栈后，临时回读器以 8 B 步长读取 116,420 B，尾段越界触发 HardFault。暂停在启动管理器选槽前，改用 1 MiB 回读，逐字节核对完整 Flash 及第 2 代原记录后继续。临时脚本增加长度保护，FreeRTOS 按 8 B 向上对齐读回，仅比较有效载荷。

**恢复。** 两版各自恢复 SDK v0.3.6、复位，再独立读取 1,048,576 B，均与试前备份逐字节相同。三份 SHA-256 均为 `072524958e690a560a70e50ef64ac6d3992aaa8c908ff240d7042cc0d577b5ed`。SR1/SR2 掩码 `FF/FF`，SDK 基线、试前、裸机恢复后、FreeRTOS 恢复后空闲读值均为 `7C/02`。未做反向、跨角色、错签拒绝、物理断电或 FR8029DP 验收。

### T3 签名长包实测

2026-12-17，记录 `t3-signed-dle-ff19a13-X7CslVi7`，基于 `ff19a13` 的工作树。与[旧版短包](#t3-签名升级实测)使用同一块 FR8029D DEV0.2、Mac、J-Link 和相同的 release 构建入口。仅从机 A→B，Rust 1.100.1，`thumbv8m.main-none-eabi`，FreeRTOS V11.2.0。测试签名、SWD 维护授权，A/B 均用 `ble-peripheral-signed`。四份实测载荷重新构建并逐字节比对一致。

**上传。** 每版各一次。下表从旧 15 B 到新 239 B，耗时从首包 DATA 到末包应答，包含一次断连、重连和凭据复核。初次授权、上传后留给 SWD 观测的 8 s 和 FINISH 分开计算。镜像长度不同，有效速度按目标载荷除以上传耗时计算。

| 运行时 | DATA 写入次数 | 上传耗时（s） | 有效速度（B/s） | FINISH（s） |
|---|---:|---:|---:|---:|
| 裸机 | 7,789 → 518 | 1,199.432 → 85.666 | 97.1 → 1,439.7 | 4.499 → 4.683 |
| FreeRTOS | 7,991 → 531 | 1,230.269 → 88.990 | 97.1 → 1,420.0 | 4.874 → 4.731 |

1. Mac 在授权、重连复核和断点续传时读到带响应 / 无响应写入上限 512 / 244 B，每次自动选 239 B。上传结束、FINISH 前，SWD 读到双向 LE 2M（PHY 低四位 5），双向协商 251 B，最大新收包 251 B。此处记录一次链路快照，不能推断整次上传一直使用 2M。
2. 累计应答 4,541 B 后断开，重连重放同一签名包，从 4,096 B 续传，重写 445 B。FINISH 后核对 B 槽和第 2 代待试记录。首次确认后第 4 代选择 B，独立系统复位后仍运行 B，启动记录逐字节不变。按 24 MHz 的 DWT 计数，裸机 / FreeRTOS 首次确认分别为 41.49 / 41.72 ms。FreeRTOS 首次确认后，OpenOCD 有一次未能识别 CPU，未开始读取启动记录。重新连接后从同一步回读成功。
3. 回退分支仅重放同一次上传的两扇区待试记录。在 B 入口用 SRAM 循环阻止确认，看门狗自动复位，回到 A，日志最新为第 3 代已尝试。确认和回退两条路径均全片核对两槽、FlashEnv 及配置 A/B。

**Flash 与 RAM。** 槽载荷和静态 RAM 均按字节计。静态 RAM（`__ebss - __sdata`）裸机 2,048 → 2,560，FreeRTOS 2,392 → 2,904，各增加 512。另有 256 B 诊断区。启动管理器未变。

| 运行时 | 槽 / 发布序号 | 载荷（B） | 增量（B） | 新载荷 SHA-256 |
|---|---|---:|---:|---|
| 裸机 | A / 1 | 116,428 → 123,384 | +6,956 | `81619a84de5a9e4a6429c54cb89a91c56608f573e3ad66b6004efd51d0aade50` |
| 裸机 | B / 2 | 116,420 → 123,336 | +6,916 | `51403a50f0d3c77c58d0f4f278770bf4753dfbd5cdba6e2a50ae2ef5a8560bd8` |
| FreeRTOS | A / 1 | 119,460 → 126,416 | +6,956 | `d3971515eddb4d629591e538af5dd0c82ae3092ff0752293cff72d09c374b9c4` |
| FreeRTOS | B / 2 | 119,460 → 126,368 | +6,908 | `b4ab35a8951efdd36cfc6f1cce0391e5d106ec08931787729b134d5a156a0ba1` |

**栈（B）。** 预留不变，按上节填充法扫描。裸机 MSP 与 FreeRTOS BLE 任务栈的 A 槽剩余均减少 3,008 B，B 槽首次确认后均减少 2,788 B。FreeRTOS BLE 任务最低 7,304 B，高于 512 B 门槛。

| 栈 | 预留 | A 启动至 FINISH 后剩余 | B 启动至首次确认后剩余 |
|---|---:|---:|---:|
| 裸机 MSP | 38,656 | 11,124 → 8,116 | 16,604 → 13,816 |
| FreeRTOS BLE | 37,888 | 10,312 → 7,304 | 15,828 → 13,040 |
| FreeRTOS MSP | 1,792 | 1,648 → 1,648 | 1,648 → 1,648 |
| FreeRTOS Idle | 1,024 | 944 → 944 | 944 → 944 |

**恢复与范围。** 每版均恢复 SDK v0.3.6、复位、重新回读 1,048,576 B。两份回读与试前备份逐字节相同，SHA-256 均为 `072524958e690a560a70e50ef64ac6d3992aaa8c908ff240d7042cc0d577b5ed`。SR1/SR2 掩码 `FF/FF`，试前及两次恢复后均与 SDK 基线 `7C/02` 一致。两次实机均协商到 2M 和长包；本轮 2M 降速、重连时长短互换见离线回归，未实测仅支持 1M 或小 MTU 的对端。未做反向、跨角色或物理断电试验。

### T3 签名拒绝与断连撤权

仅用于已备份、允许临时写入的 FR8029D DEV0.2 台架。在上述仅从机签名构建中额外启用 `ota-admission-trace`。使用测试公钥、测试设备标识和 SWD 维护授权。A 槽为已确认的第 2 代，B 槽正例为第 3 代。先核对硬件类别、运行时和目标槽。下面从仓库根编译 [Mac 工具](../../scripts/ble_ota.swift)，`$LAB` 指向仓库外的私有验收目录。

```sh
swift -D BLE_OTA_TESTS -D BLE_OTA_FAULTS devices/scripts/ble_ota.swift
swiftc -D BLE_OTA_FAULTS devices/scripts/ble_ota.swift -o "$LAB/probe"
"$LAB/probe" "$NAME" "$IMAGE" --device-id "$ID" --signed-proof "$PROOF" --probe "$CASE"
```

`NAME` 选 `FR29-XN01` 或 `FR29-RTOS`，`ID` 为匹配广播的 16 位十六进制测试标识。`IMAGE` 与 `PROOF` 分别是同一镜像的原始载荷和 136 B 签名包。工具先核对长度、CRC 和摘要。普通工具不接受 `--probe`。故障版通过带响应写入逐步执行，不自动重试，不发送 FINISH。按表顺序每次运行一个用例，从 checkpoint 到 resume 之间保持供电、不复位、不撤销 SWD 维护授权。

| CASE | 输入与动作 | 必须观察到的板端结果 |
|---|---|---|
| `badSignature` | 第 3 代正确包，工具将 05 和 06 的签名末位同时翻转 | 验签失败、重放拒绝各 +1 |
| `rejectProof` | 分五次使用另一测试密钥签发的包、第 2 代、第 1 代、不同硬件类别、另一运行时。后四份用受信测试密钥签发 | 分别为签名、序号、序号、目标、目标拒绝，各自重放拒绝 +1 |
| `checkpoint` | 原始第 3 代，收到 4,500 B 应答后断开 | 预验通过、重放通过各 +1，备用槽擦 2 次、编程 17 页 |
| `skipReplay` | 新连接不发 06，直接 RESUME(4096) | 命令拒绝 +1 |
| `changedReplay` | 新连接仅重放末位改动的 06 | 重放拒绝 +1 |
| `unaligned` | 正确 06 后 RESUME(4097) | 重放通过、命令拒绝各 +1 |
| `resume` | 正确 06 后 RESUME(4096)，补写一页后断开 | 重放通过 +1，备用槽擦 1 次、编程 1 页，回读前 4,352 B |

从匹配的 A 槽 ELF 定位 `FR29_OTA_ADMISSION`，每次在 Mac 操作前后用 J-Link 读 12 个 32 位字。依次为备用槽擦除、编程、启动日志擦除、编程、预验通过、签名拒绝、序号拒绝、目标拒绝、其他预验失败、重放通过、重放拒绝、命令拒绝。计数器随复位归零。前四项在调用存储接口前累计，包含失败尝试。每个拒绝样本要求前四项增量全部为 0，拒绝分类与表一致。两个正例校验计数器确实工作，整个过程启动日志不能变。

05 的末片应答只确认收齐。Mac 在预期拒绝步骤明确收到 ATT `0x13` 才输出 `PROBE_DENIED`。系统内部错误记为 `PROBE_INCONCLUSIVE` 并退出 3，须独立核对板端计数。意外断链、超时、前置包失败或目标写入意外成功均不能通过。

**2026-12-17 板测。** 记录 `t3-auth-35b8c91-3Ei7bwDI`，基于 `35b8c91` 的工作树。同一台 Mac 和 J-Link，Rust 1.100.1，`thumbv8m.main-none-eabi` release，`build-radio.sh --role peripheral`。启用 `ble-peripheral-signed,boot-slot-a,ota-admission-trace`，FreeRTOS V11.2.0 增选 `ble-gatt-freertos`。B 槽载荷用 `boot-slot-b`。测试密钥仅用于本轮。

| 运行时 | 槽 / 发布序号 | 载荷 B | SHA-256 |
|---|---|---:|---|
| 裸机 | A / 2 | 123,592 | `1fb26cf2f5b01792c6524acbb243d4a26f85064ee64757e0ff04740c3e932897` |
| 裸机 | B / 3 | 123,536 | `521c608d356bfe680a2848ff3c946d5c41f7143b62fffa86812a96fcec30f55d` |
| FreeRTOS | A / 2 | 126,616 | `188750cc2a8e9102314e482e0993333539f404092da5c9685314bb97cdd75dcf` |
| FreeRTOS | B / 3 | 126,584 | `d756749010dda4a85308390c5113320309bdc3753c9b4e5b947e6b5d98aef581` |

- 每版 6 个清单反例和 3 个断连反例均按表拒绝，每例四个擦写计数增量全为 0。Mac 均在预期写入收到 `CBInternalErrorDomain code=13`，板端拒绝分类由 SWD 计数确认，未据此推断空口 ATT 错误码。裸机另有一次错签预跑，未重复计数。
- 每版 DATA 上限为 239 B。正例从 4,500 B 断连，拒绝三次异常重连后用原签名从 4,096 B 补写 256 B。两次合法操作共擦 3 次、编程 18 页。实读 1 MiB 与预期一致，含 B 槽前 4,352 B、当前槽、启动日志、FlashEnv 和配置 A/B。未触发安装。
- 每版结束均恢复 SDK v0.3.6，复位后重新回读 1,048,576 B，与试前备份逐字节相同。SHA-256 `072524958e690a560a70e50ef64ac6d3992aaa8c908ff240d7042cc0d577b5ed`。试前、SDK 基线和两次恢复后 SR1/SR2 均为 `7C/02`，掩码 `FF/FF`。
- 关闭计数器、沿用上轮公钥与发布序号，重建的两版 A/B 载荷均与[签名长包实测](#t3-签名长包实测)逐字节相同。离线覆盖 15 B 与 239 B 脚本、[断连后的 ATT 拒绝和恢复](tests/dual_runner.rs)和 4 个需要 ARM 夹具的 A/B 测试。

#### 反向与主从版拒绝及撤权

2026-12-18 · `t3-auth6-3915277-ZL6PDlhS` · `3915277` · FR8029D DEV0.2、同一台 Mac 和 J-Link。Rust 1.100.1，`thumbv8m.main-none-eabi` release。按上表顺序逐组实测。仅从机使用 `build-radio.sh --role peripheral` 和 `ble-peripheral-signed`，主从版使用 `--role dual` 和 `ble-dual-role-signed`。均启用 `ota-admission-trace` 和对应的 `boot-slot-a` 或 `boot-slot-b`，FreeRTOS V11.2.0 另加 `ble-gatt-freertos`。从源槽 ELF 读计数，主从版先确认从扫描进入维护（状态 1 → 3）。

| 角色与方向 | 运行时 | 源槽序号 2 载荷 SHA-256 | 目标槽序号 3 载荷 SHA-256 |
|---|---|---|---|
| 仅从机 B→A | 裸机 | `14ba63f3f58ac6a2859e71bd5965dbd2725466392c80395dedd5241703cf7225` | `94eb5eff205b50616aa45bfff447c396f563a5cfe9d7d800a7bdf1c1d85bab9d` |
| 仅从机 B→A | FreeRTOS | `b35580cf6849993ed7715cbdf26f87084580a041175f03046a23e12349d816ec` | `5fcfaf7ef7f8029857c9c1d5a66789d866457f6081bd2bb50df301030d0c311f` |
| 主从版 A→B | 裸机 | `613b35b7b92537a311bca004dd5719bfea820dfdbc7983ccb1ba1cda1af87695` | `862fff9d99a1f68c68a73a72a46bfbbfc2699b0693fa836f4258328b213aaedb` |
| 主从版 A→B | FreeRTOS | `8cce87a9614566224b9bdb4c5f67e32ba0496b7b7ce9a79e7a297f8c07f6cce5` | `3dd81ec10d7cf7e457d2a7fdfdc5eb805b7eafe016f99947ede6fe5477bc5aee` |
| 主从版 B→A | 裸机 | `010a783eb636830f40c6ae5c60076492e3fe3a11e74e2a7f2f8f06f7c69ed0d2` | `b4b125b5e0258279bc15a7617e622ea776d6ea2cbf44f35e803de7b17be60893` |
| 主从版 B→A | FreeRTOS | `394378ffd2a1ca60c6465fd31742d635cf052db6eab9db46c4218d336ba036d9` | `204afb2b5f22b310f8a77eb98b74d775ee7b5ecbce3601789faeb8314e986706` |

- 6 组各拒绝 6 类清单（签名末位翻转、错误密钥、同序号 2、旧序号 1、错误硬件类别、错误运行时）和 3 类异常重连（跳过 06、篡改 06、合法 06 配偏移 4,097 B）。54 次均在预期步骤收到 Mac 通用错误 `CBInternalErrorDomain code=13`。J-Link 逐例确认拒绝分类，以及备用槽和启动日志的擦除、编程四项计数增量全为 0。未判定空口 ATT 错误码。
- 6 组均在应答 4,500 B 后断开。三次异常重连后复核原签名，从 4,096 B 补写一页，新增 1 次擦除、1 次编程。按组累计仅合法操作擦 3 次、编程 18 页。全片与预期逐字节一致，含目标槽前 4,352 B、原确认槽、启动日志、FlashEnv 和配置 A/B。未发送 FINISH 或发布待试记录。
- 主从 FreeRTOS B→A 首次在 Mac 收到 4,500 B 应答并断开后，J-Link 重新连接未能读取目标，缺少检查点计数。恢复 SDK 后用相同镜像整组重跑，首次尝试单列，不计入 54 次拒绝。台架脚本用失败日志回放验证只读计数重连条件，未重发 OTA 写入。
- 每组恢复 SDK v0.3.6 并复位，含中止重跑共 7 份新读回的 1,048,576 B 均与试前备份逐字节一致，SHA-256 `072524958e690a560a70e50ef64ac6d3992aaa8c908ff240d7042cc0d577b5ed`。试前、SDK 基线及恢复后空闲 SR1/SR2 均为 `7C/02`，掩码 `FF/FF`。本次仅测同角色升级的拒绝与续传，未做下载中复位。

### T3 签名反向升级实测

2026-12-17 · `t3-ba-35b8c91-emSckOsJ` · FR8029D DEV0.2、同一台 Mac 和 J-Link。仅从机 B→A，两版各一次实际上传。从 B 槽已确认的发布序号 1 开始，目标 A 槽为发布序号 2。与[正向升级](#t3-签名长包实测)使用独立的初始镜像，两个方向分轮验证。

基于 `35b8c91` 加本地第一阶段改动，Rust 1.100.1、`thumbv8m.main-none-eabi` release、FreeRTOS V11.2.0。用 `build-radio.sh --role peripheral` 构建 `ble-peripheral-signed`，源和目标分别启用 `boot-slot-b`、`boot-slot-a`，FreeRTOS 增选 `ble-gatt-freertos`。未启用 `ota-admission-trace`。四份载荷与上轮归档的同配置签名夹具逐字节相同，使用原签名和普通 Mac 上传工具。

| 运行时 | A 槽载荷 B | DATA 次数 | 上传含续传 s | FINISH s | 首次确认 ms |
|---|---:|---:|---:|---:|---:|
| 裸机 | 123,384 | 519 | 85.157 | 4.720 | 41.36 |
| FreeRTOS | 126,416 | 531 | 86.355 | 4.792 | 41.82 |

- Mac 带响应 / 无响应写入上限为 512 / 244 B，DATA 最大 239 B。收到 4,541 B 应答后主动断开，重连复核原签名，从 4,096 B 续传。上传时间从首包 DATA 到末包应答，另留 8 s 读 SWD。此时两版均观测到双向 LE 2M、251 B 长包，未连续采样 PHY。
- 核对 B 启动地址 `0x10042000` 与第 1 代日志。FINISH 后第 2 代记录 A 待试，回读 A 匹配签名载荷。首次启动记录第 3 代已尝试，第 4 代确认 A。首次确认按 DWT 周期数和 24 MHz 换算。独立系统复位后 VTOR 仍为 `0x10006000`，两扇区日志不变，A 摘要匹配发布序号 2 的清单。
- 只重放同一轮 FINISH 后的两个启动日志扇区，在 A 入口用 SRAM 循环阻止确认。看门狗自动复位，回到 B，最新日志是第 3 代已尝试。正常确认和回退后各读整片，比对两槽、启动日志、FlashEnv、配置 A/B 及其余保留区。未测试物理断电。

| 运行时 | 槽 / 发布序号 | 载荷 B | 静态 RAM B | SHA-256 |
|---|---|---:|---:|---|
| 裸机 | B / 1 | 123,376 | 2,560 | `c983e8b6c3755eb4d8bc22bf4e9d6d6a358cb3855896ac77e52a0998d634020d` |
| 裸机 | A / 2 | 123,384 | 2,560 | `51f811cc0489ab7a90b36cd632e0db44a7b955b1817888f21bce7bb76e8cc197` |
| FreeRTOS | B / 1 | 126,416 | 2,904 | `5b3e04db9d7922260816e49f87029e746bbc4e14227c717eb4ae9ef1c3807262` |
| FreeRTOS | A / 2 | 126,416 | 2,904 | `88e229e6d125811412dfd2bdefa044cb321887d157d9fb4992694f224a394e2b` |

栈水位沿用[正向实测](#t3-签名长包实测)的填充法，单位 B。静态 RAM 单列 `__ebss - __sdata`，另有 256 B 诊断区。FreeRTOS BLE 任务栈两次读数均超过 512 B 门槛。

| 栈 | 预留 | B 上传至 FINISH 后剩余 | A 首次确认后剩余 |
|---|---:|---:|---:|
| 裸机 MSP | 38,656 | 8,116 | 13,816 |
| FreeRTOS BLE | 37,888 | 7,304 | 13,040 |
| FreeRTOS MSP | 1,792 | 1,648 | 1,648 |
| FreeRTOS IDLE | 1,024 | 944 | 944 |

每版恢复 SDK v0.3.6 后复位，VTOR 为 `0x10002000`。独立回读 1,048,576 B 与试前备份逐字节相同，SHA-256 均为 `072524958e690a560a70e50ef64ac6d3992aaa8c908ff240d7042cc0d577b5ed`。SR1/SR2 掩码 `FF/FF`，试前和两次恢复后均为 SDK 基线 `7C/02`。

### T3 主从版签名双向实测

2026-12-17 · `t3-dual-35b8c91-Alm6yPw8` · FR8029D DEV0.2、同一台 Mac 与 J-Link。裸机和 FreeRTOS 各用两组独立镜像完成 A→B、B→A。每轮从已确认的发布序号 1 升到序号 2，两个方向之间恢复 SDK。源镜像和目标镜像均为主从版。

- 基于 `35b8c91` 加第一阶段本地改动，Rust 1.100.1、`thumbv8m.main-none-eabi` release、FreeRTOS V11.2.0。用 `build-radio.sh --role dual` 选择 `ble-dual-role-signed` 与 `boot-slot-a` 或 `boot-slot-b`，FreeRTOS 另加 `ble-gatt-freertos`。8 份载荷及发布清单重新构建后与归档一致。复跑打包布局和签名镜像续传、回退两项 ARM 夹具测试通过。
- J-Link 先读到主机状态 1，写入 `FR29_ROLE_REQUEST=1` 后读到维护状态 3。本轮旧版主从镜像固定 LE 1M。Mac 的带响应和无响应写入上限分别为 512 B、20 B，OTA 每次最多 15 B。应答到 4,500 B 后主动断开，重连复核签名，从 4,096 B 续传。上传耗时从首包 DATA 到末包应答，包含这次重连。首次确认按 DWT 周期数和 24 MHz 换算，未单测验签。

| 运行时 | 方向 | 目标载荷 B | DATA 次数 | 上传含续传 s | FINISH s | 首次确认 ms |
|---|---|---:|---:|---:|---:|---:|
| 裸机 | A→B | 149,700 | 10,007 | 1530.373 | 5.700 | 40.70 |
| FreeRTOS | A→B | 152,796 | 10,214 | 1564.374 | 7.651 | 41.47 |
| 裸机 | B→A | 149,724 | 10,009 | 1534.540 | 5.700 | 40.72 |
| FreeRTOS | B→A | 152,740 | 10,210 | 1563.385 | 5.925 | 41.38 |

每轮只上传一次。FINISH 后回读目标槽和第 2 代待试记录。正常启动写入第 3 代已尝试、第 4 代已确认，确认槽的摘要匹配序号 2 的签名清单。独立系统复位后启动日志不变，VTOR 对应新槽（A 为 `0x10006000`，B 为 `0x10042000`）。随后只重放该轮待试日志的两个扇区，在试启动入口用 SRAM 循环阻止确认。看门狗自动退到原槽，最新日志为第 3 代。两条路径均全片核对，FlashEnv、配置 A/B 与试前相同。

| 运行时 | 槽 / 发布序号 | 载荷 B | 静态 RAM B | SHA-256 |
|---|---|---:|---:|---|
| 裸机 | A / 1 | 149,708 | 2,052 | `b438461c1549c5c5ec3505a6ef8fc81423249339d7be3cee2019c0d62e5b0b41` |
| 裸机 | B / 2 | 149,700 | 2,052 | `47004bea9c5e82db1bf73ea379e37baf38f0badc5850ee73b9e92b34f2164883` |
| FreeRTOS | A / 1 | 152,756 | 2,396 | `e5b1d91d5e2046e14c4cc338d77d215217df260cbcffb815e0fb5369c0d9051c` |
| FreeRTOS | B / 2 | 152,796 | 2,396 | `45f7cc2a3521e777d5a89a4a166619cf7be5d0b3c34e8ae166af7f05ec6095e5` |
| 裸机 | B / 1 | 149,700 | 2,052 | `f34bb4f3174eb3ee6e982766e7c901fb86675a7015c1a2d29602196aaab392e5` |
| 裸机 | A / 2 | 149,724 | 2,052 | `22798ab4eacf158e7d3558a89d928e84623e350e9b463848666656dbbf7cbfee` |
| FreeRTOS | B / 1 | 152,812 | 2,396 | `dc47026bb021eddbbe634fd4a48841e53e4ef311142215a3763f3334ed27be5a` |
| FreeRTOS | A / 2 | 152,740 | 2,396 | `ae6be62c252ebf1914e1f8bc81a685b0ccab1e92bb5e8a2a412bc8dd4950f861` |

静态 RAM 为 `__ebss - __sdata`。用[相同的填充法](#t3-签名长包实测)分别观察原槽从启动到 FINISH、目标槽从试启动到确认后的栈余量。FreeRTOS BLE 任务均满足 512 B 门槛。未在本轮测跨角色、冷启动或物理断电。

| 栈 | 方向 | 预留 B | FINISH 后剩余 B | 首次确认后剩余 B |
|---|---|---:|---:|---:|
| 裸机 MSP | A→B | 46,848 | 16,884 | 22,856 |
| FreeRTOS BLE | A→B | 46,080 | 16,072 | 22,080 |
| FreeRTOS MSP | A→B | 1,792 | 1,648 | 1,648 |
| FreeRTOS IDLE | A→B | 1,024 | 944 | 944 |
| 裸机 MSP | B→A | 46,848 | 16,884 | 22,856 |
| FreeRTOS BLE | B→A | 46,080 | 16,072 | 22,080 |
| FreeRTOS MSP | B→A | 1,792 | 1,648 | 1,648 |
| FreeRTOS IDLE | B→A | 1,024 | 944 | 944 |

每轮恢复 SDK v0.3.6 并复位，VTOR 回到 `0x10002000`。4 份独立全片回读均为 1,048,576 B，与对应试前备份逐字节相同，SHA-256 为 `072524958e690a560a70e50ef64ac6d3992aaa8c908ff240d7042cc0d577b5ed`。试前与恢复后空闲时 SR1/SR2 均与 SDK 基线 `7C/02` 一致，掩码 `FF/FF`。

### T3 主从版签名长包

2026-12-17 · `t3-dual-dle-35b8c91-iai7IayS` · 基于 `35b8c91` 的长包工作树。Rust 1.100.1，`thumbv8m.main-none-eabi` release。与[旧版短包](#t3-主从版签名双向实测)按相同运行时、槽和发布序号对比。表中 A→B 与 B→A 均从序号 1 升到序号 2。单位为 B。

| 运行时 | 方向 | 源槽载荷，旧 → 新 | 目标槽载荷，旧 → 新 | 静态 RAM，旧 → 新 | MSP 预留 | BLE 任务栈预留 |
|---|---|---:|---:|---:|---:|---:|
| 裸机 | A→B | 149,708 → 158,136 | 149,700 → 158,200 | 2,052 → 2,564 | 46,848 | — |
| 裸机 | B→A | 149,700 → 158,216 | 149,724 → 158,136 | 2,052 → 2,564 | 46,848 | — |
| FreeRTOS | A→B | 152,756 → 161,160 | 152,796 → 161,248 | 2,396 → 2,908 | 1,792 | 46,080 |
| FreeRTOS | B→A | 152,812 → 161,264 | 152,740 → 161,152 | 2,396 → 2,908 | 1,792 | 46,080 |

静态 RAM 按 `__ebss - __sdata` 计算，另计 256 B 诊断区和 FreeRTOS 的 1,024 B 空闲任务栈。栈预留不变。使用上文签名构建入口，两版另验 `ble-gatt-1m-only` 链接。不要用旧版水位估算新版余量。

在本固件目录运行以下主机回放。短包对照组去掉 `,ble-gatt-dle`。

```sh
cargo test --locked --offline --features ble-central-board,ble-gatt-event-driven,ble-gatt-dle --test board_radio -- --test-threads=1
TROUBLE_HOST_L2CAP_RX_QUEUE_SIZE=8 cargo test --locked --offline --features ble-dual-role-runner,ota-release-auth,ble-gatt-dle --test dual_runner
```

[射频回放](tests/board_radio.rs)验证主机扫描、建链、数据收发与描述符释放顺序。[签名维护回放](tests/dual_runner.rs)在 ATT MTU 247 下按每包最多 239 B 写至 4,500 B。断开后，未复核、签名被改或偏移不对均拒绝且无新增擦写。重发正确凭据后，从 4,096 B 按默认 MTU 的 15 B 续传至 FINISH。

**双向实测。** FR8029D DEV0.2、同一台 Mac 与 J-Link。每轮从主机阶段 1 进入维护阶段 3。首连和续传均按 244 B 写入上限选择 239 B DATA，已应答 4,541 B 时断开。重连复核签名后从 4,096 B 继续。上传末尾暂停 8 秒读取 PHY 和 DLE，四次均为双向 2M、协商收发上限各 251 B，实际 RX 峰值 251 B。这是末尾快照，未持续跟踪整轮 PHY。

从首次 DATA 到最后一次 DATA 应答计时，包含重连，不含结束后的采样暂停。短包与长包使用上表对应的两批镜像，各跑一次。FINISH 单列，首次确认按 DWT 周期数和 24 MHz 换算。

| 运行时 | 方向 | 载荷 B | DATA 次数 | 上传含续传 s，旧 → 新 | FINISH s | 首次确认 ms |
|---|---|---:|---:|---:|---:|---:|
| 裸机 | A→B | 158,200 | 664 | 1530.373 → 106.980 | 6.000 | 40.87 |
| FreeRTOS | A→B | 161,248 | 677 | 1564.374 → 109.592 | 8.095 | 41.34 |
| 裸机 | B→A | 158,136 | 664 | 1534.540 → 107.250 | 5.968 | 40.73 |
| FreeRTOS | B→A | 161,152 | 677 | 1563.385 → 108.002 | 8.081 | 41.26 |

每个完整轮次只上传一次。8 份槽载荷与发布清单复建后逐字节一致。第 4 代启动记录确认目标槽，独立系统复位后仍从目标槽启动。再重放同一次上传的待试记录，用 SRAM 循环阻止确认，观察看门狗退回原槽。确认和回退两条路径均核对全片，FlashEnv 与配置 A/B 不变。

按[短包基线](#t3-主从版签名双向实测)相同填充法分段统计。FreeRTOS BLE 栈均满足 512 B 门槛。

| 栈 | 方向 | 预留 B | 源槽 FINISH 后剩余 B | 目标槽确认后剩余 B |
|---|---|---:|---:|---:|
| 裸机 MSP | A→B | 46,848 | 12,996 | 18,976 |
| FreeRTOS BLE | A→B | 46,080 | 12,176 | 18,200 |
| FreeRTOS MSP | A→B | 1,792 | 1,648 | 1,648 |
| FreeRTOS IDLE | A→B | 1,024 | 944 | 944 |
| 裸机 MSP | B→A | 46,848 | 12,996 | 18,976 |
| FreeRTOS BLE | B→A | 46,080 | 12,184 | 18,192 |
| FreeRTOS MSP | B→A | 1,792 | 1,648 | 1,648 |
| FreeRTOS IDLE | B→A | 1,024 | 944 | 944 |

| 运行时 | 槽 / 发布序号 | 载荷 B | SHA-256 |
|---|---|---:|---|
| 裸机 | A / 1 | 158,136 | `bef4865d7cabf48f0a703abf5af93c3339cacaa98038648557799f21b70ac3f0` |
| 裸机 | B / 2 | 158,200 | `ff4ac2bd3978686325076a76cfea5a5cb4b7d13a6541742dabf7da9582704099` |
| FreeRTOS | A / 1 | 161,160 | `dcc5944c886df100b3ba64599b102bf770c07c0fcc32dc152d26bff60fa19319` |
| FreeRTOS | B / 2 | 161,248 | `046caed32cf4ab0082bb2946366f97648bb21e4c3395344eb2bb0a300a7825a5` |
| 裸机 | B / 1 | 158,216 | `147bec869088f661dc0a08edfd07475e1f3c9b5f56aeab05583f01bae6c1807d` |
| 裸机 | A / 2 | 158,136 | `57da087a33abf2397ccb5f0065fa5c111ee79673aed7e0509bd7cce377af2129` |
| FreeRTOS | B / 1 | 161,264 | `e8802c819b069896a156f21ccca8f49892d6eea65f2f8853d3c8ae6bf90af414` |
| FreeRTOS | A / 2 | 161,152 | `bbcd69aa05e81ef7eacbc6e64436843b891fbded1db27f0fac2d361d96bdf012` |

FreeRTOS 两个方向的首次尝试均在新应用确认后遇到 OpenOCD 重新连接失败（读取 0xE000ED04）。A→B 在独立复位后缺全片快照，B→A 缺目标槽栈采样及后续验证。后者在确认前读取目标槽时也出现过一次同类错误，只读重连后成功。两次均保留日志，先恢复 SDK，再用各自相同镜像完整重跑。表中只计完整轮次。

四个完整轮次及两次中止尝试分别恢复 SDK v0.3.6 并复位，VTOR 回到 `0x10002000`。每轮新读回的 1,048,576 B 均与试前备份逐字节一致，SHA-256 为 `072524958e690a560a70e50ef64ac6d3992aaa8c908ff240d7042cc0d577b5ed`。试前、恢复后及 SDK 基线的 SR1/SR2 均为 `7C/02`，掩码 `FF/FF`。此次未测真实小 MTU、跨角色升级或物理断电。

### T3 跨角色签名升级实测

2026-12-17 · `t3-cross-35b8c91-wVLc4RWy` · FR8029D DEV0.2、同一台 Mac 与 J-Link。复用[签名长包](#t3-主从版签名长包)工作树的两代签名夹具（`35b8c91` 加本地改动）。Rust 1.100.1，`thumbv8m.main-none-eabi` release。A 槽为 `ble-peripheral-signed,boot-slot-a`，B 槽为 `ble-dual-role-signed,boot-slot-b`。FreeRTOS 另加 `ble-gatt-freertos`。每轮从已确认的序号 1 升至对侧序号 2，保持运行时不变。正反向分轮恢复 SDK，未串成一次连续升级。

| 运行时 | 方向 | 目标载荷 B | DATA 次数 | 上传含续传 s | FINISH s | 首次确认 ms | 源槽 / 新槽剩余栈 B |
|---|---|---:|---:|---:|---:|---:|---:|
| 裸机 | A→B | 158,200 | 664 | 106.799 | 5.986 | 40.86 | 8,116 / 18,976 |
| FreeRTOS | A→B | 161,248 | 677 | 109.381 | 6.008 | 41.35 | 7,304 / 18,200 |
| 裸机 | B→A | 123,336 | 518 | 83.955 | 4.657 | 41.79 | 12,996 / 13,816 |
| FreeRTOS | B→A | 126,368 | 531 | 86.100 | 6.410 | 42.00 | 12,184 / 13,040 |

- **签名与续传。** 仅从机用 SWD 开放维护授权。主从版从主机阶段 1 切到维护阶段 3。Mac 每包最多 239 B，收到 4,541 B 应答后主动断开，重连复核原签名，从 4,096 B 续传。上传按首次 DATA 至末次 DATA 应答计时。之后单留 8 s 读板端，两轮裸机和 FreeRTOS A→B 末尾快照均为双向 2M，收发上限各 251 B，实际接收峰值 251 B。FreeRTOS B→A 此时 J-Link 连接失败，Mac 日志能核对 239 B DATA，实际 PHY 和 DLE 快照缺失。FINISH 成功后逐字节核对目标槽和待试记录。
- **确认与回退。** 正常试启动后第 4 代记录确认目标槽，独立系统复位后记录和启动槽不变。另重放本轮待试日志的两个扇区，在试启动入口用 SRAM 循环阻止确认。看门狗自动回到源槽。每轮只有一次上传，分别核对确认与回退后的全片，FlashEnv 和配置 A/B 始终与备份一致。
- **角色判据。** 独立复位后和看门狗回退后各核一次角色。B 槽主从版主动连接 [Mac 测试外设](../../scripts/ble_peripheral.swift)，读 `FR29READ`、订阅、20 B 带响应写入与回显、再触发 20 + 7 B 通知。Mac 每次通过 1 轮，板端 `FR29_ROLE_STATUS` 从 `1/0/0` 变为 `1/1/0`。A 槽仅从机由 Mac 按名称与测试标识扫描、连接并发现可写 OTA 特征，正常断开。发现前后 `FR29_OTA_ARM` 均为 0，此处不发起第二次升级。
- **测量范围。** 裸机测 MSP，FreeRTOS 测 BLE 任务栈。按[同一填充法](#t3-签名长包实测)分别量到源槽 FINISH、目标槽首次确认后，未覆盖后续角色探测。首次确认按 24 MHz 换算 DWT 周期数。

| 运行时 | 方向 | 源槽 SHA-256 | 目标槽 SHA-256 |
|---|---|---|---|
| 裸机 | A→B | `de8de859a7e72804adcbbee1ce3ab0bc8570c54a14f0802487722f93bef1bb6f` | `ff4ac2bd3978686325076a76cfea5a5cb4b7d13a6541742dabf7da9582704099` |
| FreeRTOS | A→B | `ef0d11b92ae811181e8b2c287f3732a009152f06be03c1680fb21df036f613d0` | `046caed32cf4ab0082bb2946366f97648bb21e4c3395344eb2bb0a300a7825a5` |
| 裸机 | B→A | `147bec869088f661dc0a08edfd07475e1f3c9b5f56aeab05583f01bae6c1807d` | `4277c3b53355052fa03ed4fe32da08aef24556c866922095c5fc19d296776689` |
| FreeRTOS | B→A | `e8802c819b069896a156f21ccca8f49892d6eea65f2f8853d3c8ae6bf90af414` | `410448f62f1048664f16b782ecc788ac8d777f9cf317995a25fa10e09f3eb810` |

FreeRTOS B→A 开始恢复前另遇一次 OpenOCD 连接失败，未执行擦写。重新连接后用同一份备份恢复。四轮均恢复 SDK v0.3.6，复位后 VTOR 为 `0x10002000`。每次重新回读 1,048,576 B，与试前备份逐字节相同，SHA-256 为 `072524958e690a560a70e50ef64ac6d3992aaa8c908ff240d7042cc0d577b5ed`。空闲时试前、恢复后和 SDK 基线均为 SR1/SR2 `7C/02`，掩码 `FF/FF`。本轮未交换两种角色所在槽位，后续见[主从 A 与仅从机 B 双向实测](#主从-a-与仅从机-b-双向实测)。未测物理断电。

#### FreeRTOS 主从 B 到仅从机 A 链路补测

2026-12-18 · `t3-phy-12ac2f8-aQ6xSER2` · `12ac2f8`。同一块 FR8029D DEV0.2、Mac 和 J-Link，沿用上表 FreeRTOS B→A 的镜像、签名和构建配置。这是独立补测，原轮次的 PHY 仍未知。

- **传输。** 主从 B 进入维护，向仅从机 A 上传 126,368 B。Mac 在 4,541 B 应答后断开，重连从 4,096 B 续传。共 531 次 DATA 写入，最大净载荷 239 B。含续传上传 86.586 s，另留 8 s 采样，FINISH 用时 6.394 s。
- **同一条续传连接。** 末包应答后、FINISH 前两次读取均为 `VTOR=0x10042000`、维护阶段 3。`0x400101EA` 低四位均为 `0x5`，收发均为 LE 2M。`FR29_DLE_OBSERVATIONS` 前三字为 `0x00FB00FB 0x08480848 0xFB`，双向协商上限各 251 B，板端接收峰值 251 B。板端发送及获确认的峰值各 27 B。快照只代表采样时的速率。
- **核对。** A 槽载荷与签名镜像逐字节一致，确认后独立复位仍从 A 启动，FlashEnv 和配置 A/B 未变。恢复 SDK v0.3.6 并复位后，1,048,576 B 新回读与试前备份逐字节一致，SHA-256 同上。试前、恢复后及基线 SR1/SR2 均为 `7C/02`，掩码 `FF/FF`。

#### 主从 A 与仅从机 B 双向实测

2026-12-18 · `t3-swap-670ad35-zyFyLS56` · `670ad35`。FR8029D DEV0.2、同一台 Mac、J-Link SWD 1 MHz。复用上文两代签名夹具，A 为 `ble-dual-role-signed,boot-slot-a`，B 为 `ble-peripheral-signed,boot-slot-b`，FreeRTOS 另加 `ble-gatt-freertos`。每轮从已确认的序号 1 升至对侧序号 2，运行时不变，正反向分轮安装。

| 运行时 | 方向 | 目标载荷 B | DATA 次数 | 上传含续传 s | FINISH s | 首次确认 ms | 源槽 / 新槽剩余栈 B |
|---|---|---:|---:|---:|---:|---:|---:|
| 裸机 | A→B | 123,336 | 518 | 83.806 | 4.659 | 41.48 | 12,996 / 13,816 |
| FreeRTOS | A→B | 126,368 | 531 | 86.325 | 6.384 | 41.96 | 12,176 / 13,040 |
| 裸机 | B→A | 158,136 | 664 | 106.232 | 5.947 | 40.71 | 8,116 / 18,976 |
| FreeRTOS | B→A | 161,152 | 677 | 108.886 | 6.020 | 41.26 | 7,304 / 18,192 |

- **传输与采样。** A 作源时从主机扫描切入维护，B 作源时由 SWD 开放维护。四轮均在 4,541 B 应答后断开，重连复核签名，从 4,096 B 续传。Mac 最大 DATA 为 239 B。首包 DATA 至末包应答计上传耗时，另留 8 s 在 FINISH 前各读两次。8 份快照均为双向 LE 2M、收发上限各 251 B。板端接收峰值 251 B，发送及获确认峰值各 27 B。快照不代表全程速率。
- **启动与回退。** 逐字节核对目标载荷。新槽确认后第 4 代记录经独立复位不变。重放同轮第 2 代待试记录，在新槽入口用 SRAM 循环阻止确认，看门狗自动退回源槽，复核第 3 代记录。确认与回退后分别全片核对，FlashEnv、配置 A/B 均未改变。每轮只上传一次。
- **角色与栈。** 确认并复位后、回退后各验一次角色。主从 A 主动连接 Mac，完成 `FR29READ`、订阅、20 B 带响应写入及回显、20 + 7 B 通知。仅从机 B 由 Mac 按名称和测试标识连接，发现可写 OTA 特征并断开，维护授权保持关闭。栈沿用上文填充法，裸机测 MSP，FreeRTOS 测 BLE 任务栈，分别截至源槽 FINISH、新槽首次确认，不含后续角色测试。首次确认按 24 MHz 换算。
- **重试与恢复。** 裸机 A→B 另有两次未计入通过。首次 Mac 检查工具缺少设备标识，未完成新角色检查，恢复后脚本退出报错，另行复核了全片和写保护。第二次 J-Link 复位未能停在入口，尚未上传。补齐标识并延后接入后整轮通过。含重试共 6 次恢复 SDK v0.3.6，复位后 VTOR 均为 `0x10002000`，新回读 1,048,576 B 均与各自试前备份逐字节一致，SHA-256 为 `072524958e690a560a70e50ef64ac6d3992aaa8c908ff240d7042cc0d577b5ed`。试前、恢复后和 SDK 基线 SR1/SR2 均为 `7C/02`，掩码 `FF/FF`。

| 运行时 | 方向 | 源槽 SHA-256 | 目标槽 SHA-256 |
|---|---|---|---|
| 裸机 | A→B | `bef4865d7cabf48f0a703abf5af93c3339cacaa98038648557799f21b70ac3f0` | `fe94cbad64906a5ffb8fc02ca3738e6d8eca6f93748ac94c2f357c0676ef8b88` |
| FreeRTOS | A→B | `dcc5944c886df100b3ba64599b102bf770c07c0fcc32dc152d26bff60fa19319` | `fef6011289503682f50fd249e44bf0c14ee80b05d471d986b68d2b0d383c3b8d` |
| 裸机 | B→A | `cdea60b621735e977a94c0291644891f002e6ad5664822acd12923d0626ac469` | `57da087a33abf2397ccb5f0065fa5c111ee79673aed7e0509bd7cce377af2129` |
| FreeRTOS | B→A | `6f3dec87a58e1eefc62eea4df0fe6c651ee42c53f241591e5190d8f084542138` | `bbcd69aa05e81ef7eacbc6e64436843b891fbded1db27f0fac2d361d96bdf012` |

## FR8029D 的 BLE 架构

裸机版与 FreeRTOS 版共用下图中的 GATT 服务、Host、控制器和射频后端。实线沿发送方向标出各层使用的接口，接收的数据和事件沿相反方向返回。虚线标出回显服务直接使用的写入缓冲。[固件组装入口](src/gatt_runner.rs)

```mermaid
flowchart TD
    G["FR8029D GATT 服务<br/>自定义回显服务、FFF0 兼容服务"]
    M["moteframe-ble<br/>WriteSlot"]
    H["TrouBLE Host<br/>由 ble-host-trouble 接入"]
    C["ble-controller<br/>HCI 控制器与链路层逻辑"]
    R["固件 Radio 适配<br/>广播、连接事件与 PHY 策略"]
    D["fr8029d-chip::radio<br/>校准、基带、交换 RAM 与时隙"]
    G -.->|暂存回显特征的完整写入| M
    G -->|GATT 属性与通知| H
    H -->|HCI 命令与 ACL 数据| C
    C -->|LinkBackend 接口| R
    R -->|提交时隙、读写记录、确认事件| D
```

| Crate | 职责与依赖 |
| --- | --- |
| [moteframe-ble](../../../crates/moteframe-ble/README.md) | 框架层的 GATT 值处理工具，提供定长写入槽，以及可接入不同后端的通知校验接口。可独立于 Host 和控制器使用。 |
| [ble-host-trouble](../../crates/ble-host-trouble/src/lib.rs) | 将上游 `trouble-host` 接入设备工程，配置 Host 的连接资源和包池，提供收发与控制任务的轮询入口。组装 Host 时接受实现控制器接口的类型，并复用 `ble-controller` 的 `RandomAddress`。 |
| [ble-controller](../../crates/ble-controller/src/lib.rs) | 通过 `bt-hci` 向 Host 提供控制器接口，管理广播、连接、链路控制和有界收发队列。固件中的 `Radio` 实现 `LinkBackend`，处理广播、连接事件和 PHY 切换时机。[固件适配](src/gatt_board_radio.rs) |
| [fr8029d-chip](../../chips/freqchip/fr802x/fr8029d/src/radio.rs) | FR8029D 的射频校准与硬件接口，提供基带时钟、交换 RAM、时隙提交及事件确认。裸机和 FreeRTOS 使用同一个驱动。 |

以一次 20 字节回显为例，手机写入**自定义回显特征**后，GATT 服务用 `moteframe-ble` 的 `WriteSlot<u16, 20>` 暂存特征句柄和数据。固件取出本次写入的有效字节，调用 TrouBLE 的 `notify_raw()` 向已订阅的手机发送原值。SDK 兼容服务有独立的行为，订阅 FFF3 后发送固定的五字节通知 `01 02 03 04 05`。[GATT 服务实现](src/gatt.rs)

### 可连接广播与最小 GATT

`ble-connect-probe` 从 SRAM 运行独立的 1M `ADV_IND`、扫描响应、连接请求接收和数据事件探针。`ble-gatt-board` 在同一板级初始化之上实现 `ble-controller::LinkBackend`，复用现有 HCI Controller 和 TrouBLE Host。GATT 接收的完整写入经 `moteframe_ble::WriteSlot` 交给应用。Host 和控制器依赖随 GATT 特性引入。

```sh
cargo test --offline --locked --features ble-gatt-probe
sh build-radio.sh --offline --features ble-gatt-board
```

GATT 探针名为 `FR29-GAT2`。新增 FFF0 后，裸机 SRAM、裸机 Flash 和 FreeRTOS 探针的测试地址分别以 `C0`、`C1` 和 `C2` 结尾，方便客户端重新发现服务。主服务 UUID 为 `2f8029d0-7ff7-48b0-a64e-d6ebc735b251`，特征值 UUID 为 `2f8029d1-7ff7-48b0-a64e-d6ebc735b251`。特征值初始为 8 个零字节，支持读取、带响应的 1～20 字节写入，以及按实际写入长度原样回显的通知，值保存在 SRAM，下一次启动时清零。

一次 20 字节通知包含 3 字节 ATT 头和 4 字节 L2CAP 头，恰好占满标准裸机版的 27 字节链路层载荷。标准 FreeRTOS 的 Mac SRAM 测试配置会把这条通知分为 15 和 12 字节的两个无线包，应用仍收到一条 20 字节通知。写入较短值后，读取和 Notify 都只返回本次写入的字节。Mac 已在裸机和 FreeRTOS 的双向 2M、固定 1M 四种配置下验证 20 字节写入与原样通知，每种均覆盖首次连接和重连。

板端支持单连接外设、三频道 legacy 广播和 CSA1。广播和首次建链使用 LE 1M，两版都支持在连接中协商 LE 2M。连接间隔、PHY 和信道图更新在约定的连接事件生效。硬件探针通过 J-Link 加载到 SRAM，在原厂应用入口之前启动，复位即可回到原厂应用。配对、加密、LE Coded 和多连接仍待支持。

实机复测先用原厂连接核对了 1M 的 PHY 控制字 `0x1100`。手机随后连接 Rust 探针，完成服务发现和 ATT 读取。板端记录两次连接间隔更新均已生效。宿主测试覆盖带响应写入、应用收到完整 8 字节以及写后读回。信道图更新、丢包重传和长期稳定性待独立验证。

早期固定 8 字节版本的手机写入复测中，J-Link 抓到发往值句柄 `0x0009` 的 Write Request（`0x12`）。App 把 16 个十六进制字符按 ASCII 文本发送，板端按固定 8 字节长度校验返回了 `0x0D`（属性值长度无效）。直接用文本模式发送八个字符 `FR29OK42` 后，板端完成应用写入并返回 Write Response（`0x13`）。后续 Read Response（`0x0B`）的值为 `46 52 32 39 4F 4B 34 32`，与写入逐字节一致。支持 HEX 输入的 App 也可以选择 HEX 模式并发送这 8 个字节。原始记录见本地 `target/fr8029d-gatt-write.uxGs8n` 下的 `att-reconnected.log` 与 `att-readback.log`。

手机在同一特征值上开启 Notify 后，可以用 Write Request 以文本模式发送 `FR29NT75`，板端在写入成功确认之后主动通知这 8 个字节。退订后停止回显，重连时重新订阅。实机用 J-Link 记录了订阅（CCCD 写入 `01 00`）、手机发送的 8 字节写入，以及随后返回的 Write Response（`0x13`）和 Handle Value Notification（`0x1B`）。从写入到通知之间没有新的 Read 请求。手机截图显示 UTF-8 文本 `FR29NT75` 和对应的 HEX `46 52 32 39 4E 54 37 35`。记录见本地 `target/fr8029d-gatt-notify.J8Em4v` 下的 `phone-notify.log`。

Notify 版 SRAM 镜像含代码与初始化数据共 58984 字节，比读写版增加 904 字节。栈预留 22272 字节，此轮手机订阅、写入和通知期间的栈填充值覆盖深度为 11464 字节。实验未写 Flash。

### 蓝牙连接速率

裸机和 FreeRTOS 的 GATT 默认允许 LE 1M 和 LE 2M。对端支持 2M 时，双方可以在连接中切换速率。控制器分别应用两个方向的协商结果。只支持 1M 的对端可照常发现服务、写入和订阅通知。构建时在原有特性上追加 `ble-gatt-1m-only` 可将任一版固定为 1M。

速率策略按已执行的连接事件观察链路。连续 8 个事件出现未收到有效包、收到重复包或待发送数据仍未获确认时，已使用 2M 的外设请求双向 1M。切到 1M 后连续 128 个健康事件可再次请求 2M。门限是本项目的策略参数，反映事件质量，不能换算成逐比特误码率。中央设备可以回复维持当前速率，此时外设继续按原速率通信并等待至少 128 个事件再重试。

Mac 实测中，普通裸机版协商到双向 2M，断开重连后完成 8 字节带响应写入及 Notify 回显。给测试镜像注入连续劣化事件后，板端请求 1M，这台 Mac 两次均指示维持原速率。对端同意降速、在约定事件切到 1M 及恢复到 2M 的路径由宿主测试覆盖。

FreeRTOS 事件驱动版在 Mac 首次连接和重连时，分别写入了两个不同的 20 字节值。Mac 两次收到完整回显，J-Link 在两次通知确认时均读到双向 2M。固定 1M 构建也通过相同测试。开启 2M 后，FreeRTOS 事件驱动 Flash 镜像的可加载内容由 68,960 B 增至 69,976 B（+1,016 B）。在 SRAM 测试镜像中，BLE 任务栈预留 13,312 B，本轮栈填充值覆盖了 10,248 B。

### 可选的 251 字节长包

裸机和 FreeRTOS 共用 `ble-gatt-dle` 编译开关。默认使用短包，单个链路层数据包最多 27 字节。开启后，每次连接仍从 27 字节起步，分别协商收、发方向的数据长度与时间，最高 251 字节、2,120 µs。LE 1M 和 LE 2M 都可以使用长包。现有 Rust 特征值单次写入和 Notify 回显仍为 1～20 字节。

长包版复位后的 HCI 默认发送建议值为 251 字节、2,120 µs，与新连接主动发出的长度请求一致。Host 写入的建议值保留到控制器复位，应用到下一条连接时，发送时间受本机支持的上限 2,120 µs 约束。长度请求提交给基带后开始计时。若 40 秒到期仍未收到响应或匹配的拒绝，控制器以原因码 `0x22` 停止连接。即使 Host 接收队列已满，断开事件也有专用位置，Host 恢复读取后按原顺序取出积压事件和断开通知。FR8029D 使用接收描述符的蓝牙时钟判断响应是否按时到达；第 128,000 个时钟刻度内收到的响应仍然有效，即使排在本轮 8 个事件之后也会正常处理。从下一刻度起，若无线链路已经断开，Host 收到射频后端记录的原因码；若接收描述符损坏，控制器报告后端错误。

从本目录构建时选择运行环境和长包开关。以下命令生成事件驱动裸机长包版的 Flash ELF。标准版去掉 `ble-gatt-dle`。FreeRTOS 版追加 `ble-gatt-freertos` 并将 `FREERTOS_KERNEL_DIR` 指向 FreeRTOS-Kernel V11.2.0。

```sh
sh build-radio.sh --features ble-gatt-xip,ble-gatt-event-driven,ble-gatt-dle
python3 tools/gatt_notify_memory.py flash-bin "$BOARD_FLASH_BACKUP" \
  target/thumbv8m.main-none-eabi/release/fr8029d-ble-adv fr8029d-bare-dle.bin
```

`BOARD_FLASH_BACKUP` 指向当前板的 1 MiB Flash 备份。打包工具校验启动头、应用向量和 CRC，保留本板的启动配置，生成从物理偏移 0 开始的启动区与应用。输出文件比下表的应用载荷多 8,192 字节启动区。

| 事件驱动 Flash 版 | 应用载荷，标准 → 长包 | 静态 RAM，标准 → 长包 | 两档的栈预留 |
| --- | ---: | ---: | ---: |
| 裸机 | 67,636 → 72,656 B | 264 → 1,216 B | 主栈 22,272 B |
| FreeRTOS | 70,924 → 75,920 B | 616 → 1,560 B | 主栈 1,792 B、BLE 栈 16,384 B、Idle 栈 1,024 B |

静态 RAM 包含数据、BSS 和两者之间的对齐，不含栈和独立的 256 B 诊断区。2026-11-26 用临时 SRAM 测试特征传输 244 字节确定性数据，连同 ATT 的 3 字节和 L2CAP 的 4 字节恰为 251 字节。Mac 逐字节验证了收到的数据，J-Link 记录了 251 字节接收、发送和发送确认。裸机及 FreeRTOS 分别在固定 1M 和双向 2M 完成首次连接和重连，共 8 次。四组测试中观察到的最高栈水位为裸机主栈 12,256 B、FreeRTOS BLE 任务栈 12,280 B。该水位取自 SRAM 测试镜像。

### SDK v0.3.6 外设服务

两档固件都在原 Rust 服务后追加了 SDK 示例的 `FFF0`。原回显值句柄仍为 `0x0009`，通知订阅句柄仍为 `0x000A`。SDK 客户端按 UUID 发现以下特征。

| 特征 | 读取 | 带响应写入和订阅 |
| --- | --- | --- |
| `FFF3` | `00 01 02 03 04` | 接受最多 20 字节的写入，写后读取仍返回固定值。开启 Notify 时收到 `01 02 03 04 05` |
| `0783B03E-8535-B5A0-7140-A304F4FF5CBA` | `11 22 33 44 55` | 只读 |

要验证写什么就回什么，选择原来的 `2f8029d1…b251` 特征。要对照 SDK 的固定响应，可在仓库根目录运行 `swift devices/scripts/ble_sdk_compat.swift FR29-XN01` 验收裸机 Flash 版。裸机 SRAM 版用 `FR29-GAT2`，FreeRTOS 版用 `FR29-RTOS`，SDK 对照板用 `802x_Ble_Periphreal`。

裸机长包 Flash 版已用同一台 Mac 验证断开重连、20 字节回显，并连续 8 次通过 FFF0 验收。J-Link 对照记录显示，错过一个连接时隙时，调度器需要同步推进 CSA1 的未映射频道。补上这一跳后，即使错过写请求之后的一个时隙，基带仍能在后续事件确认 FFF3 写响应，Mac 随后读回 SDK 约定的固定值。

### Mac 蓝牙验收

Mac 验收使用 `ble-gatt-mac-probe` 特性构建 SRAM 镜像。两版沿用 14 字节主广播，分别发布测试标记 `MFR29A1`（裸机）和 `MFR29R1`（FreeRTOS）。标记位于 `0xFFFF` 测试厂商字段中，连接后可读取原有 GAP 设备名。这个模式为连接接收窗口每侧预留 1.024 ms 固定保护时间，再加上按时钟精度计算的余量。普通构建和 Flash 执行版使用名称广播及原有接收时序。

Mac 测试镜像请求 30 ms 的广播间隔，再加入基带调度所用的随机延迟。关闭长包时，裸机版的链路层发送载荷上限为 27 字节，FreeRTOS 的 Mac SRAM 测试镜像使用 15 字节上限，控制器在最后一片收到确认后返还整包的发送额度。两种标准配置的 Host ACL 缓冲区均为 27 字节。FreeRTOS 事件驱动的 Mac 测试镜像为中断主栈预留 512 B，短包版 BLE 和 Idle 任务栈分别预留 13.5 KiB 和 1 KiB。

2026-11-26 在校准数据版本为 2 的 FR8029D 上，Rust 冷启动初始化按 SDK v0.3.6 的配置选择对应的调制解调器参数，用本板出厂校准值计算八组频段参数。普通裸机 SRAM 镜像在 LE 1M、27 字节上限下用三个新测试地址分别做了首次服务发现和一次重连。PacketLogger 在三次首次连接中均记录到 Mac 收到第一页服务列表（`0x11`），从句柄 `0x0007` 续查并收到第二页。六次连接均完成 8 字节带响应写入和逐字节一致的 Notify 回显。

从仓库根目录运行对应探针的验收命令。J-Link 端按下节装载镜像，将 `run_notify_trial` 的第三个参数设为 `2`，观察两次独立连接的写入和发送完成。板端观察窗口要覆盖 Mac 的总超时。

```sh
swift devices/scripts/ble_connect.swift FR29-GAT2 --timeout 120
swift devices/scripts/ble_connect.swift FR29-XN01 --timeout 120
swift devices/scripts/ble_connect.swift FR29-RTOS --timeout 120
```

Mac 脚本支持按名称和测试厂商字段匹配，`connect_attempt` 的 `matched_by` 记录实际使用的字段。连接后脚本核对服务和特征值 UUID。两版都先以 Write Request 发送 20 字节的 `FR29NT75-0123456789A`。首次连接收到写确认和匹配的 Notify 后，Mac 主动断开，再次扫描并连接同一探针，重新订阅后发送 20 字节的 `FR29RC02-abcdefghijZ`。两轮都通过并正常断开时，脚本输出 `reconnect_verified`，退出码为 0。失败时的 JSON 日志包含 `phase`，便于核对扫描、连接、服务发现、订阅、写确认或回显。扫描超时日志还记录收到和匹配目标的广播数。

省略探针名仍使用 `RUST-LINK` 的原有 UUID、写入和独立 Notify 响应。可用 `swift -D BLE_CONNECT_TESTS devices/scripts/ble_connect.swift` 离线核对参数和回显判定。

2026-11-25 实机复测中，两版 SRAM 探针均进入广播阶段，FreeRTOS 版的调度时钟也在推进。Mac 验收脚本分别收到 225 和 238 条广播回调，目标名匹配均为零。被动复测同时查看广播名称和系统缓存名称，两版仍无匹配。原厂固件作为对照，在 45 秒内通过系统缓存名称匹配到两次 `802x_Ble_Periphreal`。Mac 的连接、写入、Notify 和重连仍待实机验收。各轮试验结束后均已复位回原厂应用，Flash 前 12 KiB 读回一致。

后续用同一块板的 PC5 做对照，两版普通 GPIO 输入均为 0/80 个上升沿窗口，复用为 `ANT_TXEN` 后均为 33/420 个。交替开启和停止 Mac 扫描时，两版均未新增板端 `SCAN_REQ` 计数。裸机 SRAM 的临时试验将设备名也放入 `SCAN_RSP`，在 Packet RAM 读回了描述符和设备名，Mac 收到 357 条扫描回调，目标名仍为零。`ANT_TXEN` 只能确认发射使能，实际广播字段、CRC 及 Mac 未发现探针的原因仍待空口抓包。试验结束后原厂向量表、PC5 配置和 Flash 前 12 KiB 均已核对。

Mac 内置控制器的 HCI 对照使用 Apple PacketLogger 27.2 的管理员实时抓取。45 秒内，CoreBluetooth 收到 404 条扫描回调，其中原厂设备按缓存名称匹配 5 次。同一窗口的 PacketLogger 输出为 0 字节。HCI 采集的原厂正对照未通过，两版 Rust 探针的 HCI 有无上报仍待验证。

### 事件驱动 SRAM 候选版

用 `ble-gatt-event-driven` 分别搭配 `ble-gatt-board` 和 `ble-gatt-freertos`。基带 IRQ0 和 TIMER0 分别处理无线事件完成和最早截止时间。裸机通过 WFI 等待，FreeRTOS 的 BLE 任务通过任务通知等待。两版使用同一套 GATT 服务，Notify 按写入长度回显，最多 20 字节。ISR 记录唤醒，BLE 前台仍串行读取和确认基带状态。

从仓库根目录执行以下命令，为当前版本生成 J-Link 装载脚本。FreeRTOS 使用下节所述固定版本的内核检出，可通过 `FREERTOS_KERNEL_DIR` 指定。

```sh
fr_build=target/fr8029d-event-driven-check
fr_radio=devices/firmware/fr8029d-bringup/build-radio.sh
fr_tools=devices/firmware/fr8029d-bringup/tools
fr_elf=thumbv8m.main-none-eabi/release/fr8029d-ble-adv
sh "$fr_radio" --offline --features ble-gatt-board,ble-gatt-event-driven,ble-gatt-mac-probe --target-dir "$fr_build/bare-sram"
sh "$fr_radio" --offline --features ble-gatt-freertos,ble-gatt-event-driven,ble-gatt-mac-probe --target-dir "$fr_build/rtos-sram"
fr_pack=$(mktemp -d "$fr_build/trial.XXXXXX")
python3 "$fr_tools/gatt_notify_memory.py" pack "$fr_build/bare-sram/$fr_elf" \
  "$fr_pack/FR29-GAT2-event.tcl"
python3 "$fr_tools/gatt_notify_memory.py" pack "$fr_build/rtos-sram/$fr_elf" \
  "$fr_pack/FR29-RTOS-event.tcl"
```

每轮只装载一个镜像。以下用裸机举例，换成 FreeRTOS 时两边都用 `FR29-RTOS`。

```sh
fr_tools=devices/firmware/fr8029d-bringup/tools
fr_pack=${fr_pack:?请先构建并打包当前版本的 SRAM 镜像}
fr_trial=$(mktemp -d /tmp/fr8029d-event-trial.XXXXXX)
openocd -f "$fr_tools/fr8029d_openocd.cfg" \
  -f "$fr_pack/FR29-GAT2-event.tcl" -f "$fr_tools/gatt_notify_sram_trial.tcl" \
  -c "run_notify_trial 150 {$fr_trial/stock-prefix.bin} 2" -c shutdown
```

看到 `NOTIFY_ADVERTISING` 后在另一终端运行 `swift devices/scripts/ble_connect.swift FR29-GAT2 --timeout 120`。Mac 端核对两次独立连接的写确认和 Notify，J-Link 端核对不同 `SESSION` 的两条 `NOTIFY_ACK`，记录包含发送令牌和回显值。`PHY_RATES` 记录确认时的板端收发速率，5 表示双向 2M，0 表示双向 1M。试验支持已核对复位向量的出厂镜像和 SDK v0.3.6 外设示例，结尾的 `STOCK_RESTORED` 表示已重启原先驻留在 Flash 的固件。请用同一提交的工具和 SRAM 镜像运行这项试验。

`CONNECT_RX` 分别统计通过校验的连接请求、硬件接收状态拒绝和解码拒绝。`LAST_REJECTION` 的最高位为 0 时，低位保存接收状态字。最高位为 1 时，低位对应 `ConnectError` 从 1 开始的枚举序号。若 Mac 停在扫描阶段，还可查看 `WAKE_STATS`。`WAIT_ATTEMPTS` 统计进入等待前的尝试，实际阻塞需要用调试状态核对。`MIN_LEAD_TICKS` 以 312.5 µs 为单位，`0xffffffff` 表示本轮未提交连接事件。`STACK_WATERMARK` 记录本轮实际栈覆盖深度。

| 早期事件驱动候选版（增加 2M 前的测量） | 裸机 | FreeRTOS |
| --- | ---: | ---: |
| Flash 执行版负载 | 65,084 B | 68,368 B |
| 较同版本轮询版的 Flash 增量 | +5,024 B | +5,728 B |
| Flash 执行版静态 SRAM（含对齐） | 264 B | 616 B |
| Flash 执行版栈预留 | 22,272 B | 19,200 B |
| SRAM 试验版栈预留 | 16,128 B | 16,384 B |

这些数字来自 ELF。SRAM 试验版将镜像和栈放在同一 SRAM 区域。当时 FreeRTOS 试验版的 BLE 任务预留 14 KiB，主栈和 Idle 栈各预留 1 KiB。裸机轮询对照的 SRAM 试验版主栈预留 20.75 KiB。实机栈水位和连接窗口余量待复测。构建轮询对照时，去掉 `ble-gatt-event-driven` 特性并重新打包 ELF。

## M2 驱动拆分前基线

2026-11-27 在源码 `435312a` 上使用 Rust 1.96.0、Apple Clang 21.0.0 和 FreeRTOS-Kernel V11.2.0（`0adc196d4bd52a2d91102b525b0aafc1e14a2386`）。固定 BLE 标准短包、1M/2M 协商、事件驱动、自定义 20 字节回显，关闭可选长包、OTA 和紧凑 XIP。每次拆驱动后用相同配置重建四个 ELF，Flash 预算从 XIP ELF 取，栈水位用独立 SRAM 镜像在板上测。

| 镜像 | Cargo features（每行另加 `ble-gatt-event-driven`） | 本轮 ELF SHA-256 前 12 位 |
|---|---|---|
| 裸机 XIP | `ble-gatt-xip` | `6b55ab854ca0` |
| FreeRTOS XIP | `ble-gatt-xip,ble-gatt-freertos` | `5073d1da23e4` |
| 裸机 SRAM | `ble-gatt-board,ble-gatt-mac-probe` | `31fe169c165f` |
| FreeRTOS SRAM | `ble-gatt-board,ble-gatt-mac-probe,ble-gatt-freertos` | `a0f1f45aaecc` |

从本目录对每行使用独立输出目录，设置 `FEATURES` 为表中功能列表，`OUT` 为该行的目录，再执行下述命令。顺序为构建、对两份 XIP ELF 执行 [compare](tools/gatt_notify_memory.py)、对两份 SRAM ELF 分别执行 pack 和 [J-Link 双会话验收](#事件驱动-sram-候选版)。两次试验均使用同一台 Mac 的 [BLE 客户端](../../scripts/ble_connect.swift)。保留 ELF、compare 输出、两端日志和试验前的 Flash 前缀，以便追溯。

```sh
cargo build --locked --offline --release --target thumbv8m.main-none-eabi \
  --bin fr8029d-ble-adv --features "ble-gatt-event-driven,$FEATURES" --target-dir "$OUT"
```

| XIP 链接指标（B） | 裸机 | FreeRTOS | FreeRTOS 增减 |
|---|---:|---:|---:|
| Flash 应用载荷 | 69,304 | 72,576 | +3,272 |
| 静态 RAM（data、bss 及对齐） | 600 | 944 | +344 |
| 栈总预留 | 22,272 | 19,200 | −3,072 |
| 应用 SRAM 总预留（含 256 B 诊断区） | 23,128 | 20,400 | −2,728 |

裸机 XIP 栈全部用于主栈；FreeRTOS XIP 分别给中断主栈、BLE 任务栈和 Idle 栈预留 1,792、16,384 和 1,024 B。以上 Flash 载荷取自应用段，不计启动区。SRAM 探针自身的静态 RAM 为裸机 184 B、FreeRTOS 528 B。

| SRAM 探针栈（B） | 预留 | 本轮触及 | 剩余 |
|---|---:|---:|---:|
| 裸机主栈 | 16,128 | 12,908 | 3,220 |
| FreeRTOS 中断主栈 | 512 | 144 | 368 |
| FreeRTOS BLE 任务栈 | 13,312 | 12,916 | **396** |
| FreeRTOS Idle 栈 | 1,024 | 80 | 944 |

**修前记录（`435312a`）**：BLE 功能两版通过，FreeRTOS SRAM 栈余量未达标。 每版先连接并订阅，带响应写入 `FR29NT75-0123456789A`，断开后重扫、重连、重新订阅并写入 `FR29RC02-abcdefghijZ`。Mac 四次均收到写确认和逐字节相同的 Notify；J-Link 在两版各记录两个不同会话的确认，四次均为双向 2M。每轮结束都恢复 Flash 驻留固件并核对前 12 KiB。

FreeRTOS 探针在两轮通信成功后以栈检查失败退出，BLE 栈剩余量较原有 512 B 门槛少 116 B。后续拆分继续使用 512 B 门槛。表中水位仅覆盖本轮 SRAM 探针的两次连接；XIP 镜像的运行栈、采集并发和最坏路径须分别实测。

### M2 短包 FreeRTOS SRAM 栈修复与复测

相同的编译配置和客户端下，标准事件驱动 SRAM 镜像将 512 B 分给 BLE 任务。向量表从 `0x20006e00` 移到 `0x20007000`，仍按 512 B 对齐；中断主栈、诊断区随镜像后移，大小保持原值。链接器检查任务栈总量及镜像上界。验收继续要求 BLE 栈至少剩余 512 B。

| FreeRTOS 指标（B） | 修前 | 修后 |
|---|---:|---:|
| XIP Flash 应用载荷 / 静态 RAM | 72,576 / 944 | 72,576 / 944 |
| XIP 栈总预留 / 应用 SRAM 总预留 | 19,200 / 20,400 | 19,200 / 20,400 |
| SRAM 探针载荷 / 静态 RAM | 68,440 / 528 | 68,440 / 528 |
| SRAM 探针栈总预留 / 应用 SRAM 总预留（不含镜像） | 14,848 / 15,632 | 15,360 / 16,144 |
| SRAM BLE 栈预留 / 实测触及 / 剩余 | 13,312 / 12,916 / 396 | **13,824 / 12,916 / 908** |
| SRAM 中断主栈预留 / 触及，Idle 栈预留 / 触及 | 512 / 144，1,024 / 80 | 512 / 144，1,024 / 80 |

修后 SRAM ELF 的 SHA-256 为 `e3be42fb184488d0172537006378badc8fd894f53b967c5ca5a00296ce7b0926`。同一台 Mac 对该镜像独立装载、复测两遍。每遍首次连接写入`FR29NT75-0123456789A`（20 字节），主动断开后重扫、重连、重新订阅，再写入 `FR29RC02-abcdefghijZ`（20 字节）。四次 Write Request 均获确认，四次 Notify 逐字节匹配，板端四次发送确认均为双向 2M。两遍的 BLE 栈水位相同，超过剩余量门槛 396 B。每遍结束已复位回 Flash 驻留固件并回读核对前 12 KiB。裸机两份标准镜像重建的资源数字与修前一致。

### M2 长包 FreeRTOS SRAM 基线

在上述 FreeRTOS SRAM 配置上增加 `ble-gatt-dle`。修前链接映射显示，可执行区从 `0x20005e00` 到 `0x20018000`（末地址不含），容量为 74,240 B，而载荷需要 74,244 B。仅在实验中挪动边界让镜像暂时链接后，实机启动 BLE 任务即触发 Cortex-M33 栈下限异常。最终修复保留原分区、四个 Host 长包缓冲及 BLE 任务栈预留：先构造 HCI 控制器，再由 Host future 借用其队列，避免在嵌套轮询中构造长包状态。CI 的事件驱动 SRAM 构建和打包矩阵已纳入 FreeRTOS 长包配置。

| FreeRTOS 事件驱动长包指标（B） | 修前 | 修后 |
|---|---:|---:|
| SRAM 应用载荷（含 Mac 探针） | 74,244（映射需求，超 4） | 73,660（余 580） |
| SRAM 静态 RAM，含对齐 | 1,480 | 1,480 |
| SRAM 主栈 / BLE 栈 / Idle 栈预留 | 512 / 13,312 / 1,024 | 512 / 13,312 / 1,024 |
| SRAM 应用 RAM 预留（含栈和 256 B 诊断区，另计可执行载荷） | 16,584（映射） | 16,584 |
| XIP Flash 应用载荷 / 静态 RAM | 78,508 / 1,896 | 77,932 / 1,896 |
| SRAM 实测 BLE 栈水位 / 剩余，常规 20 B 回显 | 无可运行镜像 | 11,944 / 1,368 |
| SRAM 实测 BLE 栈水位 / 剩余，244 B 验收回显 | 无可运行镜像 | **12,608 / 704** |

**Mac 与 J-Link 实测（2026-11-27）。** 常规长包镜像（ELF SHA-256 前缀 `7a43b6b1aa9d`）完成首次连接和重连，两轮 20 B 写入与 Notify 均逐字节匹配。另在临时验收副本上将自定义回显容量和 `echo_fragment` 诊断识别上限扩为 244 B，FFF3 写入上限维持 20 B。该验收镜像载荷 73,756 B、静态 RAM 1,480 B，ELF SHA-256 前缀为 `153ba1d439bd`。关闭 Mac 专用广播标记的常规长包 SRAM 版也已链接通过（73,668 B）。

同一台 Mac 独立装载满长包验收镜像两遍。每遍在首次连接和主动断开重连后分别订阅、带响应写入、接收 Notify。第 i 个字节按 `(17 × i + 轮次) mod 256` 生成（i 从 0 开始，轮次为 1 或 2）。四次均收到写确认并回显完整 244 B。每个会话在对应 Notify 确认时，J-Link 读取 `FR29_DLE_OBSERVATIONS`，双向协商均为 251 B / 2,120 µs，最大 RX、最大已提交 TX 和最大已确认 TX 均为 251 B（244 B 值 + 3 B ATT + 4 B L2CAP），收发均为 LE 2M。

两遍满长包复测的主栈、BLE 栈、Idle 栈水位均为 144、12,608、80 B。BLE 栈剩余 704 B，高于原门槛 192 B。每遍均用 SRAM 临时镜像，结束时已复位回驻留固件并回读核对 Flash 前 12 KiB。上述运行水位仅适用于所列 SRAM 测试负载。

## FreeRTOS 单应用任务

`ble-gatt-freertos` 把同一个 Rust BLE 循环放进一个静态分配的 FreeRTOS 任务。内核另有一个 Idle 任务。射频、Host 和 GATT 继续使用 Rust 实现，RTOS 部分使用上游 FreeRTOS-Kernel V11.2.0 的 Cortex-M33 端口和 C 内核。BLE 任务栈为 16 KiB，Idle 栈为 1 KiB，中断主栈为 1792 B。内核使用静态分配。

从仓库的 `devices/` 目录构建 SRAM 实验镜像。需要能交叉编译 Cortex-M33 的 Clang，可通过 `FREERTOS_CLANG` 指定。已有内核检出可以通过 `FREERTOS_KERNEL_DIR` 提供绝对路径。

```sh
git clone --depth 1 --branch V11.2.0 https://github.com/FreeRTOS/FreeRTOS-Kernel.git \
  target/fr8029d-freertos/kernel
sh firmware/fr8029d-bringup/build-radio.sh --features ble-gatt-freertos --target-dir target/fr8029d-freertos/build
python3 firmware/fr8029d-bringup/tools/gatt_notify_memory.py pack \
  target/fr8029d-freertos/build/thumbv8m.main-none-eabi/release/fr8029d-ble-adv \
  target/fr8029d-freertos/rtos-trial.tcl
openocd -f firmware/fr8029d-bringup/tools/fr8029d_openocd.cfg \
  -f target/fr8029d-freertos/rtos-trial.tcl \
  -f firmware/fr8029d-bringup/tools/gatt_notify_sram_trial.tcl \
  -c 'run_notify_trial 240 target/fr8029d-freertos/stock-before-trial.bin' -c shutdown
```

手机连接 `FR29-RTOS`，在同一个 GATT 特征值上开启 Notify，再以 Write Request 写入 UTF-8 文本 `FR29NT75-0123456789A`。验收以手机自动收到相同 20 字节和 J-Link 记录的板端通知为准。退出时脚本复位回原厂固件并核对 Flash 前 12 KiB。

SRAM 验收从 FreeRTOS 的 BLE 任务栈预留量减去实测水位，输出 `BLE_STACK_GUARD FREE=… MIN=…`。默认至少保留 512 B，低于门槛时脚本在恢复原厂并校验后返回失败。需要更高余量时，可用第四个参数指定字节数，例如 `run_notify_trial 120 /tmp/fr29-stock-prefix.bin 2 768`。水位只覆盖本轮执行路径，中断主栈和 Idle 栈分别记录。

2026-11-26 的满长包复测使用临时的 244 字节 GATT 测试值。Mac 在首次连接和重连后均写入并收到逐字节一致的 Notify，基带记录了 251 字节的 RX、TX 和 TX 确认。FreeRTOS 事件驱动 SRAM 镜像的 BLE 栈在固定 1M、协商到 2M 时分别余下 736 B、768 B，轮询镜像分别余下 3,208 B、3,176 B。

分别用 `ble-gatt-xip` 和 `ble-gatt-freertos,ble-gatt-xip` 构建 Flash 执行版，交给 `gatt_notify_memory.py compare <裸机 ELF> <FreeRTOS ELF>` 比较 Flash 负载和 SRAM 预留。栈用量取自 SRAM 实验的填充值覆盖深度。

Flash 空间紧张时可选 `ble-gatt-xip-compact,ble-gatt-event-driven`；FreeRTOS 再加 `ble-gatt-freertos`。该开关包含 `ble-gatt-xip`，复用 SRAM 镜像已有的紧凑复制、移动和填充例程。原事件驱动 Flash 预算分别为 68 KiB 和 72 KiB。已离线验证配置快照的断电恢复、重叠复制和非对齐访问，无线中断时序仍待实测。[双槽配置预算](../../../crates/moteframe-storage/storage-config-snapshot.md#双槽实现和测试代码的-flash-占用)

实机复测中，手机连接并订阅 `FR29-RTOS` 后带响应写入 `FR29NT75`。J-Link 记录到 Write Response（`0x13`）、带相同 8 字节的 Notify（`0x1B`）和发送完成。手机显示的特征值为 HEX `465232394e543735`。复测期间有一次连接在服务发现时断开，重连后完成验收。实验在 SRAM 中执行，结束后复位回原厂固件。

| 项目 | 裸机 Notify | FreeRTOS 单应用任务 |
| --- | ---: | ---: |
| Flash 执行版负载 | 58,988 B | 61,560 B |
| Flash 执行版静态 SRAM 含对齐 | 228 B | 540 B |
| 栈总预留 | 22,272 B | 19,200 B |
| Flash 执行版应用 SRAM 总预留，含栈和诊断区 | 22,756 B | 19,996 B |
| SRAM 实机的 BLE 执行栈覆盖深度 | 11,464 B（主栈） | 11,472 B（BLE 任务栈） |
| SRAM 实机的中断主栈和 Idle 栈覆盖深度 | 共用主栈 | 152 B 和 80 B |

裸机栈覆盖深度来自前一轮同板 Notify 实验。FreeRTOS 版的 SRAM 总预留较小，主要来自这次选用的栈尺寸。Idle 栈数值包含内核初始化任务上下文，不能单独证明空闲任务曾运行。Flash 执行版的两个数值列由 ELF 计算，冷启动及运行栈尚未上板核对。

### FR8029D 1 MiB Flash 分区 v1

适用介质为这块 FR8029D 的 1 MiB P25Q80。下表使用**物理字节偏移，包含起点、不含终点**。XIP 映射地址需加 `0x10000000`。v1 给纯 Rust 产品、受控升级器及其回退链使用，默认启动不自动取得配置写权限。

| 分区 | 起点 | 终点 | 容量 | 用途 |
|---|---:|---:|---:|---|
| 主启动头 | 0x00000 | 0x01000 | 4 KiB | 启动元数据 |
| OTA 安装信息 | 0x01000 | 0x02000 | 4 KiB | SDK OTA 信息、安装标志；启动续搬的实际元数据足迹待验证 |
| 应用 | 0x02000 | 0x3C000 | 232 KiB | 完整 XIP 载荷，含向量表和 SRAM 初始化数据 |
| FlashEnv | 0x3C000 | 0x40000 | 16 KiB | 保留 SDK FlashDB |
| 配置 A | 0x40000 | 0x41000 | 4 KiB | 第一个独立擦除槽 |
| 配置 B | 0x41000 | 0x42000 | 4 KiB | 第二个独立擦除槽 |
| OTA 暂存 | 0x42000 | 0x7C000 | 232 KiB | 只暂存一份最大应用 |
| 保留 | 0x7C000 | 0x100000 | 528 KiB | v1 不分配给应用、OTA 或配置 |

**升级包口径。** v1 的载荷是从向量表开始的一段原始应用字节。禁止把整片备份、多段镜像、压缩包或带有未解析头尾的容器作为这种载荷提交。调用方在擦写前绑定板型、布局代际、镜像身份和准确长度；流式协议必须先提供可信的长度和摘要，并限定每块的地址和累计长度。发布安装标记前校验完整载荷和实际启动参数；复位续搬必须沿用同一计划。只在接收结束才知道总长度的升级器不能授予 v1 写权限。

**物理足迹。** v1 只接受暂存起点 `0x42000`、执行偏移 `0x02000`、8 KiB 搬运单元及非空载荷。把长度向上取整到 8 KiB，暂存端以 4 KiB 扇区擦除至取整后的末尾，以便末块未写部分保持 `FF`。目标端按完整的末块计算。最大合法包共 29 个搬运块，暂存末端为 `0x7C000`，目标末端恰好为 `0x3C000`。多一个字节就需第 30 块并侵入 FlashEnv。两端必须在第一条擦写命令前同时通过检查。Rust XIP 链接也受应用上限约束，现有 GATT 镜像另受更小的原链接预算约束。

**SDK 对照。** 留档的 SDK v0.3.6 镜像头和载荷 CRC 均通过，载荷长 `0x2D040`，按 v1 搬运到 `0x30000` 为止。SDK 的 `ble_simple_peripheral/src/fal_cfg.h` 将 FlashEnv 定在 240–256 KiB，`examples/common/ota/ota.c` 写入的升级请求指定执行偏移和 8 KiB 搬运单元；主启动头中现存的参数与升级请求须分别解析。原版 `ota_handle.c` 的擦除入口只有下界检查，SDK 原链接脚本也未预留这两个槽。允许回退到该 SDK 并继续使用原 OTA、或允许维护工具整片擦除的产品，均不能承诺保留配置。放行前还须证实 ROM 安装、元数据更新及断电续搬均遵守边界。

**离线复测。** 在本固件目录执行 `cargo test --locked --offline --features qspi-config --test flash_layout --test qspi_config`。寄存器驱动以外的分区模型调用同一 Rust 预检后才记录擦写，用非空哨兵核对 FlashEnv、两个配置槽和尾部；覆盖最大包、末块补齐、超限一字节、错误起点、声明长度失配及溢出。[分区与预检实现](src/flash_layout.rs) · [升级回归](tests/flash_layout.rs)

### 纯 Rust OTA 服务 v1

事件驱动 XIP 固件通过 `ble-gatt-ota` 启用此服务，FreeRTOS 再加 `ble-gatt-freertos`。默认构建继续提供原 GATT 服务。维护版在编译时从 `FR29_OTA_IMAGE` 指定的、适用于本板及布局 v1 的**下一版原始应用**计算长度、IEEE CRC-32 和 SHA-256，仅把这 40 字节编入接收器。发布者须先确认该应用及其回退链遵守本布局。该策略一次授权一份确切镜像，更换授权目标须重新构建接收器。包 CRC 用于传输检查，发布许可由预置摘要决定。

ROM 搬运后，裸机和 FreeRTOS 的 GATT XIP 应用都在启动 BLE 或调度器前核对 P25Q80 的 JEDEC ID 和两个状态寄存器。已保护时直接启动。检测到 ROM 留下的 `SR1=0x00、SR2=0x02` 时，应用从 SRAM 执行易失状态寄存器写入，只设置 SR1，然后回读确认 `SR1=0x7C、SR2=0x02`。芯片或状态不匹配、或回读失败时停止启动。维护镜像使用独立的测试蓝牙地址，便于 Mac 区分维护版和普通应用的 GATT 服务表。

从本固件目录构建裸机维护版：

```sh
export FR29_OTA_IMAGE=/absolute/path/to/approved-next-app.bin
sh build-radio.sh --offline --features ble-gatt-ota
```

原始应用从向量表开始，包含 SRAM 初始化段。整片备份、ELF 或带启动头的全片刷机文件不能直接作为载荷。FreeRTOS 构建沿用现有 `FREERTOS_KERNEL_DIR`。支持续传的标准事件驱动 OTA 镜像链接上限为裸机 70 KiB + 320 B，FreeRTOS 74 KiB。FreeRTOS OTA 维护版为 BLE 任务预留 19 KiB 栈。

用同一份已批准镜像与 `89708b4` 对比，裸机 Flash 载荷从 71,672 B 增至 71,824 B，FreeRTOS 从 74,728 B 增至 74,816 B。静态 RAM 分别维持 608 B 和 952 B，两版总栈预留均为 22,272 B。这组数据来自 ELF 链接结果，运行栈水位仍待实测。

**2026-12-08 · FreeRTOS v1 启动栈回归。** 在 `879920f` 上修复了事件驱动 GATT 入口的嵌套 future。旧长包维护镜像在接收首包前栈溢出，旧短包新应用在启动广播时栈溢出。两个入口现在都在轮询前构造控制器。FR8029D DEV0.2 使用同一台 Mac 和 J-Link，运行记录为 `v1-stack.nwrQ3eWS`。

| FreeRTOS XIP 配置 | Flash 载荷，修前 → 修后 | 静态 RAM | BLE 栈预留 |
|---|---:|---:|---:|
| v1 长包维护 | 79,380 → 80,324 B | 1,900 B | 19,456 B |
| v1 短包维护 | 73,288 → 73,088 B | 956 B | 19,456 B |
| 普通短包新应用 | 68,472 → 68,104 B | 948 B | 16,384 B |

在相同的 19 KiB 任务栈下，仅消除嵌套 future 后，长包上传仍曾在 51,171 B 和 23,554 B 断链。FreeRTOS v1 长包维护连接现在与 A/B OTA 复用连接参数请求，当前间隔小于 55 ms 时请求 60–75 ms。是否采纳由对端决定。裸机 v1 和普通新应用沿用原参数。

同一份 FreeRTOS 长包维护镜像连续两轮以每包最多 239 B 传完 68,104 B，均为 285 次写入、0 次续传，上传用时 43.801 s 和 44.027 s，FINISH 均在 0.749 s 返回。完成校验后测得 BLE 任务栈余 7,072 B；两轮新应用重连、写入和回显后均余 6,936 B。最终构建的可烧录字节与实测镜像逐字节相同。该 FreeRTOS 长包维护镜像的可烧录载荷 SHA-256 为 `0c638c6d2c5379bb5326fc6ae523f83ef50e55fefdc81c2e12959c3629ad8642`。

Mac 用短包维护版写完 68,104 B 并收到 FINISH 成功响应，实测 BLE 栈余 8,976 B。新应用能启动广播，两轮重连、20 B 带响应写入及 Notify 原样回显后栈余 6,972 B。裸机长包回归传完 65,072 B，重启后两轮回显通过。各通过轮次均回读确认已安装应用、FlashEnv 和配置 A/B。最终恢复 SDK v0.3.6，1 MiB 全片与试前逐字节一致，写保护 SR1/SR2 为 0x7C/0x02。

**2026-12-08 · FR8029D 升级 heapless 0.9.4。** 在 `0a858df` 上只更新本固件的依赖声明及锁文件。旧锁文件复现 RUSTSEC-2026-0574 至 0582 共九条公告。新锁文件通过四组 `make supply-chain` 审计及 FR8029D 全特性审计。`make check build`、v1 和 A/B 主机回归、裸机和 FreeRTOS 的长包维护及配套新应用 XIP 构建均通过。FR8029D DEV0.2、同一台 Mac 和 J-Link 的实测记录为 `heapless-094.4e72aniI`。

| XIP 配置 | Flash 载荷 0.9.3 → 0.9.4（B） | 静态 RAM，两版相同（B） | 栈预留，两版相同（B） | 实测最小栈余量 0.9.3 → 0.9.4（B） |
|---|---:|---:|---:|---:|
| 裸机 v1 长包维护 | 75,996 → 75,964 | 1,548 | 22,272 | 9,924 → 9,924 |
| 裸机新应用 | 65,072 → 65,080 | 604 | 22,272 | 12,868 → 12,868 |
| FreeRTOS v1 长包维护 | 80,324 → 80,284 | 1,900 | 19,456 | 7,072 → 7,072 |
| FreeRTOS 新应用 | 68,104 → 68,104 | 948 | 16,384 | 6,936 → 6,936 |

裸机在两版应用复位入口用 J-Link 填充 MSP 栈，分别在维护固件 FINISH 后和新应用重连回显后读取水位。FreeRTOS 对比 BLE 任务栈，上版取前述两轮实测，本版取两轮最低值。FreeRTOS 另预留 MSP 1,792 B 和空闲任务栈 1,024 B。

Mac 对升级后的裸机传完 65,080 B，273 次写入，耗时 24.333 s，FINISH 用时 0.628 s。FreeRTOS 两轮各传完 68,104 B，285 次写入，耗时 43.801 s 和 43.800 s，FINISH 分别用时 0.749 s 和 0.750 s。每轮数据载荷最多 239 B，均为零续传。每次新应用启动后，两轮重连及 20 B 带响应写入和 Notify 回显通过。安装应用的物理回读与目标镜像相同，FlashEnv 和配置 A/B 与试前一致。每轮恢复 SDK v0.3.6 后，1 MiB 全片回读均与试前备份逐字节一致，最终空闲 SR1/SR2 为 `0x7C/0x02`。

本轮可烧录载荷 SHA-256 如下。

| 配置 | 长包维护镜像 | 新应用 |
|---|---|---|
| 裸机 | `66940e0db0ab0ae2addcc976b87e5d03d00ac9eac61bc8aae6303b5699de0039` | `5b728327ddbe8952ee91e9140012fb8ebcd7cfe174f96ce6ef94a9e79e6b6e23` |
| FreeRTOS | `860f25d70a77372a9b427d025da2370e7e6dda3163c683360679bcd4cb0490f3` | `00230f0cfc06fcd05add712afcfd315fc9a2062e19d50895405677556b830a31` |

#### FreeRTOS v1 下载中复位（2026-12-08）

FR8029D DEV0.2 在 `3c67d07` 上复用上述 `heapless 0.9.4` FreeRTOS 长包维护镜像及新应用，载荷摘要分别为 `860f25d70a77372a9b427d025da2370e7e6dda3163c683360679bcd4cb0490f3`、`00230f0cfc06fcd05add712afcfd315fc9a2062e19d50895405677556b830a31`。记录编号 `rtos-v1-reset.OgdURd3b`。

Mac 已收到 4,302 B 的写响应后，保持供电，通过 J-Link 复位。暂存区首个 4 KiB 与目标镜像一致。Mac 重连发送旧 `RESUME(4096)`，收到 CoreBluetooth 写失败；板端记录的最后一对 ATT 操作码为写请求 `0x12` 和错误响应 `0x01`。在这一请求前后，OTA 擦除和页编程入口的两个硬件断点均未命中，暂存区前 8 KiB 逐字节一致。

新的 `BEGIN` 从 0 传完 68,104 B，每包最多 239 B，共 285 次数据写入，零续传，上传用时 43.578 s，`FINISH` 在 0.750 s 返回成功。J-Link 命中新应用入口，SR1/SR2 从入口的 `0x00/0x02` 恢复到运行时的 `0x7C/0x02`。Mac 两轮连接分别完成不同的 20 B 带响应写入及原样 Notify。应用区物理回读与上传镜像一致，FlashEnv 和配置 A/B 在重启前后均与试前相同。恢复 SDK v0.3.6 并复位后，独立回读 1 MiB 与试前备份逐字节一致，SHA-256 均为 `072524958e690a560a70e50ef64ac6d3992aaa8c908ff240d7042cc0d577b5ed`，最终空闲 SR1/SR2 为 `0x7C/0x02`。

#### v1 客户端收发规则

客户端在服务 `2f8029e0-7ff7-48b0-a64e-d6ebc735b251` 的特征值 `2f8029e1-7ff7-48b0-a64e-d6ebc735b251` 上依次使用 ATT **Write Request**，每条等到响应再发下一条。所有整数均为小端。原 SDK OTA 客户端需要适配此协议。

| 帧 | 字节内容 | 成功响应的含义 |
|---|---|---|
| BEGIN | `01` + 长度 u32 + CRC-32 u32 | 与预置清单一致，暂存及向上取整的搬运范围均已通过预检，尚未擦写 |
| DATA | `02` + 载荷相对偏移 u32 + 非空数据 | 已顺序接收；凑满页或到达末字节时编程。默认 MTU 23 每次可送 15 B |
| FINISH | `03` | 已从 Flash 回读核验载荷及末块填充，安装头回读一致，重新核对暂存和搬运范围，最后写入并回读启动标记 |
| RESUME | `04` + 原长度 u32 + 原 CRC-32 u32 + 载荷相对偏移 u32 | 同一镜像在新 BLE 连接上恢复，保留偏移以前的完整 4 KiB 扇区 |

客户端用最后收到 ATT 成功响应的连续字节数向下取整到 4 KiB，作为重连时的 RESUME 偏移。RESUME 成功后从该偏移重发，接收器在该扇区首个页写前重新擦除扇区。已暂停的传输拒绝 DATA 和 FINISH，错误的 RESUME 保留断点。设备复位后 RAM 断点丢失，客户端收到 RESUME 错误可通过 BEGIN 从偏移 0 下载。旧客户端也可在重连后直接 BEGIN。活动传输遇到错误会返回 ATT 错误并丢弃接收状态。

下载时安装标记保持无效。FINISH 成功后由下一次系统复位触发 ROM 安装，已有待安装标记时禁止再次下载覆盖其源。SDK v0.3.6 的次级安装头依据 `examples/common/ota/ota.h` 和 `ota.c::ota_reboot` 编码，48 B 前缀在物理 `0x1000`，最后的 4 B 标记在 `0x1030`。确认发布表示安装已挂起。

离线可运行 `cargo test --locked --offline --features boot-supervisor,ota-v1,qspi-config,ble-gatt-event-driven`。Rust Host 经脚本化无线边界接收最大 232 KiB 镜像，中途断连后从 4 KiB 续传，首扇区只擦一次。NOR 模型覆盖超出 1 B 零擦写、安装头损坏时不发布、安装标记写一半后重试。搬运模型以实测每 8 KiB 块的进度标记为依据，在第 1、15、29 块模拟擦除和页写途中共五次中断。恢复后应用逐字节一致，预填非空的 FlashEnv、配置 A/B 和尾部保留区一致。NOR 忙期间的真实断电行为仍待上板验证。

#### 可选 Rust 启动管理器和 A/B 应用布局

`boot-supervisor` 生成独立的 `fr8029d-boot`。ROM 从原应用入口启动它。布局 v2 的应用按槽地址单独链接。

| 物理偏移（结束不含） | 用途 |
|---|---|
| `0x02000..0x06000` | 启动管理器，16 KiB |
| `0x06000..0x3C000` | 应用槽 A，216 KiB |
| `0x3C000..0x42000` | 原地址的 FlashEnv 和配置 A/B |
| `0x42000..0x78000` | 应用槽 B，216 KiB |
| `0x7C000..0x7E000` | 两个独立 4 KiB 启动记录扇区 |

管理器首先检查上一版的向量表和 SHA-256，再校验试启动镜像。它先将“已尝试”写入另一扇区并回读确认，再开启独立看门狗并跳转。当前 BLE 验证应用在本地射频初始化成功后确认，确认记录写入成功后关闭看门狗。下一次复位若仍是“已尝试”，管理器选择上一版。确认后发生的应用故障属于产品运行期恢复。启动记录使用独立提交页，编程和擦除期间采用 SRAM 命令和异常入口。已识别的 NOR 若在复位后空闲但仍保留写使能，管理器清除并回读该锁存位，再恢复写保护。

分别交叉构建管理器和槽 A/B 的 `fr8029d-ble-adv`。FreeRTOS 应用构建再加 `ble-gatt-freertos`。每次构建用独立的 `--target-dir` 保留 ELF。

```sh
cargo build --locked --offline --release --target thumbv8m.main-none-eabi \
  --target-dir target/boot-v2 --features boot-supervisor --bin fr8029d-boot
sh build-radio.sh --offline --target-dir target/slot-a --features boot-slot-a
sh build-radio.sh --offline --target-dir target/slot-b --features boot-slot-b
python3 tools/pack_boot_v2.py backup.bin \
  target/boot-v2/thumbv8m.main-none-eabi/release/fr8029d-boot \
  target/slot-a/thumbv8m.main-none-eabi/release/fr8029d-ble-adv layout-v2.bin \
  --trial target/slot-b/thumbv8m.main-none-eabi/release/fr8029d-ble-adv
```

打包工具生成离线文件，并验证 FlashEnv、配置 A/B 内容与备份逐字节相同。首次设置布局 v2 使用离线包，也可在包中预置试启动镜像。BLE OTA v1 继续走原 ROM 搬运路径，固件编译时禁止把 v1 接收器与布局 v2 应用混用。首个启动记录提交前中断的布局初始化，需要从外部恢复。

管理器的 Flash 载荷为 10,256 B，静态 RAM 为 1,024 B，MSP 预留 4,096 B。应用接管 SRAM 后复用这些地址。槽 A/B 应用同一运行时的链接占用一致。裸机应用 Flash 载荷 73,080 B、静态 RAM 2,048 B、栈预留 22,272 B。FreeRTOS 应用分别为 76,432 B、2,392 B 和 19,200 B。

#### 通过 BLE 更新 v2 备用槽

为当前槽的固件启用 `ble-gatt-ota-ab`，并设置 `FR29_OTA_AB_ELF` 指向为另一槽链接的已批准应用 ELF。构建会校验目标槽地址并固定载荷长度、CRC-32 和 SHA-256。备用槽上限为 216 KiB。客户端沿用同一个 OTA 服务和 `BEGIN`、`DATA`、`RESUME`、`FINISH` 帧。接收器以启动记录中已确认的当前槽为准，按镜像相对偏移写入另一槽。

首次为开发板制作 v2 维护镜像时，用 `openssl rand -hex 8` 生成 16 位十六进制板号，记在该板的标签或台账，并通过 `FR29_OTA_DEVICE_ID` 配入镜像。同一块板的 A/B 槽维护镜像都用同一个板号，每块板单独生成板号和维护镜像。Mac 工具在首次写入和重连前都核对广播中的板号。

已装旧版 v2 维护镜像的开发板，先通过现有的离线布局 v2 安装流程写入该板的新版维护镜像，再使用此处的 Mac 工具。旧版广播缺少板号，工具会跳过它。

以下为当前 A 升级到 B 的裸机示例，沿用上方构建的槽 B ELF。反向时交换槽名。FreeRTOS 的两个应用均追加 `ble-gatt-freertos`。

```sh
next="$PWD/target/slot-b/thumbv8m.main-none-eabi/release/fr8029d-ble-adv"
export FR29_OTA_DEVICE_ID='<此板标签上的 16 位十六进制编号>'
FR29_OTA_AB_ELF="$next" sh build-radio.sh --offline --target-dir target/slot-a-ota --features boot-slot-a,ble-gatt-ota-ab
python3 tools/pack_boot_v2.py ota-payload b "$next" > slot-b-ota.bin
```

从仓库根目录运行以下命令。先以 `--list` 查看附近开发板广播的编号，并与板上标签核对。裸机版使用 `FR29-XN01`，FreeRTOS 版使用 `FR29-RTOS`。

```sh
swift devices/scripts/ble_ota.swift --list
swift devices/scripts/ble_ota.swift FR29-XN01 \
  devices/firmware/fr8029d-bringup/slot-b-ota.bin --device-id "$FR29_OTA_DEVICE_ID"
```

Mac 按每次连接实际协商的单次写入上限切包，扣除 5 B OTA 帧头，最多发送 239 B 固件数据。两版可追加 `ble-gatt-dle` 构建长包固件。工具用 `--disconnect-after <字节数>` 验证续传，用 `--max-data 15` 对照客户端短包，并分别记录上传和 `FINISH` 的耗时。

连接间隔小于 55 ms 时，维护固件会向中心设备请求 60～75 ms。实际间隔仍由中心设备决定。首次 `BEGIN` 核对启动记录时用 5 ms 窗口。镜像回读、校验按每批最多 512 B 预留 12 ms，写启动记录单独预留 45 ms。写入 `DATA` 时也按需为扇区擦除和页编程预留时间。固件逐步检查实际射频截止时间，等待超过 24 秒仍没有足够窗口时保留已接收状态，返回 ATT `0x11`。

`DATA` 断连或收到 `0x11` 后，Mac 重新连接同一板卡，按已应答字节数向下取整到 4 KiB 并发送 `RESUME`。设备复位会丢失 RAM 中的续传进度。完整校验通过后才写入待试启动记录并回复 `FINISH` 成功。收尾期间断线、丢失应答或收到 `0x11` 时，Mac 重连后先重发 `FINISH`。若待试记录已发布且完整，固件重新校验后确认成功。若重发明确收到 ATT `0x13`，工具尝试从原检查点续传，固件只接受仍保有挂起传输状态的请求。

v2 维护镜像采用由板号、运行时、当前槽和批准镜像摘要共同确定的静态随机蓝牙地址。每份镜像的地址在断连续传时保持稳定，Mac 按新地址发现包含 Service Changed 特征的 GATT 表。客户端用服务和特征值 UUID 查找 OTA 入口。FreeRTOS v2 为 BLE 任务预留 21 KiB 栈，容纳待回复的 ATT 请求、分批校验状态和启动记录提交路径。

复位后由 v2 启动管理器试启动新版，启动失败后选择原槽。若原槽收到 `BEGIN` 时仍存在待试记录，设备同样分批回读校验。镜像完整时拒绝覆盖，确认损坏后才清除记录并允许重新下载。读取失败时保留原记录。下一版也可启用 OTA 维护入口，并在其构建时指定下一份已批准的对槽 ELF。

离线验证覆盖两种运行时的 A→B、B→A，分别验证确认新版和模拟复位回退。GATT 脚本覆盖服务发现、断线续传和分批校验，NOR 模型用非空 FlashEnv、配置 A、配置 B 做整片逐字节比对。设备 CI 通过构建产物运行同一组模型。v1 入口继续保留。

**主从切换离线回归。** 在本固件目录运行 `cargo test --locked --offline --features ble-dual-role-runner --lib --test dual_runner`。同一个 TrouBLE Host 覆盖主机停止、从机维护广播和主机恢复。脚本射频验证写响应只有收到链路层 ACK 才完成。主从运行器与实际 A/B 接收器的联测覆盖未授权及窗口不足时零擦写、4 KiB 断连续传、FINISH 应答丢失后的无重复写入，以及保留区逐字节不变。要求 NOR 空闲且保护回读正常，并再次核对启动记录，待确认的安装继续留在维护模式。签名维护的长短包回放与资源对比见[主从版签名长包](#t3-主从版签名长包)。[主从及升级方案](../../../docs/architecture/fr8029dp-display-platform.md#主从切换与-ota)

216 KiB 是单槽的布局上限。离线模型覆盖 A、B 两槽满容量时重复 `BEGIN` 的分批校验和零擦写拒绝。用预置的 216 KiB 待试镜像复现 `FINISH` 断链时，旧版每 2 KiB 一批的板端典型耗时为启动记录读取约 2.7 ms、镜像回读约 3.6 ms、SHA-256 约 10.1 ms、CRC-32 约 5.1 ms。失败记录中有 21 个连接时隙错过了提交时间，随后有一槽在计划开始的同一个粗时钟刻才提交。基带没有报告完成，调度看门狗回收链路，累计只校验了 54 KiB。

按射频截止时间分批后，裸机和 FreeRTOS 用同一台 Mac 各重试三次 `FINISH`，均约 13 秒收到成功应答，随后在同一连接读到 8 B。两版重复 `BEGIN` 均拒绝覆盖，Flash 全片与请求前一致。FreeRTOS 未记录连接时隙错过提交时间或基带调度超时，BLE 任务栈剩 2,480 B。本轮使用预置镜像验证满槽回读校验和应答。台架日志保存在本地 `target/fr29-ota-finish-trace.wQggOV` 和 `target/fr29-ota-finish-deadline.LH6MRT`。

**FreeRTOS v2 实机复测（2026-11-30）。** 同一台 Mac 通过 BLE 连续完成 A→B→A。两份载荷均为 82,152 B。各轮在收到 4,500 B 的成功应答后主动断连，重连并重新发现 OTA 特征值，从 4,096 B 续传。两次 `FINISH` 分别在约 1.11 和 1.14 秒后收到成功响应。J-Link 回读目标镜像完整，启动记录确认槽依次切换到 B、A。每次新槽启动后，Mac 均通过两轮重连、20 B 写入和 Notify 原样回显。两个方向在 `FINISH` 后的 BLE 任务栈余量均为 1,656 B。

同一轮再向槽 B 传入 5,120 B 故障镜像，同样经过断连续传和 `FINISH`。J-Link 在槽 B 观测到启动入口标记。镜像故意不确认，看门狗复位后设备回到已确认的槽 A，Mac 再次通过重连和 20 B Notify。三次升级的 FlashEnv 和配置 A/B 回读均与测试前一致。

测完恢复 SDK v0.3.6。独立回读的 1 MiB Flash 与测试前备份逐字节一致，SHA-256 为 `072524958e690a560a70e50ef64ac6d3992aaa8c908ff240d7042cc0d577b5ed`，写保护回读为 `SR1=0x7C`、`SR2=0x02`。

#### T3 pinned BA

适用于 FR8029D DEV0.2、1 MiB NOR、预置摘要主从 B → 仅 GATT 应用 A。测试端使用[自动验收](../../../.agents/skills/embedded-bench-workflow/SKILL.md)与[离线复核](../../../.agents/skills/embedded-log-analysis/SKILL.md)。从仓库根先执行以下命令。变量指向独立的私有目录，历史记录只作数据输入。

```sh
python3 -B devices/scripts/bench_workflow.py "$ARCHIVE"
swift -D BLE_OTA_TESTS -D BLE_OTA_FAULTS devices/scripts/ble_ota.swift
swiftc -D BLE_OTA_FAULTS devices/scripts/ble_ota.swift -o "$LAB/client"
```

在本固件目录用锁定的 ARM release 构建监督器和 A 槽 GATT 镜像。台架按原向量和加载内容生成 221,184 B 测试载荷，保留原 ELF 和完整载荷的测试 ELF。B 通过 `FR29_OTA_AB_ELF` 固定后者，使用分配给测试板的 `FR29_OTA_DEVICE_ID`。两端 FreeRTOS 都增选 `ble-gatt-freertos`。预置摘要主从版沿用 1M 策略，239 B 表示 DATA 净载荷。

```sh
cargo build --locked --offline --release --target thumbv8m.main-none-eabi --bin fr8029d-boot --features boot-supervisor
sh build-radio.sh --offline --features boot-slot-a,ble-gatt-dle
# SLOT_A_ELF is the saved A image, before the B build replaces the same binary.
export FR29_OTA_AB_ELF="$LAB/a.full.elf"
python3 -B tools/pack_boot_v2.py bench-full-a "$SLOT_A_ELF" "$FR29_OTA_AB_ELF"
python3 -B tools/pack_boot_v2.py ota-payload a "$FR29_OTA_AB_ELF" > "$LAB/a.bin"
sh build-radio.sh --role dual --offline --features boot-slot-b,ble-gatt-dle,ota-write-trace
```

台架适配器由本机维护，使用 [OpenOCD 配置](tools/fr8029d_openocd.cfg)及已核对的备份、安装和恢复工具。接口为 `ADAPTER bare|freertos OP`，当前目录为新建的 0700 私有运行目录。按下表交付[离线复核器](../../scripts/bench_stage2.py)所需文件。执行前核实板号、工具摘要、已授权操作和独占状态。严禁把历史归档中的脚本直接作为适配器运行。

| OP | 操作和记录 |
| --- | --- |
| prepare | 只读备份为 before.bin，before.log 留下两次空闲 NOR 状态和 VTOR。运行时子目录保存 profile.json、a/b 的 bin 和 ELF、candidate.bin。用 [v2 打包器](tools/pack_boot_v2.py)核对分区、启动向量、原 B 描述符及摘要，预先验证同一备份的恢复扇区。 |
| install | 再对照设备全片并校验板端保护，写入临时镜像，记录 install.log。后续记录位于运行时子目录。 |
| oversized、wrongSlot、early、flip、partial、stale | 每项先复位并确认 B 启动，写入主从请求，从 1 切到 3。Mac 用 `--pinned-ba OP` 带响应写入。依次注入超限 1 B、向量指向 B、4,500 B 提前结束、偏移 4,100 翻转一位、应答 4,500 B 后断开，以及刚复位时请求从 4,096 B 续传。 |
| full | 在 stale 同一启动周期重新 BEGIN，从零上传，断连重连，从 65,536 B 续传。客户端丢弃首次 FINISH 成功回调，重连仅重发 FINISH，核对第 2 代待试启动。 |
| confirm、reboot | 两次独立软件复位，核对第 4 代确认 A、VTOR 及回读内容。 |
| restore | 即使安装或验收失败也恢复同一备份，记录 restore1.log。复位后重新采集 restore1-final.bin 和对应日志，核对全片与两字节保护。 |

各次 OP 以操作名为文件名前缀。保存 `-mac.log`（含 CLIENT_EXIT）、`-pre.log`、`-post.log`、物理回读 `.bin` 和 `.log`，切换记录命名为 `switch-OP.log`。确认及独立复位还需 `-entry.log`，记录 SYSRESETREQ、VTOR、CFSR 和 HFSR。以 `FR29_OTA_ADMISSION` 的 12 个 u32 计数核对请求，前四项对应槽擦除、槽编程、启动日志擦除、启动日志编程，第 12 项为命令拒绝。仅测试构建启用，签名版另用 `ota-admission-trace`。

在仓库根用 `python3 -B devices/scripts/bench_workflow.py "$ARCHIVE" live "$ADAPTER" "$WORK" "$RUNTIME" --allow-temporary-flash` 发起**已授权**的单轮验收。每轮选择 bare 或 freertos，输出重定向到 WORK 外。加 `--suite reset` 时，从干净的 SDK 基线重新安装，跳过四项坏包，仍从 partial 执行到 reboot 和恢复。任何安装或用例失败均先恢复并校验。进程被强退、断电或探针失联时，须独立核对板端恢复结果。

**实测环境与夹具（2026-12-22）。** 私有记录 `t3-stage2-492b937-cISExb8V`，`492b937` 加本轮测试计数、打包器和 Mac 注入工具。Rust 1.100.1、FreeRTOS V11.2.0、上述 ARM release 配置。同一台 Mac 和 J-Link，SWD 记录按操作与 Mac 交叉核对。先只读复核 `3915277` 的签名升级归档，654 份保留文件校验通过，六组各 9 次拒绝、零新增擦写，六组均合法续写至 4,352 B。缺一次 SWD 采样的原尝试单列，采用完整重测。七次恢复均复核。54 次 Mac 通用错误不能用于推断具体 ATT 码。

下表单位为 B。Flash 为原 ELF 的 PT_LOAD 文件载荷，静态 RAM 含 data 到 bss 末的对齐，各应用另留 256 B 诊断区。栈为链接预留，本轮未测运行水位。A 在原应用后补确定性测试数据至 216 KiB，摘要按线上传输内容计算。B 摘要为安装的应用载荷。

| 运行时与槽 | Flash | 静态 RAM | MSP / BLE / idle | 载荷 SHA-256 |
| --- | ---: | ---: | --- | --- |
| 裸机 B | 125260 | 2564 | 30464 / — / — | `4aca063e3f039eaa4f31d866a837ffbf984492fa9188c4c35a7db26f4e3588bd` |
| 裸机 A | 77688 | 2560 | 22272 / — / — | `f1f51d49f7cb65c089f69a4f2a49a6cbe3c98b2cdbba61095bfe0f351c947eb4` |
| FreeRTOS B | 128332 | 2908 | 1792 / 29696 / 1024 | `d3873a875c002cdd88560396c27274e9110378b4f27397d97cd16cd7900b4c06` |
| FreeRTOS A | 80928 | 2904 | 1792 / 16384 / 1024 | `ab98285f3311f205fefdbc77e312bb250ef4b89b0bbff5a2ba800c418dbd8004` |

**分轮证据。** 裸机 run1 验完四项坏包和 partial 后，旧复核器把未擦区域与初始镜像比较，误报失败。已改为同轮前一快照，补回归后离线通过。run2 在复位后约 1.1 s 读到监督器向量 `0x20003200`，不计作启动确认。两次均中止后恢复 SDK。run2b 重跑 partial 至 reboot，复位后停 SWD 轮询 7 s，再核对应用向量与故障寄存器。三轮裸机的初始安装全片 SHA-256 同为 `e3373b18a106b5c2b9c6a2ea86f85d02aaa1dd02265863d018e88299022abe3f`。

**两版 B→A。** FreeRTOS run3 安装全片 SHA-256 为 `637692afec4fc33f52d312f12ab589ccb9f3cd2c64b341472be2564760f6819f`。两版均在维护阶段执行以下用例。

- 超限 1 B 在 BEGIN 被拒，错槽向量在首个 256 B 页被拒。两次槽及启动记录擦写计数都为零，整片未变。提前 FINISH 前已应答 4,500 B，槽擦除 2 次、页编程 17 次。单比特错误包写满槽后，实读只有偏移 4,100 的最低位与原载荷不同。两次 FINISH 均被拒，启动记录不变，下一次复位仍进 B。
- 应答 4,500 B 后复位。旧 RESUME(4096) 被拒，计数无新增擦写，整片同复位前。重新 BEGIN，从零发至 65,725 B 主动断连，从 65,536 B 恢复，每次 DATA 最多 239 B。每版共写 927 个 DATA。客户端忽略首次成功回调，重连后只重发 FINISH。此处模拟应用丢失回调，不推断空口丢包。
- 数据上传含一次断连重连，裸机 144.752 s、FreeRTOS 144.619 s。另计从首次 FINISH 到重试成功的 21.225 s、23.998 s。各为一个样本。两版满槽阶段计数均为槽擦除 54 次、槽编程 864 次、启动记录擦除 1 次、编程 2 次。
- 两版都只新增第 2 代待试 A。首次启动后为第 4 代确认 A，独立 SYSRESETREQ 后仍是第 4 代，VTOR 均为 `0x10006000`，CFSR/HFSR 均为零。确认和复位后两份 1 MiB 逐字节相同。FlashEnv、配置 A/B 和旧 B 槽不变。本轮没有冷启动或射频 PHY 快照。十次预期拒绝均收到 Mac 通用错误，判据为板端计数、操作序列与实际回读。

**恢复与复核。** 包括两次提前中止，共四次恢复 SDK v0.3.6。每轮重新复位后均独立回读 1,048,576 B，与同轮备份逐字节一致，SHA-256 为 `072524958e690a560a70e50ef64ac6d3992aaa8c908ff240d7042cc0d577b5ed`。恢复前基线和最终读数均为 SR1/SR2 = `0x7C/0x02`，掩码 `0xFF/0xFF`。保留 274 份文件，归档后重新校验并复跑，结论一致。以下命令只读，RUN 指向本轮归档根，ARCHIVE 指向历史六组归档。

```sh
python3 -B devices/scripts/bench_logs.py "$ARCHIVE"
python3 -B devices/scripts/bench_stage2.py "$RUN/run2b" bare --suite reset --negatives-from "$RUN/run1" --archived
python3 -B devices/scripts/bench_stage2.py "$RUN/run3" freertos --archived
```

#### T3 pinned AB

沿用[预置摘要台架](#t3-pinned-ba)的主机工具和隔离规则，方向固定为主从 A → 可自行确认的 GATT B。仅执行下载中复位链路。使用 FR8029D DEV0.2、Mac 和 J-Link，数据包最长 239 B。不能使用刻意不确认的旧 5,120 B 镜像。

从本固件目录构建。裸机令 EXTRA 为空，FreeRTOS 令 EXTRA 为 `,ble-gatt-freertos`。各用独立 LAB，设置本机的 FR29_OTA_DEVICE_ID。先保留链接的 B 应用 ELF，再构造满槽载荷并将其摘要固定到 A。

```sh
cargo build --locked --offline --release --target thumbv8m.main-none-eabi --bin fr8029d-boot --features boot-supervisor
sh build-radio.sh --offline --features "boot-slot-b,ble-gatt-dle$EXTRA"
cp "${CARGO_TARGET_DIR:-target}/thumbv8m.main-none-eabi/release/fr8029d-ble-adv" "$LAB/b.elf"
python3 -B tools/pack_boot_v2.py bench-full-b "$LAB/b.elf" "$LAB/b.full.elf"
python3 -B tools/pack_boot_v2.py ota-payload b "$LAB/b.full.elf" > "$LAB/b.bin"
FR29_OTA_AB_ELF="$LAB/b.full.elf" sh build-radio.sh --role dual --offline --features "boot-slot-a,ble-gatt-dle,ota-write-trace$EXTRA"
```

在仓库根给验收入口的 live 命令追加 `--suite reset-ab`。适配器按顺序执行 prepare、install、partial、stale、full、confirm、reboot、restore。初始覆盖镜像只安装一次，包含第 1 代确认 A，保留原 B 区域。Mac 故障客户端只允许 `--pinned-ab partial|stale|full`，并检查复位向量指向 B。下载中复位后须重新进入 A，拒绝旧偏移后同次启动重新 BEGIN。验收器拒绝缺步骤、换方向和插入第二次安装的记录。离线用 `python3 -B devices/scripts/bench_stage2.py "$WORK" "$RUNTIME" --suite reset-ab`，归档后追加 `--archived`。

**2026-12-22 实测。** `t3-reset-ab-c332b47-Hg92EhDg`。源提交 `c332b47` 加本轮验收工具，Rust 1.100.1，FreeRTOS V11.2.0。两版使用同一台 Mac 和 J-Link，各从 SDK 开始，只执行一次安装。第 1 代确认 A，应用从主机扫描切到 OTA 维护。重传、确认、第二次复位都在该轮完成。

| 运行时 | 从零上传含断连续传（秒） | FINISH 含重试（秒） | 初始安装全片 SHA-256 |
|---|---:|---:|---|
| 裸机 | 144.708 | 18.600 | `33626c19a38766e41c602e70d14948a4dca0ed384d9dee2d53cff35164e801e8` |
| FreeRTOS | 144.676 | 24.075 | `24e00ed4e8f9ac437d51efc8aa99c30780492daded547bd1a39092e32d70e42c` |

- 应答 4,500 B 时，B 已擦 2 个扇区、编程 17 页（4,352 B）。系统复位后仍在 A。两次旧 `RESUME(4096)` 在 Mac 都返回通用错误（CBInternalErrorDomain 13）。各轮板端拒绝计数增加 1，擦写计数无新增，`partial.bin` 和 `stale.bin` 整片相同。未据此推断 ATT 错误码。
- 旧请求被拒后不复位，重新 BEGIN 从 0 传。65,725 B 时主动断开，从 65,536 B 续传至 221,184 B。每版共 927 个 DATA，单包最多 239 B。沿用 1M 策略，未另抓 PHY。各计时只有一个样本。
- 客户端忽略第一次 FINISH 成功回调，重连后只重发 FINISH。满槽阶段每版 B 擦 54 次、编程 864 次，启动记录擦 1 次、编程 2 次，仅发布第 2 代待试 B。B 回读与载荷一致。
- 首次启动确认 B 至第 4 代，再独立发 SYSRESETREQ，仍为第 4 代确认 B。两次 VTOR 均为 `0x10042000`，CFSR/HFSR 为零，`confirm.bin` 与 `reboot.bin` 整片相同。旧 A、FlashEnv、配置 A/B 均未变。未测物理断电。

下表取原始链接 ELF，栈列为 MSP / BLE / Idle 预留，另有 256 B 诊断区。本轮未测运行栈水位。B 的 SHA-256 按补齐到 216 KiB 后的实际上传载荷计算。

| 应用 | Flash（B） | 静态 RAM（B） | 栈预留（B） | 载荷 SHA-256 |
|---|---:|---:|---|---|
| 裸机 A | 125260 | 2564 | 30464 | `0e57ba1b90cbb907de3ecda1d69249065d141ae02915d1566424126f689e3d55` |
| 裸机 B | 77680 | 2560 | 22272 | `a8ef38bf7228dee9149f7415cf490910917070b5cb58b5175de9554bb6556d61` |
| FreeRTOS A | 128332 | 2908 | 1792 / 29696 / 1024 | `1116eeebf863f20cd5e4ce5d100110181006fa7900ba919df2d7cc1e15789fd3` |
| FreeRTOS B | 80928 | 2904 | 1792 / 16384 / 1024 | `996b7078d0e97343b4be2235cd7f1f0dc9fa918ca2ae7e7091bed2dec1aaf2c3` |

**恢复。** 两版分别恢复 SDK v0.3.6。重新复位后核对 SR1/SR2 为 `0x7C/0x02`，掩码 `0xFF/0xFF`。各轮新读的 1,048,576 B 与试前备份逐字节一致，SHA-256 均为 `072524958e690a560a70e50ef64ac6d3992aaa8c908ff240d7042cc0d577b5ed`。归档复核时 WORK 分别指向 `run-bare` 和 `run-freertos`，对应 RUNTIME 为 `bare` 和 `freertos`。

#### OTA v2 满槽上传与 FINISH 重试实测（2026-11-30 至 12-01）

同一台 Mac 将同一份 221,184 B（216 KiB）镜像上传至备用槽 B。测试固件来自 MR #2 的 `ef48b40`，覆盖裸机与 FreeRTOS 的短包、长包 Flash 构建。四组都扫到正确板号并连接。两种运行时的长包组各用一个错误板号试连，工具跳过设备，`BEGIN` 和数据写入次数均为零。四组均在应答进度到达约 66,000 B 后主动断连，再连接原板并从 65,536 B 续传。上传结束时，板端四组均回读到双向 LE 2M，两个长包组的链路层接收长度均协商并实测达到 251 B。

首次 `FINISH` 成功回调被 Mac 测试工具主动丢弃。四组均在重连后重发 `FINISH` 并确认成功。J-Link 回读确认 B 槽镜像与上传文件逐字节相同，启动记录从第 1 代推进到第 2 代，槽 A 仍为已确认槽，槽 B 为待试启动槽。FlashEnv 和配置 A/B 均与测试前一致。

| Flash 构建 | 每次 `DATA` 净载荷（B） | 上传（秒） | `FINISH` 与重试（秒） | Flash 载荷（B） | 静态 RAM（B） | 运行 RAM 峰值估算（B） | 实测栈余量（B） |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 裸机短包 | 15 | 2,264.818 | 15.300 | 82,808 | 2,048 | 15,152 | 主栈 9,424 |
| 裸机长包 | 239 | 146.492 | 16.937 | 88,636 | 2,560 | 18,176 | 主栈 6,912 |
| FreeRTOS 短包 | 15 | 2,266.327 | 16.564 | 85,864 | 2,392 | 15,712 | BLE 任务栈 8,640 |
| FreeRTOS 长包 | 239 | 147.211 | 18.436 | 91,660 | 2,904 | 18,728 | BLE 任务栈 6,136 |

上传耗时包含中途重连和续传。运行 RAM 按静态区、256 B 诊断区与各栈实测峰值相加估算。裸机主栈预留 22,272 B，FreeRTOS 的主栈、BLE 任务栈、空闲任务栈分别预留 1,792 B、21,504 B、1,024 B。长包将本轮上传时间缩短到约 1/15，两种运行时各增加 512 B 静态 RAM，FreeRTOS 两组的 BLE 任务栈余量均超过 512 B。

四组结束后均恢复 SDK v0.3.6。各次独立回读的 1 MiB Flash 与测试前备份逐字节一致，SHA-256 为 `072524958e690a560a70e50ef64ac6d3992aaa8c908ff240d7042cc0d577b5ed`。写保护均回读为 `SR1=0x7C`、`SR2=0x02`。Mac 日志、J-Link 回读、镜像和栈水位文件保存在本地工作树的 `target/fr29-mr2-board.KvH62h/`。

#### OTA 续传与 A/B 回退实测（2026-11-28）

同一台 Mac 在裸机和 FreeRTOS 两版 OTA v1 上各主动断连一次。已收到成功响应的 4,500 B 向下取整到 4,096 B 并从该偏移续传，`FINISH` 成功。J-Link 物理回读的暂存区和 ROM 安装后的应用载荷均与 5,120 B 测试镜像逐字节一致。

布局 v2 的裸机槽 A 和 FreeRTOS 槽 B 均写入了第 4 代确认记录，Mac 各完成两轮重连和 20 B Notify 回显。诊断镜像在首次确认返回时记录栈水位，裸机主栈剩 9,080 B，FreeRTOS 主栈剩 1,640 B、BLE 任务栈剩 3,176 B。

初测看门狗启用后实时计数仍为零。改用 PMU 系统时钟后计数开始推进，修正后的启动管理器在两版故意停在确认前时均触发硬件复位并回到上一槽。随后在写确认记录的 4 KiB 扇区擦除和 88 B 页编程中分别记录到 `WIP=1` 并触发系统复位，两版均回到上一槽且只留下已尝试记录。

恢复前回读的 FlashEnv 和配置 A/B 与备份一致。恢复 SDK v0.3.6 并复位后，回读 `SR1=0x7C`、`SR2=0x02`，1 MiB 全片与备份逐字节一致，SHA-256 为 `072524958e690a560a70e50ef64ac6d3992aaa8c908ff240d7042cc0d577b5ed`。

#### NOR 忙时真实断电验收

状态为待实测。按 RST 键和探针触发的系统复位均保持板卡供电，NOR 正在执行的擦写可能继续完成。供电预检关闭串口所在的 USB 端口后，J-Link 仍读到板端 3.325 V。预检后 SDK v0.3.6 的 1 MiB 回读与备份一致，写保护为 `SR1=0x7C`、`SR2=0x02`。

- [ ] 裸机 · 启动确认记录的 4 KiB 扇区擦除期间断电
- [ ] 裸机 · 启动确认记录的 88 B 页编程期间断电
- [ ] 裸机 · 独立的 8 B 提交标记编程期间断电
- [ ] 裸机 · 提交标记和正文回读校验成功后断电
- [ ] FreeRTOS · 启动确认记录的 4 KiB 扇区擦除期间断电
- [ ] FreeRTOS · 启动确认记录的 88 B 页编程期间断电
- [ ] FreeRTOS · 独立的 8 B 提交标记编程期间断电
- [ ] FreeRTOS · 提交标记和正文回读校验成功后断电

按[框架矩阵 L4-07](../../../docs/plans/2026-12-16-moteframe-test-matrix.md#l4-07)同步记录目标操作、WIP 和 NOR 供电轨。前三个阶段命中 `WIP=1`，第四阶段确认 `WIP=0` 且回读成功。擦除、正文中断应启动旧槽。标记中断按最新有效记录选槽，提交成功后应启动新槽。逐轮核对实际运行槽、镜像摘要、FlashEnv 和配置 A/B。共 8 个点，结束后恢复 SDK v0.3.6 和写保护，独立回读并比较 1 MiB 全片。

#### OTA 后自动恢复写保护实测（2026-11-27）

同一台 Mac 分别向裸机和 FreeRTOS 维护固件发送对应的新版应用。每轮先回读暂存内容和安装头，再复位触发 ROM 搬运。J-Link 用硬件断点停在新应用第一条指令读取 SR1/SR2，释放断点后再次读取。两次采样之间由新应用自行恢复写保护，随后核对应用区与上传载荷逐字节一致。

| 升级目标 | 载荷 | 新应用第一条指令处 SR1 / SR2 | 新应用启动后 SR1 / SR2 |
|---|---:|---|---|
| 裸机 | 65,824 B | `0x00 / 0x02` | `0x7C / 0x02` |
| FreeRTOS | 68,856 B | `0x00 / 0x02` | `0x7C / 0x02` |

发布安装标记后和新应用启动后，两轮均全量回读 FlashEnv、配置 A 和配置 B，与测试前备份逐字节一致。FlashEnv 原有数据，两个配置槽起初均为空白。Mac 对两款新应用各完成两轮连接、20 字节写入和 Notify 原样回显。

每轮结束后均恢复 SDK v0.3.6，再回读完整 1,048,576 字节，与测试前备份逐字节一致。最终 `SR1=0x7C`、`SR2=0x02`，全片 SHA-256 为 `072524958e690a560a70e50ef64ac6d3992aaa8c908ff240d7042cc0d577b5ed`。

本轮全程保持供电。维护服务本身没有实现客户端身份认证，部署时应限制进入维护模式的条件。

#### OTA 搬运断电实测（2026-11-27）

使用同一块 FR8029D DEV0.2、Mac 和 J-Link，验证两种运行方式各一个搬运中断点。Mac 经 BLE 上传对应应用，J-Link 核对暂存数据和安装头后复位进入 Boot ROM。只有目标 Flash 内容和持久化完成标记都符合预期，才断开板端供电。

| 升级目标 | 载荷 | 断电前的实测状态 |
|---|---:|---|
| 裸机 | 65,824 B | 9 块中第 1 个 8 KiB 块已写完并保存完成标记，第 2 块仍为旧内容。断电轮次逐字节复现同一次 Mac 上传后的状态，沿用已核对的原暂存包。 |
| FreeRTOS | 68,856 B | 第 1 块已写完并保存完成标记。第 2 块擦除后只写完首个 256 B 页，余下 7,936 B 为擦除态，完成标记仍为 `0xFFFFFFFF`，第 3 块保持旧内容。 |

两轮都拔除板端 SWD、串口和供电，确认 D4 完全熄灭至少 10 秒。只接回电源后，Boot ROM 无需重传升级包即完成安装。Mac 对每个新应用各完成两轮连接、20 B 带响应写入和 Notify 原样回显。接回 SWD 后，全片分别与同一软件版本的持续供电对照逐字节一致。FlashEnv 原有数据保持一致，配置 A/B 在这两轮起始均为空白且始终保持空白。

每轮验收后恢复 SDK v0.3.6，1 MiB 全片回读与各轮备份逐字节一致，最终 `SR1=0x7C`、`SR2=0x02`。这两轮均在 NOR 空闲时断电，覆盖块边界和块内的已完成页边界。

### 双槽配置的 QSPI 后端

紧凑 XIP 裸机和 FreeRTOS 均可选 `qspi-config`。板级代码用 `Partition::new` 提交两个连续、对齐的 4 KiB 配置槽起点、应用允许增长的末地址和所有保留区。产品布局必须覆盖升级暂存、搬运和出厂数据。独占 QSPI0 后通过 `QspiSlots::claim` 校验芯片、控制器、保护状态和当前镜像边界，再用 `open_config` 打开双槽，把返回的存储交给 `DeferredConfig`。复测使用的物理地址只属于离线模型。默认启动路径没有产品配置区地址。

采集停止并获得足够的独占时间后才放行保存。基于 SDK v0.3.6 的页编程和扇区擦除流程，命令轮询在 SRAM 执行。控制器长期繁忙时进入调用方提供的 SRAM 故障处理入口。接入产品前需确定供电故障恢复、XIP 不可用期间的异常向量和最坏擦写时间，并用产品镜像验证 BLE 时序。

在仓库根目录运行离线矩阵，环境需有 `thumbv8m.main-none-eabi` Rust 目标、项目使用的 FreeRTOS 内核源码，以及安装了 `unicorn` 和 `pyelftools` 的 Python。

```sh
export FREERTOS_KERNEL_DIR=/path/to/FreeRTOS-Kernel
python3 devices/firmware/fr8029d-bringup/tools/qspi_model/run.py target/fr29-qspi-offline
```

该命令生成八份 ELF 和 `sizes.json`，在寄存器模型中执行分区、延后保存和连续掉电重试。各镜像的 Flash、静态 RAM 和栈写痕见[存储设计的同口径对照](../../../crates/moteframe-storage/storage-config-snapshot.md#fr8029d-qspi-后端离线对照)。

## M3 板载 MIC1 采集

`mic1-acquisition` 启用事件驱动、板载麦克风、采集缓存和 BLE 诊断协议。裸机与 FreeRTOS 使用相同的硬件采样时钟。以 24 MHz 晶振、250 分频、每槽 30 个周期、16 槽中只选第 0 槽入 FIFO 计算，原始速率为 200 样本/秒，每个样本为 12 位。开机默认每 4 个样本保留一个。32 项环形缓冲满后覆盖最旧的样本并计数。

Mac 先订阅现有 `2f8029d1-7ff7-48b0-a64e-d6ebc735b251` 特征值。在带响应写入中发送四字节 `AD op arg_lo arg_hi`，板端通过 20 字节 Notify 返回结果。采样由硬件独立定时；Mac 每次请求一批数据，板端在第 4～7 字节（从 0 计）给出首个样本序号，在第 10 字节起返回最多五个小端 16 位样本。

| op | 操作 |
|---|---|
| 1 | 开始一轮，复位本轮采样计数 |
| 2 | 取出当前缓冲的下一批样本，返回包第 3 字节为个数 |
| 3 | 停止采集，保留缓冲供 Mac 排空 |
| 4 | 把采样抽取因子改为 1～64，参数使用小端序 |
| 5 | 查询原始样本数、抽取后样本数、软件覆盖数、FIFO 满或转换错误观测数、当前抽取因子 |

响应第 2 字节的 bit 0 表示正在采集，bit 1 表示配置已生效且待保存，bit 2 表示参数错误。停止采集后若 BLE 仍连接，配置继续留在 RAM。启用 `mic1-config-layout-v1` 的 XIP 固件在断连、采集停止、重新广播之前，向产品布局的配置 A/B 提交最新值，校验读回成功后清除待保存状态。下次启动在首次广播前读取配置。仅在确认两个配置槽归本产品独占时启用此选项；SRAM 验收探针只保留 RAM 配置。

Mac 验收程序位于 [ble_mic1.swift](../../scripts/ble_mic1.swift)。用 `swiftc` 编译后传入当前广播名。它订阅 Notify、启动采样、依次将抽取因子改为 6、12、8 并核对每次回读，默认连续接收 8 秒，再停止并排空缓冲。验收同时检查软件覆盖数、硬件异常观测数、Mac 收到的序号与总数。XIP 重启后另传 `--saved`，验证读出的抽取因子为 8 且保存已完成。

在本固件目录构建时，使用目标 `thumbv8m.main-none-eabi` 和二进制 `fr8029d-ble-adv`。下列为各镜像的功能组合，FreeRTOS 使用与 M2 相同的内核版本。

| 用途 | 裸机功能组合 | FreeRTOS 附加项 |
|---|---|---|
| SRAM 临时运行与测栈 | `ble-gatt-board,ble-gatt-mac-probe,mic1-acquisition` | `ble-gatt-freertos` |
| 产品布局 XIP 与配置持久化 | `mic1-config-layout-v1` | `ble-gatt-freertos` |

MIC1 采集和 OTA 维护使用独立镜像。`mic1-acquisition` 与 `ble-gatt-ota` 同时启用时，构建会直接报错。

### 与 M2 的资源对照

下表记录首轮长测前的 XIP 应用载荷，静态 RAM 包含 data、bss 和对齐。M2 发布基线使用普通 XIP，M3 的持久化构建使用紧凑 XIP。表中另列相同紧凑设置下关闭 MIC1 的重建结果，便于区分链接配置变化与采集功能的成本。

| XIP 指标（B） | 裸机 | FreeRTOS |
|---|---:|---:|
| M2 普通 XIP Flash | 69,304 | 72,576 |
| 紧凑 XIP 对照 Flash | 65,824 | 68,856 |
| M3 紧凑 XIP Flash，含配置保存 | 70,560 | 73,760 |
| M3 相对普通 M2 的 Flash 增量 | +1,256 | +1,184 |
| M3 相对同配置对照的 Flash 增量 | +4,736 | +4,904 |
| M2 → M3 静态 RAM | 600 → 704 | 944 → 1,056 |
| M2、M3 的 XIP 栈总预留 | 22,272 | 19,200 |

仅对 MIC1 配置增加 2 KiB 链接预算。FreeRTOS XIP 的静态数据区起点前移 256 B，FreeRTOS SRAM 的测试布局下移 1 KiB。短包启动时在固定 Host future 前构造控制器并借用其队列，减少了 BLE 执行栈上的临时副本。

**60 秒并发实测（2026-11-27）。** 同一台 Mac 对两版最终 SRAM 镜像分别开启 Notify，使用 `--seconds 60` 连续以带响应写请求取批。每轮从默认抽取因子 4 切到 8，因此总上报量包含切换前按 4 抽取的少量样本。下表的原始数为软件从硬件 FIFO 取出的次数，Mac 的缺口按上报序号计算。硬件提供 FIFO 满和转换错误状态，不能精确计数未进入 FIFO 的转换。本轮未施加已知声源。

| SRAM 镜像 | 原始数 | 板端生成 / Mac 收到 | 取批次数 | ADC 满或转换错误观测 / 环形覆盖 / 序号缺口 | M2 → M3 实测栈剩余（B） |
|---|---:|---:|---:|---|---:|
| 裸机 `3770d1736d2a` | 12,019 | 1,505 / 1,505 | 654 | 0 / 0 / 0 | 主栈 3,220 → 6,276 |
| FreeRTOS `c959242ba36f` | 12,049 | 1,510 / 1,510 | 491 | 0 / 0 / 0 | BLE 任务栈 908 → 3,964 |

两轮样本的最小、最大原始码均为 2033、2044。J-Link 栈涂色测得裸机主栈触及 9,852 / 16,128 B；FreeRTOS 的 BLE 任务栈触及 9,860 / 13,824 B，中断主栈触及 144 / 512 B，Idle 栈触及 80 / 1,024 B。两轮均保留了 M2 的栈预留，FreeRTOS BLE 任务满足 512 B 余量门槛。水位对应 SRAM 镜像的采集、连接和上报路径，XIP 配置提交使用独立镜像。

**XIP 采集与延后保存。** 裸机在约 8 秒内从 FIFO 取到 1,627 个原始样本，生成并收到 206 / 206 个上报样本。FreeRTOS 短包 XIP 的初版在同一台 Mac 上有连接超时，复位后的三次对照分别在取批或查询状态时断开。单独换回普通内存复制例程也观测到超时。最终镜像保留紧凑实现和自适应 PHY，采用短包 FreeRTOS SRAM 版的两项参数：接收保护窗口从 32 µs 增至 1,024 µs，链路层分片上限从 27 B 降至 15 B。ATT 的 20 B Notify 继续可用。两项参数一起复测，功耗及各参数的独立贡献待量测。

最终 FreeRTOS XIP 镜像 `da0e1138301f` 在一次短验中收齐 59 / 59 个样本。复位并读回配置后，重新开始 60 秒试验，取到 12,037 个原始样本，Mac 收到 1,505 / 1,505 个上报样本（399 次取批）。两版通过的 XIP 试验中，均未观测到 FIFO 满或转换错误、软件覆盖和上报序号缺口。

两版均在采集中把抽取因子改成 8，停止采集但仍连接时，Mac 读到“待保存”。物理断连后配置写入产品分区，系统复位后 Mac 重新连接，读到因子 8 和“已保存”。本次只使用板载 MIC1；外接传感器断线恢复留待接入实物后验证。

两版恢复前的全片读回均显示槽 A 为第 1 代，配置值 8、CRC32 为 `0x42fff455`，提交页标记为 `DONE`；槽 B 为擦除态，两个配置槽以外的字节与各自安装镜像一致。测完分别恢复 SDK v0.3.6。两份最终读回均为 1,048,576 B，与板上测试前备份逐字节一致，SHA-256 为 `072524958e690a560a70e50ef64ac6d3992aaa8c908ff240d7042cc0d577b5ed`，写保护读回为 SR1=`0x7C`、SR2=`0x02`。

### M3 Flash 版长时间采集与重连

Mac 验收工具支持 `--seconds 600`。每次连接先订阅，再在采集中依次写入抽取因子 6、12、8，每次检查当前值和待保存标志。长测后做 10 次断开后的重新连接、订阅、采集与排空。测试前在复位入口给栈涂色，最后一次断开保存后读取水位，再复位并通过 `--saved` 检查启动后采样计数为零、抽取因子为 8、待保存标志已清除。

2026-11-27 首轮长测中，裸机连续 600 秒收到 15,007 / 15,007 个样本，缓冲覆盖、FIFO 异常观测和序号缺口均为零，随后 10 / 10 轮完整通过。FreeRTOS 首轮长测在 163 次取批、收到 628 个样本后出现连接超时，后续重连 9 / 10 轮完整通过，第 8 轮在查询最终状态时掉线。两版均读回槽 A 第 1 代，值为 8，CRC32 为 `0x42fff455`，槽 B 为空。裸机主栈触及 9,852 / 22,272 B，FreeRTOS BLE 任务栈触及 9,896 / 16,384 B，剩余 6,488 B。

首轮失败后调整了 MIC1 短包 XIP 的连接事件调度。板端在提交射频时隙前重新读取基带时钟，将检查与提交放在同一临界区。如果距离开始只剩一个粗时钟刻度或已经逾期，软件推进一次跳频和事件计数，等待下个事件。主机回归覆盖只余一拍、刚好到期和逾期一拍，均跳过当前时隙，后续有效时隙可正常提交。首轮掉线缺少空口记录，无法逐包归因。

| 修正后的 XIP 镜像 | Flash 载荷 | 相对 M2 | 静态 RAM | 栈总预留 |
|---|---:|---:|---:|---:|
| 裸机 `fcf935876bff` | 70,688 B | +1,384 B | 704 B | 22,272 B |
| FreeRTOS `57f6646da03d` | 73,888 B | +1,312 B | 1,056 B | 19,200 B |

同一台 Mac 上，修正后的 FreeRTOS Flash 版连续采集 600.66 秒，读出 120,043 个原始样本，3,975 次取批收齐 15,010 / 15,010 个上报样本。随后 10 次重连、重新订阅和采集均通过。全程软件覆盖、FIFO 异常观测、序号缺口与意外断连均为零。断连后栈涂色显示 BLE 任务剩余 6,488 B（预留 16,384 B），中断主栈剩余 1,648 B，Idle 栈剩余 944 B。

裸机 Flash 版连续采集 600.40 秒，读出 120,025 个原始样本，6,142 次取批，随后完成 10 轮重连和重新订阅。主栈剩余 12,420 B（预留 22,272 B）。下表逐轮列出板端生成数与 Mac 收到数。两版每轮的序号缺口、环形缓冲覆盖、FIFO 异常观测和意外断连均为零。

| 测试轮次 | 裸机，板端 / Mac | FreeRTOS，板端 / Mac |
|---|---:|---:|
| 连续 600 秒 | 15006 / 15006 | 15010 / 15010 |
| 1 | 55 / 55 | 58 / 58 |
| 2 | 53 / 53 | 58 / 58 |
| 3 | 53 / 53 | 55 / 55 |
| 4 | 53 / 53 | 54 / 54 |
| 5 | 54 / 54 | 57 / 57 |
| 6 | 54 / 54 | 57 / 57 |
| 7 | 53 / 53 | 58 / 58 |
| 8 | 53 / 53 | 57 / 57 |
| 9 | 53 / 53 | 57 / 57 |
| 10 | 54 / 54 | 57 / 57 |

两版在每轮采集中写入的 6、12、8 均立即生效，停止采集、保持连接时仍为待保存。断连后复位读出 8，采样计数为零，待保存标志已清除。两次物理读回均为槽 A 第 1 代、值 8、CRC32 `0x42fff455`，槽 B 保持擦除态，槽外内容与各自安装的镜像一致。每版试验后分别恢复 SDK v0.3.6，1,048,576 B 全片与各自备份逐字节一致，SHA-256 为 `072524958e690a560a70e50ef64ac6d3992aaa8c908ff240d7042cc0d577b5ed`，写保护回读 SR1=`0x7C`、SR2=`0x02`。

### M3.1 MIC1 分层和 FreeRTOS 桥接

FR8029D 芯片 crate 负责 SARADC、时钟、模拟前端和 FIFO。EVB crate 提供 MIC1 输入和偏置配置。固件组装采集会话，负责采样抽取、缓存、Notify 和配置保存。GATT 运行流程通过前台应用接口调用采集会话。[芯片驱动](../../chips/freqchip/fr802x/common/src/saradc.rs) · [板级配置](../../boards/fr8029d-evb/src/lib.rs) · [采集会话](src/mic_session.rs)

FreeRTOS 共用桥接接收调用方提供的任务名称、优先级、栈和静态控制块，并提供中断通知和任务等待。固件负责移植端口、时钟和中断配置，继续管理 BLE、Idle 和中断主栈的预留、链接位置与启动故障诊断。[共用桥接](../../runtimes/freertos/moteframe_freertos.h) · [FR8029D 接入](freertos/fr29_freertos.c)

| MIC1 构建 | M3 → M3.1 镜像载荷（B） | 静态 RAM（B） | 栈总预留（B） |
|---|---:|---:|---:|
| 裸机 SRAM | 66,556 → 66,860 | 280 | 16,128 |
| FreeRTOS SRAM | 69,724 → 70,028 | 632 | 15,360 |
| 裸机 Flash | 70,688 → 71,064 | 704 | 22,272 |
| FreeRTOS Flash | 73,888 → 74,264 | 1,056 | 19,200 |

静态 RAM 和栈总预留与 M3 一致。引入共用 FreeRTOS 桥接前后，四个镜像的载荷大小、静态 RAM 和栈预留一致。标准、长包和两种 OTA 构建均通过现有链接预算。

同一台 Mac 对两种 SRAM 镜像各完成两轮连接、带响应写入和 20 B 原样 Notify，再采集至少 60 秒。两版均生成并收齐 1,507 个上报样本，序号缺口、软件覆盖和 FIFO 异常观测均为零。J-Link 从同轮测试读取水位，原厂 Flash 前缀在每轮复位后回读一致。

| SRAM 栈水位 | M3 剩余（B） | M3.1 剩余（B） |
|---|---:|---:|
| 裸机主栈 | 6,276 | 6,236 |
| FreeRTOS BLE 任务栈 | 3,964 | 3,924 |
| FreeRTOS 中断主栈 | 368 | 368 |
| FreeRTOS Idle 栈 | 944 | 944 |

#### MIC1 分层后的 Flash 复测

J-Link 保持开发板供电，经 Boot ROM 复位启动两种 XIP 镜像。同一台 Mac 各做两轮重连和 20 B 写入、Notify 回显，再采集 60 秒。裸机生成并收齐 1,509 个样本，FreeRTOS 生成并收齐 1,510 个，序号缺口、缓存覆盖和 FIFO 异常观测均为零。裸机主栈剩余 12,380 B。FreeRTOS BLE 任务栈剩余 6,448 B，中断主栈和 Idle 栈分别剩余 1,648 B 和 944 B。

首次 FreeRTOS 测试在 Mac 报告断开后很快复位，读回默认值 4，A/B 均为空。复测先等待板端断连并回读两槽，再复位。两版在连接期间依次将抽取因子设为 6、12、8，均即时生效、待保存。断连后槽 A 保存第 1 代和值 8，槽 B 为空，槽外内容与安装镜像一致。复位后 Mac 读回 8，待保存标志已清除。

测试后恢复 SDK v0.3.6。两轮各自的 1,048,576 B 全片读回与备份逐字节一致，写保护读回 `SR1=0x7C`、`SR2=0x02`。

#### QSPI 驱动和产品分区

芯片 crate 校验 QSPI0、P25Q80 和写保护，提供物理读写。擦写期间使用原有 SRAM 汇编路径。固件通过 `QspiSlots` 核对链接末地址和配置槽边界，经 OTA 接口核对暂存和安装标记范围。[QSPI 芯片驱动](../../chips/freqchip/fr802x/common/src/qspi/hardware.rs) · [分区接入](src/qspi_slots.rs)

四种 MIC1 镜像均按原预算构建。与 MIC1 分层版相比，裸机和 FreeRTOS Flash 载荷分别为 71,320 B 和 74,520 B，各增加 256 B。两版的静态 RAM、栈预留和 SRAM 镜像保持一致。长包和 OTA 构建均通过。

寄存器模型和模拟 NOR 的八种组合通过回归，覆盖分区越界、延后保存、跨页连续中断后的再次提交和写保护。寄存器模型中的 300 B 配置保存栈写痕为 912 B，使用自带缓冲的用例为 1,264 B。

拆分后的两版均在实板上完成两次配置提交。首次断连后槽 A 为第 1 代、值 8，槽 B 为空。第二次断连后槽 B 为第 2 代、值 9，槽 A 逐字节保持一致。槽外回读与写入的试验镜像一致，含 FlashEnv、OTA 暂存区及安装头。两版经 Boot ROM 复位后，Mac 均读回 9 且无待保存标志，并通过 20 B 写入、Notify 回显和重连。裸机主栈余量为 12,380 B，FreeRTOS BLE 任务栈余量为 6,448 B。

裸机首次短采集生成 230 个样本，Mac 收到 224 个，序号缺口和环形覆盖均为 6。故障轮恢复前的回读确认 A 槽第 1 代已提交。用同一 ELF 增加 Mac 请求时间记录后重测，两次分别收齐 208 和 181 个样本，环形覆盖和序号缺口均为零。两轮取批响应的最大间隔分别为 211 ms 和 571 ms。首次覆盖发生时的请求间隔待后续捕获。

每轮试验均恢复 SDK v0.3.6，1,048,576 B 全片与试验前备份逐字节一致，写保护读回 `SR1=0x7C`、`SR2=0x02`。板上复位期间保持供电。真实断电再次启动和擦写中掉电后恢复仍待单独板测。

#### M3.1 收尾与射频拆分复测

使用同一台 Mac 和 FR8029D EVB。先验收拆分前两种最新 MIC1 Flash 镜像，再迁移校准、基带初始化、交换 RAM、PHY 控制字和时隙操作。固件继续负责广播与连接事件调度，裸机与 FreeRTOS 共用芯片后端。两版 XIP 的校准读取例程均链接到 SRAM，反汇编确认 QSPI 命令执行期间的轮询留在该例程内。[芯片射频驱动](../../chips/freqchip/fr802x/common/src/radio/hardware.rs) · [固件射频适配](src/gatt_board_radio.rs)

| MIC1 构建 | 拆分前 → 拆分后载荷（B） | 静态 RAM（B） | 栈预留总计（B） |
|---|---:|---:|---:|
| 裸机 SRAM | 66,764 → 66,828 | 280 | 16,128 |
| FreeRTOS SRAM | 69,932 → 69,996 | 632 | 15,360 |
| 裸机 Flash | 71,160 → 71,168 | 704 | 22,272 |
| FreeRTOS Flash | 74,360 → 74,368 | 1,056 | 19,200 |

裸机 Flash 预算为 71,680 B，实测镜像余 512 B。FreeRTOS Flash 预算为 75,776 B，实测镜像余 1,408 B。静态 RAM 和栈预留前后一致。标准短包、可选 251 B 长包和两种 OTA 维护镜像沿用现有链接预算。

**PHY 实机结果。** 拆分后用 SRAM 探针验证四个组合。每组完成首次连接和重连，各用带响应写入发送不同的 20 B，Mac 均收到原样 Notify，J-Link 读到不同会话的链路层确认。确认时的 PHY 寄存器值，固定 1M 两版均为 0，允许 2M 的两版均为 5（双向 2M）。

| SRAM 试验 | 首次连接、重连及回显 | 主栈余量（B） | BLE 任务栈余量（B） | Idle 余量（B） |
|---|---:|---:|---:|---:|
| 裸机，固定 1M | 2 / 2 | 6,236 | — | — |
| 裸机，协商 2M | 2 / 2 | 6,236 | — | — |
| FreeRTOS，固定 1M | 2 / 2 | 368 | 3,924 | 944 |
| FreeRTOS，协商 2M | 2 / 2 | 368 | 3,888 | 944 |

两组 FreeRTOS 试验中 BLE 任务栈的最低余量为 3,888 B，通过 512 B 门槛。主机回归覆盖连接中按约定事件降速；本轮 Mac 板测覆盖固定 1M 和协商 2M。SRAM 试验结束后均复位回原固件，Flash 前缀回读一致。

**Flash 结果。** 每个镜像先做两轮 BLE 连接与 20 B 写入、原样 Notify，再在同一台 Mac 连续采集约 60 秒。采集中依次写入抽取因子 6、12、8，保持连接时均即时生效且显示待保存。等待板端确认断连后，槽 A 为第 1 代、值为 8，槽 B 保持擦除态，槽外与试验镜像逐字节一致。Boot ROM 复位后，Mac 读回 8，待保存标志已清除。

| Flash 试验 | ELF SHA-256 前缀 | 板端生成 / Mac 收到 | 主栈余量（B） | BLE 任务栈余量（B） |
|---|---|---:|---:|---:|
| 裸机，拆分前 | `09760ef957a5` | 1,508 / 1,508 | 12,380 | — |
| FreeRTOS，拆分前 | `965d27228d9a` | 1,507 / 1,507 | 1,648 | 6,448 |
| 裸机，拆分后 | `1edaf68b8256` | 1,507 / 1,507 | 12,380 | — |
| FreeRTOS，拆分后 | `471770879285` | 1,510 / 1,510 | 1,648 | 6,448 |

各轮序号缺口、软件覆盖和 FIFO 异常观测均为零。每轮结束后恢复 SDK v0.3.6，1,048,576 B 全片与各轮试验前备份逐字节一致，SHA-256 为 `072524958e690a560a70e50ef64ac6d3992aaa8c908ff240d7042cc0d577b5ed`，写保护回读为 SR1=`0x7C`、SR2=`0x02`。本轮复位期间开发板维持供电。真实断电冷启动和擦写中断电仍待独立验证。

#### 系列驱动与型号边界补齐

TIMER0 的时钟选择、单次启动、停机和确认中断，以及 PMU 字节事务，迁入 `fr802x-common`。基带细时钟、完成标志和射频记录编码位于 `fr8029d-chip`。固件的中断优先级、最早期限和连接调度由原运行时处理。[系列驱动](../../chips/freqchip/fr802x/common/src/lib.rs) · [FR8029D 描述符](../../chips/freqchip/fr802x/common/src/radio/records.rs)

与 `f152816` 的同功能 MIC1 构建相比，裸机和 FreeRTOS 的 Flash 载荷均增加 8 B，分别为 71,176 B 和 74,376 B。对应静态 RAM 仍为 704 B 和 1,056 B，栈预留仍为 22,272 B 和 19,200 B。

使用同一台 Mac 复测四组 SRAM 镜像。两个运行方式在固定 1M 和协商到双向 2M 时均完成两轮连接、20 B 写入及原样 Notify。J-Link 记录到 TIMER0 和基带中断、两轮链路确认。裸机主栈和 FreeRTOS BLE 任务栈最低余量分别为 6,220 B 和 3,908 B。每轮都复位回 SDK，Flash 前 12 KiB 与备份一致，Flash 镜像的本轮结果取自链接输出。

### M4 TouchKey 与 LED

《FR8029D 开发板使用手册》DEV0.2 第 7 页原理图和第 16 页 Touch 应用说明标出 PC2 与 PC3。SDK v0.3.6 的 `touch_lib/Src/touch_demo.c` 提供两路采样的对照。板级 crate 固定引脚和亮灯电平，FR802x 系列驱动负责 GPIO 和 TouchKey 寄存器，固件提供校准、按键状态和灯光反馈。[板级配置](../../boards/fr8029d-evb/src/lib.rs) · [系列 TouchKey 驱动](../../chips/freqchip/fr802x/common/src/touchkey.rs) · [按键判定](src/touch_feedback.rs)

| 板载器件 | 连接 |
|---|---|
| TouchKey TK2 | PC2，经 R56 连接到触摸片，进入逻辑通道 0 |
| TouchKey TK6 | PC3，经 R58 连接到触摸片，进入逻辑通道 1 |
| 红色用户灯 D7 | PA5，经 R52 接 LED 后到地，高电平点亮 |

启用 `touchkey-feedback` 后，扫描使用 1 MHz 触摸时钟和 5 ms 周期。启动校准时保持触摸片空闲。每颗键独立累计 16 个有效样本，形成自己的基线。触发阈值为基线的 97%，释放阈值为 98%，两种变化均需连续三个有效样本。采样处于释放状态且与基线相差不超过 1% 时，基线会缓慢跟随。任一键按住时亮灯，两键都释放后灭灯。

控制器报告上溢或下溢时，驱动清除故障标志并重新开启扫描。某一路 25 ms 未收到有效样本时，固件在下一次处理时释放该路的旧按下状态。有效采样恢复后使用原基线重新消抖。该功能使用原有 TIMER0 唤醒和同一个 GATT 前台任务。

在固件目录使用以下构建，FreeRTOS 可为任一组合追加 `ble-gatt-freertos` 并使用 M2 固定的内核。

```sh
sh build-radio.sh --offline --features touchkey-feedback,ble-gatt-board,ble-gatt-mac-probe
sh build-radio.sh --offline --features touchkey-feedback,ble-gatt-xip-compact
```

TouchKey 固件需要 `ble-gatt-board` 入口。上述 SRAM 配置显式启用它，Flash 和 FreeRTOS 配置会自动引入。构建前会拒绝纯广播探针和以下超预算组合。

| 启用 TouchKey 时的附加功能 | 构建范围 |
|---|---|
| MIC1 采集 | 只允许 FreeRTOS Flash 短包版。配置持久化沿用 `mic1-config-layout-v1`。 |
| 251 B BLE 长包 | 支持裸机 SRAM，以及两种运行方式的 Flash 镜像。 |
| OTA 接收 | 使用独立 OTA 镜像。 |

混合功能的结果为链接验证。CI 跑 TouchKey 专项测试、裸机与 FreeRTOS 的 SRAM 和 Flash 构建，并检查拒绝组合的提示。

### M4 评审修复前后资源对照

两组镜像均启用 TouchKey，关闭 MIC1、OTA 和长包，并使用相同链接预算。Flash 镜像的载荷存于 Flash，SRAM 镜像的载荷存于 SRAM。静态 RAM 包括 `.data`、`.bss` 及其对齐开销。启用 TouchKey 前的 M4 对照 Flash 载荷为裸机 65,880 B、FreeRTOS 68,984 B。

| 镜像 | 载荷（修复前 → 修复后） | 静态 RAM | 栈预留总计 | 实测栈余量（修复前 → 修复后） |
|---|---:|---:|---:|---:|
| 裸机 SRAM | 66,352 → 66,392 B（+40 B） | 184 B | 16,128 B | 主栈 6,220 → 6,196 B |
| FreeRTOS SRAM | 69,480 → 69,560 B（+80 B） | 528 B | 15,360 B | BLE 任务栈 3,872 → 3,848 B |
| 裸机 Flash | 66,832 → 66,880 B（+48 B） | 600 B | 22,272 B | 主栈 12,380 → 12,356 B |
| FreeRTOS Flash | 69,864 → 69,912 B（+48 B） | 944 B | 19,200 B | BLE 任务栈 6,448 → 6,424 B |

两组的静态 RAM 和栈预留相同。FreeRTOS SRAM 版的镜像链接空间从 152 B 降到 72 B。两种 FreeRTOS 镜像的 BLE 任务栈余量均通过 512 B 验收门槛。

两版 SRAM 镜像均完成真实空闲采样及校准。J-Link 读回两路映射为 `0x54`，空闲状态 PA5 输出锁存位为 0。同一台 Mac 对两版各验证两轮连接及 20 B Notify 回显。复位后回读 SDK 的 Flash 前 12 KiB 一致。此前的隔离 SRAM 测试镜像注入单键、双键及依次释放样本，两版的按键掩码变化均为 `0 → 1 → 3 → 2 → 0 → 2 → 0`，PA5 输出锁存位按 `0 → 1 → 1 → 1 → 0 → 1 → 0` 变化。

两版 Flash 镜像各通过两轮 Mac 连接、20 B 带响应写入和 Notify 回显。修复版另用 J-Link 临时设置 TouchKey 下溢阈值。故障期间完成采样计数停止，恢复阈值后两版均继续采样。断样释放、单键独立校准和失效后重新消抖由离线回归覆盖。

四轮 Flash 对照结束后分别恢复 SDK v0.3.6。各轮的 1 MiB 全片回读均与备份逐字节一致，最后回读写保护为 `SR1=0x7C`、`SR2=0x02`。

#### 两颗触摸片和 D7 现场验收

2026-11-27 在丝印为 FR8029D DEV0.2 的板上实触验收。面朝板上丝印时，右下方两颗小圆触摸片左为 TK2、右为 TK6。D7 位于 `AUDIO-PA` 字样右侧，右上红灯为 D4。先独立驱动 PA5，目视确认 D7 能亮灭。

裸机与 FreeRTOS 的 SRAM 版都通过七步实触。依次单按 TK2、松开、单按 TK6、松开、双键同按、先松 TK6、再松 TK2，按键掩码为 `1 → 0 → 2 → 0 → 3 → 1 → 0`，D7 的 PA5 输出回读为 `1 → 0 → 1 → 0 → 1 → 1 → 0`。FreeRTOS 版的 D7 目视反馈与回读一致。两轮结束后均复位回 SDK v0.3.6，Flash 前 12 KiB 回读与试验前一致。

### M4 滑条、圆盘、蜂鸣器与模拟采集

`m4-peripherals` 同时启用这三项验收能力。DEV0.2 的 TouchKey 扫描保留 PC2/TK2、PC3/TK6，再读取 PC7/PC8/PC9 的滑条和 PB14/PC0/PB15 的圆盘。启动校准时松开触摸区。滑条报告 0–100，圆盘报告 0–95 并在首尾环绕。按键继续控制 D7，新按下触发一次 80 ms 短鸣。板上 J2 需短接 PA4 与 Buzzer，蜂鸣器由 5VIN 供电。PA4 由独立 PWM 输出 2 kHz、50% 占空比。

模拟源以 100 Hz 使用与 MIC1 共用的 32 项固定容量缓冲。BLE 断开后采样继续，缓冲满时覆盖最旧样本，重连后可读取最后保留的一批。采样序号和覆盖计数跨连接保留，错过的定时采样时隙另计。停止后可以排空缓冲。MIC1 仍用原采集命令，两个采集入口分别构建。

从固件目录构建短包 SRAM 探针。FreeRTOS 用 `ble-gatt-freertos` 替换 `ble-gatt-board`。构建 Flash 版时，裸机用 `m4-peripherals,ble-gatt-xip-compact`，FreeRTOS 再追加 `ble-gatt-freertos`。M4 的长包构建使用 Flash 布局。

```sh
sh build-radio.sh --features m4-peripherals,ble-gatt-board,ble-gatt-mac-probe
```

使用原有回显特征值发带响应写入，并订阅 Notify。单字节 `AF` 请求返回 `AF`、按键掩码、滑条位置、圆盘位置、蜂鸣器状态、扫描初始化标志，再跟一个小端 32 位短鸣次数。位置为 `255` 表示释放。模拟采集命令使用 `AE op`，其中 1 启动，2 查看下一批，3 停止，5 查询。批次包含首个序号和最多五个 16 位样本。收到后发送 `AE 06 <首序号 LE u32> <个数 u8>` 确认，设备才移除已收到且仍在缓冲中的样本。状态报告采样数、入队数、覆盖数和错过的采样时隙。其他写入沿用原样回显。

从仓库根目录构建 Mac 工具。裸机 SRAM 使用 `FR29-GAT2`，FreeRTOS 使用 `FR29-RTOS`。裸机 Flash 使用 `FR29-XN01`。

```sh
swiftc devices/scripts/ble_m4.swift -o target/ble_m4
target/ble_m4 FR29-GAT2
target/ble_m4 FR29-RTOS --panel-seconds 60
```

Mac 工具自动验证缓冲满、断开、对同一设备重连并重新订阅、样本顺序和 20 B Notify 原样回显。指定 `--panel-seconds` 时，等 `PANEL_READY` 后左右滑动滑条、转动圆盘、分别按 TK2 和 TK6，然后全部松开。Mac 检查上报的位置和释放，现场观察 D7 和蜂鸣器。J-Link 可读诊断区字 14 的 PWM 启动次数，再测栈水位。模拟源以软件样本覆盖采集流程，外接 I²C 设备另做总线验收。

### M4 I2C0 硬件后端

`moteframe-i2c/controller` 定义可移植的读、写、重复起始读写和总线恢复接口。
`fr8029d-chip/i2c0` 实现 I²C0 寄存器访问，`fr8029d-evb/i2c0` 提供 J7 的板级接线。
J7-1 为 PA0/SCL，J7-2 为 PA1/SDA，两端共地并用匹配板端电压的外部上拉。
PA0/PA1 与原生 USB OTG 共用，启用探针前断开原生 USB 数据连接。

后端使用标称 100 kHz、普通 7 位地址，每个读写阶段支持 1～256 B。
一次事务共用 60 ms 硬件计数预算，计数停滞时还有轮询次数上限。
超时后释放线路，调用方显式恢复总线再尝试新事务。恢复时对卡住的 SDA 最多发 9 个 SCL 脉冲，
释放后生成 STOP。若仍不能恢复，两线保持释放并允许之后再次尝试恢复。[NXP I²C Bus Clear，§3.1.16](https://www.nxp.com/docs/en/user-guide/UM10204.pdf)

从本目录构建裸机和 FreeRTOS 的 Flash 探针。

```sh
sh build-radio.sh --features i2c0-probe
sh build-radio.sh --features i2c0-probe,ble-gatt-freertos
```

开关默认关闭。探针在 BLE 调度启动前尝试恢复总线，并对 BME280 的 `0x76`、`0x77` 地址读取
`0xD0` 识别寄存器。通过 SRAM 诊断区的第 13 个索引（`__diagnostics_start + 0x34`）回读结果。
预期 BME280 为 `0x7660` 或 `0x7760`，其中高字节是 7 位地址，低字节是芯片 ID。
`1` 表示恢复失败，`2` 表示两地址均无应答，`3` 表示其他传输错误。FreeRTOS 探针在应用任务内运行。

| Flash 镜像 | 载荷（关 → 开） | 静态 RAM | 栈预留合计 |
| --- | ---: | ---: | ---: |
| 裸机 | 65,880 → 67,528 B（+1,648 B） | 600 B | 22,272 B |
| FreeRTOS | 68,984 → 70,624 B（+1,640 B） | 944 B | 19,200 B |

对照使用相同的事件驱动紧凑 Flash 配置，沿用原链接预算。静态 RAM 和栈预留的增量均为 0 B，运行栈水位待上板测量。

离线模型覆盖单独读写、重复起始、首尾阶段超时、计数回绕和停滞、NACK、仲裁丢失、SDA 恢复和 SCL 持续拉低。
地址无应答后的单独 STOP 以总线恢复空闲为准，模型也覆盖该命令无完整事务完成标志的情形。
外接模块到货后再核对实际波形、寄存器读写及断线重接。BLE 活跃时持续采集也留待模块到货后验证。
