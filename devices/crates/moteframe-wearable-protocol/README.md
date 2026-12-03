# 穿戴设备基础蓝牙协议 · 修订 2

这个 `no_std` Rust 组件实现设备与 App 两端的应用协议。每条 BLE 连接单独创建一个 `endpoint::Endpoint`。手机侧使用 `client::ControlClient`，先建立加密链路并订阅控制通知，再取挑战、提交证明和发送业务命令。

| 功能 | 组件处理 | 产品接入点 |
| --- | --- | --- |
| 官方 App 认证 | 安装实例密钥派生、AES-128-CMAC、一次性挑战、10 秒有效期、断开失效 | 提供 6 B 稳定设备标识、设备专属根密钥与复位后仍新鲜的安全随机数。App 通过发行方授权服务取得安装凭据并安全保存 |
| 设备基础、活动和运动 | 设备信息、电量与对时、充电详情、目标、运动控制、状态和摘要 | `BusinessBackend::device` 接收类型化请求；`SportState` 可维护运动状态 |
| 健康、校准和睡眠 | 手动测量的受理、归属和查询，定时设置、校准、睡眠统计与事件 | 驱动提供心率、血糖、血压、血氧、压力、HRV 或睡眠数据。自动测量与手动任务独立 |
| 历史 | 窗口快照、单记录分片与重取、批量读取、换代和部分同步 | 设备接入 `HistoryBackend`。App 的 `HistorySink` 在一个事务中写记录及游标 |
| 闹钟、提醒和查找 | 配置读写与保存核验、通知类型开关、UTF-8 分片、消息幂等、双向查找 | 产品接入时钟、存储和提醒驱动，断开后清除本连接的消息组装器 |
| 工厂血氧原始样本 | 独立授权、原始样本启停、带序号的数据通知 | 需工厂授权及数据订阅。权限撤回或退订后停止该连接的硬件采样并清队列 |
| 固件升级 | 独立 ATT 写入、每次写入的权限检查、BEGIN/DATA/FINISH/RESUME 帧校验 | 产品将已授权请求交给 [moteframe-ota](../moteframe-ota/src/lib.rs)。芯片适配器提供存储读、擦、写操作，产品安装策略限定写入范围，校验镜像并发布启动标记。[FR8029D 接入示例](../../firmware/fr8029d-bringup/src/ota.rs) |

## 一个完整的控制往返

1. 收到 BLE 栈确认加密和 CCCD 生效的事件后调用 `Endpoint::update`。产品登记广播中的 D、修订标识、服务和特征 UUID。
2. 在控制写回调中调用 `Endpoint::control`，把返回字节排入当前连接的控制通知队列。预期加密但仍未完成 App 认证时，读电量得到 `01 02 01 46`。
3. App 使用 `ControlClient::start`，收到挑战后发送 `Incoming::SendProof`，收到 `Authenticated` 后写入 `01 02 1B`。设备电量驱动若提供 80%、未充电，回复 `01 02 00 50 00 42`。ATT 写成功后，App 继续等待这条业务回复。
4. 断开时调用 `Endpoint::disconnect` 和 `ControlClient::disconnected`。适配器销毁旧连接发送队列、未完成的消息、待处理 ATT 写，并暂停 OTA。设备保留可供同一安装重连查询的最近一次手动测量。

## 长数据和状态归属

普通控制帧最长 20 B，末字节为 CRC-8/SMBUS。单条控制回复由大类和命令匹配，期间允许主动事件。历史与工厂数据经独立数据特征传输，单次上限取 244 B、ATT MTU 减 3 和双方实现上限的最小值。App 在数据回调中调用 `history_data` 或 `raw_data`。OTA 每次使用带响应写，244 B 值可承载 239 B 固件内容。

产品为每个物理连接提供独立的 `Product` 适配器。只有当前连接可以处理自己的控制通知、队列撤销和 OTA 暂停。控制通知须先于该命令产生的数据发送；若入队失败，断开后重新认证。窗口切换只取消旧历史，工厂停止只取消旧样本。底层已交付的通知按同一 ATT 承载的顺序消费。

配置写成功表示 RAM 生效；持久化驱动在读回相同内容后完成 `ConfigSlot` 的写入凭证，App 再按相同类型或槽号核验。手动测量用安装级持久编号，App 在重连时以原号查询。适配器以 05 表示未实现的能力，以 06 表示支持该项但当前没有数据。

## 可选归档扩展 v1

启用 Cargo 特性 `archive` 的产品可提供已授权记录的分页、分块读取和整段确认。设备在修订 2 服务中注册归档特征，App 通过 GATT 发现和 HELLO 协商。产品描述字段、持久化存储与每次录制的授权由接入方提供。[归档线格式、重连与确认](ARCHIVE.md) · [两端互通测试](tests/archive.rs)

## 验证

在仓库根目录执行以下命令。ARM 和 RISC-V 构建验证公共组件的编译与依赖。实机验收按具体板卡、BLE 栈和启动方式分别记录。

```sh
cargo test --manifest-path devices/Cargo.toml --locked -p moteframe-wearable-protocol
cargo test --manifest-path devices/firmware/fr8029d-bringup/Cargo.toml --locked --features wearable-product-ota --test ota
for target in thumbv8m.main-none-eabi riscv32imac-unknown-none-elf; do
  cargo build --manifest-path devices/Cargo.toml --locked --release --target "$target" \
    -p moteframe-wearable-protocol -p moteframe-ota --features moteframe-ota/sha256
done
```

[App 与设备往返测试](tests/endpoint.rs) · [数据通知与队列测试](tests/data_routing.rs) · [手册认证例包](tests/session.rs)

## 可选表面温度历史

`skin-history` 为 group 04 增加类型 11。未启用该特性的设备和客户端保留原有类型集合。产品还需确认当前佩戴者授权、采集时的装壳校准和时间来源。记录沿用历史编号、窗口、快照、分片和客户端原子游标提交。

完整内容 19 B，小端依次为有效 UTC 秒 u32、有符号温度 i16（1/16 °C）、上下文 u8（1 确认佩戴，2 正在充电或预充）、来源存储代次 u32、绑定代次 u32、非零录制号 u32。设备身份由已认证连接确定。缺少有效 UTC 或采集上下文时不发布。表面温度单列为此历史类型。[公共编码与解析](src/history/skin.rs)
