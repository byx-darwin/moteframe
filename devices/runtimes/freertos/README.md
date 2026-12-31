# MH1902T FreeRTOS 主机构建包

`moteframe-firmware-build` 仅供最终固件的 `build.rs` 调用。依赖包不替最终二进制目标传递链接参数。
[参考入口](../../firmware/mh1902t-bringup/build.rs)继续选择模型、参考和离线回放配置。
FR8026D、FR8029D 和 FR8029DP 仍通过各自入口和原 [CM33 校验器](verify.rs)构建。

需要静态任务启动和通知时，最终固件另选[设备运行时](../freertos-runtime/README.md)。
仅在唯一的 C 适配文件中定义 `MOTEFRAME_FREERTOS_RUNTIME`，再包含 `moteframe_freertos.h`。

## 接入

将本包声明为可选的 `[build-dependencies]`，版本固定为 `=0.1.0`，关闭默认特性。
仅在 `freertos` 特性中用 `dep:moteframe-firmware-build` 启用它。在最终固件的构建脚本中调用一次。
下例约定二进制目标为 `app`，时钟由固件提供。裸机构建无需内核或 C 编译器。

```rust
fn main() -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(feature = "freertos")]
    moteframe_firmware_build::build_mh1902t(
        "app",
        std::path::Path::new("freertos/app.c"),
        moteframe_firmware_build::Profile::Reference,
    )?;
    Ok(())
}
```

- 支持 `thumbv7m-none-eabi`、Cortex-M3、Thumb、软浮点。模型用 `Model`，参考时钟用
  `Reference`，紧凑诊断版可选 `CompactReference`。后两者定义 `MH1902T_REFERENCE`，仅紧凑版选 `-Oz`。
- 固件提供一个 C 适配文件、同目录的 `FreeRTOSConfig.h` 及 `freestanding/stdlib.h`、`freestanding/string.h`。
  适配文件包含 `moteframe_freertos.h`。静态任务、TCB、钩子、异常归属、时钟和链接布局由固件负责。
  参考实现见[静态任务适配](../../firmware/mh1902t-bringup/freertos/heartbeat.c)。
- 在主机事先准备 Git、Clang 和干净的官方 FreeRTOS-Kernel V11.2.0 检出，
  将 `FREERTOS_KERNEL_DIR` 指向提交 `0adc196d4bd52a2d91102b525b0aafc1e14a2386` 的根目录。
  `FREERTOS_CLANG` 可指定本地编译器。构建不下载依赖。调用方需确保检出与工具链在构建期间稳定。
- 只编译内核的 `tasks.c`、`list.c`、`portable/GCC/ARM_CM3/port.c` 和固件适配文件。
  在同一构建输出目录持有独占文件锁，重复调用或另一份构建包再次申请均会失败。禁止另从其他脚本或库编入第二套内核。
  本包不负责检查任意第三方预编译归档。

## 输入和离线复验

每次 FreeRTOS 构建重新核对提交、工作区和索引，忽略调用方的 Git 环境覆盖，禁止 Git 懒加载和传输协议，
检查使用的内核源码、端口、公共头文件的路径和 Git 原始字节。检查本地头文件遮蔽，
将包内唯一的[共享桥](moteframe_freertos.h)复制到 `OUT_DIR`，排除环境包含目录。
用 Clang 依赖文件复查实际输入，包括编译器内置头。额外头文件、重定向和错误端口均拒绝。
校验和编译成功后，`OUT_DIR/moteframe-freertos/inputs.txt` 记录目标名、内核提交、端口、
编译器版本、选项和各输入的 Git blob ID。只记录来源分类和相对名。它用于核对编译输入，
最终链接结果仍需单独检查 ELF。Cargo 锁文件只固定 Rust 依赖。

从仓库根执行以下命令。完整的迁移对照还要求已准备的跨目标工具和 QEMU 环境。

```sh
cargo test --manifest-path devices/runtimes/Cargo.toml --frozen --workspace
python3 -B -m unittest scripts.tests.test_migration
make migration-baseline
python3 -B scripts/assurance.py device mh1902t
```
