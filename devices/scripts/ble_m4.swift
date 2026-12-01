// FR8029D M4 acceptance over CoreBluetooth. Build with swiftc.
import CoreBluetooth
import Foundation

private let serviceID = CBUUID(string: "2f8029d0-7ff7-48b0-a64e-d6ebc735b251")
private let valueID = CBUUID(string: "2f8029d1-7ff7-48b0-a64e-d6ebc735b251")

private final class M4Central: NSObject, CBCentralManagerDelegate, CBPeripheralDelegate {
    private let name: String
    private let panelSeconds: TimeInterval
    private var manager: CBCentralManager!
    private var peer: CBPeripheral?
    private var target: UUID?
    private var channel: CBCharacteristic?
    private var request: [UInt8] = []
    private var response: (([UInt8]) -> Void)?
    private var notification: [UInt8]?
    private var acknowledged = false
    private var reconnecting = false
    private var finished = false
    private var beforeReconnect: UInt32 = 0
    private var beforeReconnectAt: TimeInterval = 0
    private var startedAt: TimeInterval = 0
    private var produced: UInt32 = 0
    private var overwritten: UInt32 = 0
    private var received: UInt32 = 0
    private var panelDeadline: TimeInterval = 0
    private var lastPanel: [UInt8] = []
    private var sliderMinimum: UInt8 = 100
    private var sliderMaximum: UInt8 = 0
    private var sawSlider = false
    private var releasedSlider = false
    private var sawWheel = Set<UInt8>()
    private var releasedWheel = false
    private var pressedKeys: UInt8 = 0
    private var initialPulses: UInt32?

    init(name: String, panelSeconds: TimeInterval) {
        self.name = name
        self.panelSeconds = panelSeconds
        super.init()
        manager = CBCentralManager(delegate: self, queue: .main)
        DispatchQueue.main.asyncAfter(deadline: .now() + 90 + panelSeconds) {
            self.fail("timeout request=\(self.request) reconnecting=\(self.reconnecting)")
        }
    }

    private func fail(_ message: String) -> Never {
        print("FAIL \(message)")
        exit(1)
    }

    func centralManagerDidUpdateState(_ manager: CBCentralManager) {
        switch manager.state {
        case .poweredOn: manager.scanForPeripherals(withServices: nil)
        case .poweredOff, .unsupported, .unauthorized: fail("Bluetooth unavailable \(manager.state.rawValue)")
        default: break
        }
    }

    func centralManager(_ manager: CBCentralManager, didDiscover device: CBPeripheral,
                        advertisementData: [String: Any], rssi RSSI: NSNumber) {
        guard peer == nil, target == nil || target == device.identifier else { return }
        let advertised = advertisementData[CBAdvertisementDataLocalNameKey] as? String
        let marker = advertisementData[CBAdvertisementDataManufacturerDataKey] as? Data
        let tag = name == "FR29-GAT2" ? "MFR29A1" : (name == "FR29-RTOS" ? "MFR29R1" : "")
        guard advertised == name || (!tag.isEmpty && marker == Data([0xff, 0xff] + Array(tag.utf8))) else { return }
        target = device.identifier
        peer = device
        device.delegate = self
        manager.stopScan()
        print("CONNECT name=\(name) reconnect=\(reconnecting) RSSI=\(RSSI)")
        manager.connect(device)
    }

    func centralManager(_ manager: CBCentralManager, didConnect device: CBPeripheral) {
        device.discoverServices([serviceID])
    }

    func centralManager(_ manager: CBCentralManager, didFailToConnect device: CBPeripheral, error: Error?) {
        fail("connect \(String(describing: error))")
    }

