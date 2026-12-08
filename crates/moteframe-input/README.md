# moteframe-input

独立、无运行时依赖的 `no_std` 输入基础组件；无堆、禁止 unsafe。

- `EventQueue<T,N>`：实际 N 个 FIFO 槽，支持 N=0；满时拒绝，不覆盖旧事件。
- `Button`：调用方指定去抖和可选长按时间，输出 Pressed/Released/Held。
- `Touch`：调用方指定逻辑尺寸、tap slop、swipe 距离和 hold 时间；支持单触点
  Down/Move/Up/Cancel、点击、四方向滑动、一次长按和取消。
- 所有 now_us 都是同一启动代次内单调微秒；回退报错，新实例表示新代次。
- `Button` 和 `Touch` 被队满、非法坐标、顺序错误或时钟回退拒绝时，保留状态与已有队列。保留失败样本，先重试再推进输入流。
- `TouchTracker` 接收单触点状态读数，适合提供当前坐标和触点是否存在的控制器。它复用 `Touch` 的点击、滑动和长按识别。

```rust
use moteframe_input::{Button, ButtonConfig, ButtonEvent, EventQueue};
let mut button = Button::new(ButtonConfig::new(30_000, Some(800_000)).unwrap());
let mut events = EventQueue::<ButtonEvent, 4>::new();
button.sample(true, 0, &mut events).unwrap();
button.sample(true, 30_000, &mut events).unwrap();
assert_eq!(events.pop(), Some(ButtonEvent::Pressed));
```

上面的阈值只是调用方示例，不是库的产品默认值。硬件读取、按键有效电平、触摸芯片
手势码、旋转／镜像／坐标缩放、ISR 同步、页面跳转都在外部适配器。
直接使用 `Touch` 时，适配器提供真实的 Down、Move、Up 或 Cancel 样本。提供状态读数的控制器可接入 `TouchTracker`。它用最近一次有效坐标结束触点，坐标在允许范围内轻微抖动时仍能按时产生长按。只有厂商手势码时，应用需按实际接口处理。

`TouchTracker` 启动时先等可信的 `Released`。I²C 事务失败或触控复位时，适配器提交 `Unreliable`。跟踪期间收到越界的逻辑坐标也会取消旧触点，并等待可信的 `Released`。取消能够发布时返回 `OutOfBounds`，队列满时返回 `Full` 并保留待取消状态。有固定上报节奏的控制器可用 `with_report_timeout` 设置新鲜度期限。在调度循环调用 `poll_report_timeout` 可在错过总线窗口时检查到期，下一次 `observe` 也会先检查期限。到期取消旧触点，收到可信的无触点读数后重新接受触控。队列满时锁存取消和原时间戳，保留已有事件，后续普通读数必须等取消发布后才可处理。时钟回退需要新的时间代次，设备恢复或换页时由应用明确处理旧触点。
Up 每次最多产生一个手势；已经产生 Held 的接触不会再产生 Tap/Swipe。
按键需要在按住期间继续调用 sample 驱动长按；同一次调用若确认释放，释放优先于
刚到期的长按，不会在释放后补发 Held。库没有后台定时器。
移动超出 slop 后再回到起点不会触发点击／长按；滑动以释放时主轴位移判定。
多点触摸、自动丢弃策略、业务动作和后台定时器不在本版范围。


`CoordinateMap` 可把从零开始的传感器坐标映射到显示像素。板级提供传感器尺寸、显示尺寸、顺时针旋转角度和是否水平镜像，顺序为先旋转、再镜像、最后缩放。边界点缩放到显示的第一个和最后一个像素。越界点会被拒绝，调用方可将不可信的读数作为 `TouchReading::Unreliable` 送入追踪器。

Apache-2.0；分发时保留 LICENSE 和 NOTICE。