    func centralManager(_ manager: CBCentralManager, didDisconnectPeripheral device: CBPeripheral, error: Error?) {
        if finished { print("M4_PASS"); exit(0) }
        guard reconnecting, response == nil else { fail("unexpected disconnect \(String(describing: error))") }
        channel = nil
        peer = nil
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.65) {
            manager.scanForPeripherals(withServices: nil)
        }
    }

    func peripheral(_ device: CBPeripheral, didDiscoverServices error: Error?) {
        guard error == nil, let service = device.services?.first(where: { $0.uuid == serviceID }) else { fail("service discovery") }
        device.discoverCharacteristics([valueID], for: service)
    }

    func peripheral(_ device: CBPeripheral, didDiscoverCharacteristicsFor service: CBService, error: Error?) {
        guard error == nil, let found = service.characteristics?.first(where: { $0.uuid == valueID }) else { fail("characteristic discovery") }
        channel = found
        device.setNotifyValue(true, for: found)
    }

    func peripheral(_ device: CBPeripheral, didUpdateNotificationStateFor ch: CBCharacteristic, error: Error?) {
        guard error == nil, ch.isNotifying else { fail("Notify subscription") }
        if reconnecting {
            reconnecting = false
            capture(5) { bytes in
                let count = self.word(bytes, 8)
                let elapsed = ProcessInfo.processInfo.systemUptime - self.beforeReconnectAt
                guard bytes[2] == 1, bytes[3] == 32, count >= self.beforeReconnect else { self.fail("capture did not survive disconnect") }
                let delta = count - self.beforeReconnect
                guard delta >= 50, abs(Double(delta) - elapsed * 100) <= 20 else {
                    self.fail("capture cadence across disconnect delta=\(delta) elapsed=\(elapsed)")
                }
                print("RESUMED produced_before=\(self.beforeReconnect) produced_after=\(count) elapsed=\(elapsed)")
                self.capture(3, then: self.stop)
            }
        } else {
            panel { _ in
                self.capture(3) { stopped in
                    guard stopped[2] == 0 else { self.fail("fixture did not stop") }
                    self.capture(1) { bytes in
                        guard bytes[2] == 1, self.word(bytes, 8) == 0 else { self.fail("capture start") }
                        self.startedAt = ProcessInfo.processInfo.systemUptime
                        DispatchQueue.main.asyncAfter(deadline: .now() + 0.65, execute: self.checkFull)
                    }
                }
            }
        }
    }

    private func write(_ bytes: [UInt8], then: @escaping ([UInt8]) -> Void) {
        guard let peer, let channel, response == nil else { fail("request already in progress or channel lost") }
        request = bytes
        response = then
        notification = nil
        acknowledged = false
        peer.writeValue(Data(bytes), for: channel, type: .withResponse)
    }

    func peripheral(_ device: CBPeripheral, didWriteValueFor ch: CBCharacteristic, error: Error?) {
        guard ch == channel, error == nil, response != nil else { fail("write response \(String(describing: error))") }
        acknowledged = true
        advance()
    }

    func peripheral(_ device: CBPeripheral, didUpdateValueFor ch: CBCharacteristic, error: Error?) {
        guard ch == channel, error == nil, let value = ch.value, response != nil, notification == nil else { fail("unexpected Notify") }
        notification = Array(value)
        advance()
    }

    private func advance() {
        guard acknowledged, let bytes = notification, let completion = response else { return }
        response = nil
        completion(bytes)
    }

    private func capture(_ op: UInt8, then: @escaping ([UInt8]) -> Void) {
        write([0xae, op]) { bytes in
            guard bytes.count == 20, bytes[0] == 0xae, bytes[1] == op else { self.fail("capture reply to op \(op): \(bytes)") }
            then(bytes)
        }
    }

    private func panel(then: @escaping ([UInt8]) -> Void) {
        write([0xaf]) { bytes in
            guard bytes.count == 10, bytes[0] == 0xaf, bytes[1] <= 3, bytes[4] <= 1, bytes[5] == 1,
                  bytes[2] <= 100 || bytes[2] == 255, bytes[3] <= 95 || bytes[3] == 255 else {
                self.fail("panel not initialized or invalid reply \(bytes)")
            }
            then(bytes)
        }
    }

    private func word(_ bytes: [UInt8], _ offset: Int) -> UInt32 {
        UInt32(bytes[offset]) | UInt32(bytes[offset + 1]) << 8 |
            UInt32(bytes[offset + 2]) << 16 | UInt32(bytes[offset + 3]) << 24
    }

    private func checkFull() {
        capture(5) { bytes in
            self.beforeReconnect = self.word(bytes, 8)
            self.beforeReconnectAt = ProcessInfo.processInfo.systemUptime
            let overwritten = self.word(bytes, 12)
            let elapsed = self.beforeReconnectAt - self.startedAt
            guard bytes[2] == 1, bytes[3] == 32, overwritten > 0,
                  self.beforeReconnect >= 32, self.beforeReconnect - 32 == overwritten, let peer = self.peer else { self.fail("buffer did not overwrite") }
            guard abs(Double(self.beforeReconnect) - elapsed * 100) <= 20 else { self.fail("unexpected sample cadence produced=\(self.beforeReconnect) elapsed=\(elapsed)") }
            print("FULL produced=\(self.beforeReconnect) overwritten=\(overwritten) elapsed=\(elapsed)")
            self.reconnecting = true
            self.manager.cancelPeripheralConnection(peer)
        }
    }

    private func stop(_ bytes: [UInt8]) {
        produced = word(bytes, 8)
        overwritten = word(bytes, 12)
        let missed = word(bytes, 16)
        guard bytes[2] == 0, bytes[3] == 32, produced >= 32, produced - 32 == overwritten,
              word(bytes, 4) == produced, missed == 0 else { fail("stop counters: \(bytes)") }
        print("STOP produced=\(produced) overwritten=\(overwritten) missed=\(missed)")
        drain()
    }

    private func drain() {
        capture(2) { bytes in
            let count = Int(bytes[3])
            guard bytes[2] == 0, count <= 5 else { self.fail("batch metadata") }
            if count == 0 {
                guard self.received == 32, self.received + self.overwritten == self.produced else { self.fail("lost sample") }
                print("DRAIN received=\(self.received) last=\(self.produced - 1)")
                let echo = Array(0x10...0x23).map(UInt8.init)
                self.write(echo) { reply in
                    guard reply == echo else { self.fail("20 B echo after reconnect") }
                    print("ECHO bytes=20")
                    if self.panelSeconds == 0 { self.finish(); return }
                    self.panelDeadline = ProcessInfo.processInfo.systemUptime + self.panelSeconds
                    print("PANEL_READY")
                    self.samplePanel()
                }
                return
            }
            let start = self.word(bytes, 4)
            guard self.received + UInt32(count) <= 32, start == self.received + self.overwritten else { self.fail("batch sequence \(start)") }
            for i in 0..<count {
                let offset = 10 + i * 2
                let value = UInt16(bytes[offset]) | UInt16(bytes[offset + 1]) << 8
                guard value == UInt16(truncatingIfNeeded: start + UInt32(i)) else { self.fail("sample value \(value)") }
            }
            let sequence = (0..<4).map { UInt8(truncatingIfNeeded: start >> ($0 * 8)) }
            self.write([0xae, 6] + sequence + [UInt8(count)]) { reply in
                guard reply.count == 20, reply[0] == 0xae, reply[1] == 6, reply[2] == 0 else { self.fail("batch acknowledgement \(reply)") }
                self.received += UInt32(count)
                self.drain()
            }
        }
    }

    private func samplePanel() {
        panel { bytes in
            let pulses = self.word(bytes, 6)
            if self.initialPulses == nil { self.initialPulses = pulses }
            self.pressedKeys |= bytes[1]
            if bytes[2] == 255 {
                self.releasedSlider = self.releasedSlider || self.sawSlider
            } else {
                self.sawSlider = true
                self.sliderMinimum = min(self.sliderMinimum, bytes[2])
                self.sliderMaximum = max(self.sliderMaximum, bytes[2])
            }
            if bytes[3] == 255 {
                self.releasedWheel = self.releasedWheel || !self.sawWheel.isEmpty
            } else {
                self.sawWheel.insert(bytes[3])
            }
            if self.lastPanel != bytes {
                print("PANEL keys=\(bytes[1]) slider=\(bytes[2]) wheel=\(bytes[3]) buzzer=\(bytes[4]) pulses=\(pulses)")
                self.lastPanel = bytes
            }
            if ProcessInfo.processInfo.systemUptime >= self.panelDeadline {
                guard self.releasedSlider, self.sliderMinimum <= 20, self.sliderMaximum >= 80,
                      self.releasedWheel, self.sawWheel.count >= 4, self.pressedKeys == 3,
                      let initial = self.initialPulses, pulses >= initial, pulses - initial >= 2,
                      bytes[1] == 0, bytes[2] == 255, bytes[3] == 255, bytes[4] == 0 else { self.fail("panel observations incomplete") }
                self.finish()
                return
            }
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.05, execute: self.samplePanel)
        }
    }

    private func finish() {
        guard let peer else { fail("lost final connection") }
        finished = true
        manager.cancelPeripheralConnection(peer)
    }
}

let args = CommandLine.arguments
let panelTime = args.count == 4 && args[2] == "--panel-seconds" ? Int(args[3]) : nil
guard args.count == 2 || (panelTime.map { (10...240).contains($0) } ?? false) else {
    print("usage: ble_m4 DEVICE-NAME [--panel-seconds 10...240]")
    exit(2)
}
setvbuf(stdout, nil, _IOLBF, 0)
private let client = M4Central(name: args[1], panelSeconds: TimeInterval(panelTime ?? 0))
RunLoop.main.run()
