import CoreBluetooth
import Darwin
import Foundation

private let otaService = CBUUID(string: "2f8029e0-7ff7-48b0-a64e-d6ebc735b251")
private let otaValue = CBUUID(string: "2f8029e1-7ff7-48b0-a64e-d6ebc735b251")
private let sectorSize = 4096
private let dataHeaderSize = 5
private let maxDataInLongPacket = 239

private func payloadSize(withResponse: Int, withoutResponse: Int, cap: Int) -> Int {
    // The command limit bounds a single ATT PDU even on hosts that expose
    // their queued-write capacity as the with-response limit.
    max(0, min(withResponse, withoutResponse, cap + dataHeaderSize) - dataHeaderSize)
}

private func resumeOffset(_ acknowledged: Int) -> Int {
    acknowledged / sectorSize * sectorSize
}

private func crc32(_ bytes: Data) -> UInt32 {
    var crc = UInt32.max
    for byte in bytes {
        crc ^= UInt32(byte)
        for _ in 0..<8 {
            crc = (crc >> 1) ^ (crc & 1 == 1 ? 0xedb88320 : 0)
        }
    }
    return ~crc
}

private func le(_ n: UInt32) -> Data {
    var value = n.littleEndian
    return withUnsafeBytes(of: &value) { Data($0) }
}

private func log(_ line: String) {
    print(line)
    fflush(stdout)
}

private struct DeviceID: Equatable {
    private let value: UInt64

    private init?(_ value: UInt64) {
        guard value != 0, value != UInt64.max else { return nil }
        self.value = value
    }

    init?(hex: String) {
        guard hex.utf8.count == 16, hex.utf8.allSatisfy({
            (48...57).contains($0) || (65...70).contains($0) || (97...102).contains($0)
        }), let value = UInt64(hex, radix: 16) else { return nil }
        self.init(value)
    }

    init?(manufacturerData: Data?) {
        guard let manufacturerData, manufacturerData.count == 10,
              manufacturerData.starts(with: [0xff, 0xff]) else { return nil }
        self.init(manufacturerData.dropFirst(2).reduce(0) { ($0 << 8) | UInt64($1) })
    }

    var hex: String { String(format: "%016llx", value) }
}

private struct TargetSelection {
    let deviceID: DeviceID
    let name: String
    private var pinnedPeripheral: UUID?

    init(deviceID: DeviceID, name: String) {
        self.deviceID = deviceID
        self.name = name
        pinnedPeripheral = nil
    }

    mutating func accept(deviceID: DeviceID?, name: String?, peripheral: UUID) -> Bool {
        guard deviceID == self.deviceID, name == self.name,
              pinnedPeripheral == nil || pinnedPeripheral == peripheral else { return false }
        pinnedPeripheral = peripheral
        return true
    }
}

private struct Options {
    let name: String
    let image: Data
    let deviceID: DeviceID
    var cap = maxDataInLongPacket
    var disconnectAfter: Int?
    var holdAfterUpload = 0
    var uploadOnly = false

    init?(_ args: [String]) {
        guard args.count >= 2, !args[0].isEmpty,
              let bytes = try? Data(contentsOf: URL(fileURLWithPath: args[1])),
              !bytes.isEmpty, UInt32(exactly: bytes.count) != nil else { return nil }
        name = args[0]
        image = bytes
        var requestedDevice: DeviceID?
        var rest = args.dropFirst(2)
        while let flag = rest.popFirst() {
            if flag == "--upload-only" {
                uploadOnly = true
                continue
            }
            guard let arg = rest.popFirst() else { return nil }
            if flag == "--device-id" {
                guard requestedDevice == nil, let id = DeviceID(hex: arg) else { return nil }
                requestedDevice = id
                continue
            }
            guard let value = Int(arg) else { return nil }
            switch flag {
            case "--max-data" where (1...maxDataInLongPacket).contains(value): cap = value
            case "--disconnect-after" where (1..<bytes.count).contains(value): disconnectAfter = value
            case "--hold-after-upload" where (0...30).contains(value): holdAfterUpload = value
            default: return nil
            }
        }
        guard let requestedDevice else { return nil }
        deviceID = requestedDevice
    }
}

private enum Request: Equatable {
    case begin, data(Int), resume(Int), finish, replayFinish
}

private enum Phase: Equatable {
    case opening(Request)
    case awaiting(Request)
    case holding(until: TimeInterval)
    case disconnecting(Request, planned: Bool)
}

private struct TransferState {
    var phase = Phase.opening(.begin)
    private(set) var acknowledged = 0
    private(set) var reconnects = 0

    var pendingWrite: Request? {
        if case .awaiting(let request) = phase { return request }
        return nil
    }

    var nextRecovery: Request? {
        guard reconnects < 3 else { return nil }
        switch phase {
        case .awaiting(.data), .holding:
            return .resume(resumeOffset(acknowledged))
        case .awaiting(.resume(let offset)), .opening(.resume(let offset)):
            return .resume(offset)
        case .awaiting(.finish), .awaiting(.replayFinish), .opening(.replayFinish):
            return .replayFinish
        case .disconnecting(let next, _):
            return next
        case .awaiting(.begin), .opening:
            return nil
        }
    }

    mutating func reconnect() -> Request? {
        guard let next = nextRecovery else { return nil }
        reconnects += 1
        phase = .opening(next)
        return next
    }

    mutating func acknowledge(_ request: Request) {
        switch request {
        case .data(let end), .resume(let end): acknowledged = end
        case .begin, .finish, .replayFinish: break
        }
    }
}

private enum WriteFailure: Equatable {
    case reconnect, resume(Int), fail
}

private func isLinkFailure(_ error: Error) -> Bool {
    let error = error as NSError
    guard error.domain == CBErrorDomain else { return false }
    switch CBError.Code(rawValue: error.code) {
    case .notConnected, .operationCancelled, .connectionTimeout, .peripheralDisconnected, .connectionFailed:
        return true
    default:
        return false
    }
}

private func writeFailure(_ error: Error, for request: Request, acknowledged: Int) -> WriteFailure {
    let error = error as NSError
    guard error.domain == CBATTErrorDomain else { return isLinkFailure(error) ? .reconnect : .fail }
    let insufficientResources = CBATTError.Code.insufficientResources.rawValue
    switch (error.code, request) {
    case (insufficientResources, .data), (insufficientResources, .finish), (insufficientResources, .replayFinish):
        // The firmware suspends the transfer when radio deadlines prevent a flash step.
        return .reconnect
    case (0x13, .replayFinish):
        // VALUE_NOT_ALLOWED: RESUME will succeed only if the board still has the suspended transfer.
        return .resume(resumeOffset(acknowledged))
    default:
        return .fail
    }
}

private func discoveryLabel(name: String?, manufacturerData: Data?) -> String? {
    if name == "FR26-MAIN" { return "name=FR26-MAIN" }
    guard let name, name == "FR29-XN01" || name == "FR29-RTOS",
          let board = DeviceID(manufacturerData: manufacturerData) else { return nil }
    return "name=\(name) deviceID=\(board.hex)"
}

private final class BoardDiscovery: NSObject, CBCentralManagerDelegate {
    private var central: CBCentralManager!
    private var seen: Set<UUID> = []

    func run() {
        central = CBCentralManager(delegate: self, queue: .main)
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 10))
        central.stopScan()
        log("DISCOVERY_COMPLETE boards=\(seen.count)")
    }

    func centralManagerDidUpdateState(_ manager: CBCentralManager) {
        switch manager.state {
        case .poweredOn: manager.scanForPeripherals(withServices: nil)
        case .unknown, .resetting: break
        default:
            log("FAIL Bluetooth state \(manager.state.rawValue)")
            exit(1)
        }
    }

    func centralManager(_ manager: CBCentralManager, didDiscover peripheral: CBPeripheral,
                        advertisementData: [String: Any], rssi: NSNumber) {
        let name = advertisementData[CBAdvertisementDataLocalNameKey] as? String
        let data = advertisementData[CBAdvertisementDataManufacturerDataKey] as? Data
        guard let label = discoveryLabel(name: name, manufacturerData: data),
              seen.insert(peripheral.identifier).inserted else { return }
        log("BOARD \(label) peripheral=\(peripheral.identifier) RSSI=\(rssi)")
    }
}

private final class Transfer: NSObject, CBCentralManagerDelegate, CBPeripheralDelegate {
    private let options: Options
    private let manifest: Data
    private var selection: TargetSelection
    private var reportedPeers: Set<UUID> = []
    private var central: CBCentralManager!
    private var peer: CBPeripheral?
    private var channel: CBCharacteristic?
    private var transfer = TransferState()
    private var chunk = 0
    private var largestDataWrite = 0
    private var writes = 0
    private var segmentStart: TimeInterval?
    private var firstData: TimeInterval?
    private var activeUploadTime: TimeInterval = 0
    private var finishStart: TimeInterval?
    private var lastActivity = ProcessInfo.processInfo.systemUptime

    private var now: TimeInterval { ProcessInfo.processInfo.systemUptime }

    init(_ options: Options) {
        self.options = options
        selection = TargetSelection(deviceID: options.deviceID, name: options.name)
        manifest = le(UInt32(options.image.count)) + le(crc32(options.image))
    }

    func start() {
        central = CBCentralManager(delegate: self, queue: .main)
    }

    func checkTimeout() {
        if case .holding(let deadline) = transfer.phase {
            if now >= deadline { finishUpload() }
            return
        }
        guard now - lastActivity > 35 else { return }
        let reason = "timed out in \(transfer.phase)"
        if case .disconnecting = transfer.phase { fail(reason) }
        disconnectToRecover(reason)
    }

    private func fail(_ reason: String) -> Never {
        log("FAIL deviceID=\(options.deviceID.hex) acknowledged=\(transfer.acknowledged) writes=\(writes) \(reason)")
        exit(1)
    }

    func centralManagerDidUpdateState(_ manager: CBCentralManager) {
        switch manager.state {
        case .poweredOn: manager.scanForPeripherals(withServices: nil)
        case .unknown, .resetting: break
        default: fail("Bluetooth state \(manager.state.rawValue)")
        }
    }

    func centralManager(_ manager: CBCentralManager, didDiscover peripheral: CBPeripheral,
                        advertisementData: [String: Any], rssi: NSNumber) {
        guard peer == nil else { return }
        let name = advertisementData[CBAdvertisementDataLocalNameKey] as? String
        let id = DeviceID(manufacturerData: advertisementData[CBAdvertisementDataManufacturerDataKey] as? Data)
        guard selection.accept(deviceID: id, name: name, peripheral: peripheral.identifier) else {
            if name == options.name, reportedPeers.insert(peripheral.identifier).inserted {
                log("SKIP name=\(options.name) deviceID=\(id?.hex ?? "missing") peripheral=\(peripheral.identifier)")
            }
            return
        }
        peer = peripheral
        lastActivity = now
        peripheral.delegate = self
        manager.stopScan()
        log("FOUND \(peripheral.identifier) deviceID=\(options.deviceID.hex) RSSI=\(rssi)")
        manager.connect(peripheral)
    }

    func centralManager(_ manager: CBCentralManager, didConnect peripheral: CBPeripheral) {
        guard peer === peripheral, case .opening = transfer.phase else { return }
        lastActivity = now
        peripheral.discoverServices([otaService])
    }

    func centralManager(_ manager: CBCentralManager, didFailToConnect peripheral: CBPeripheral, error: Error?) {
        guard peer === peripheral else { return }
        let reason = "connect \(String(describing: error))"
        if let error, !isLinkFailure(error) { fail(reason) }
        reconnect(reason)
    }

    func centralManager(_ manager: CBCentralManager, didDisconnectPeripheral peripheral: CBPeripheral,
                        error: Error?) {
        guard peer === peripheral else { return }
        reconnect("disconnected in \(transfer.phase) \(String(describing: error))")
    }

    private func disconnectToRecover(_ reason: String, planned: Bool = false) {
        guard let next = transfer.nextRecovery, let peer else { fail(reason) }
        transfer.phase = .disconnecting(next, planned: planned)
        lastActivity = now
        if !planned { log("RECOVER \(reason)") }
        // The disconnect callback marks the end of this peripheral delegate's old requests.
        if peer.state != .disconnected {
            central.cancelPeripheralConnection(peer)
        }
    }

    private func reconnect(_ reason: String) {
        if let start = segmentStart { activeUploadTime += now - start }
        segmentStart = nil
        let planned: Bool
        if case .disconnecting(_, let expected) = transfer.phase { planned = expected } else { planned = false }
        guard let next = transfer.reconnect() else { fail(reason) }
        if case .resume(let offset) = next {
            log("DISCONNECTED acknowledged=\(transfer.acknowledged) resumeOffset=\(offset) planned=\(planned)")
        } else {
            log("DISCONNECTED acknowledged=\(transfer.acknowledged) replay=FINISH attempt=\(transfer.reconnects)")
        }
        peer?.delegate = nil
        peer = nil
        channel = nil
        lastActivity = now
        central.scanForPeripherals(withServices: nil)
    }

    func peripheral(_ peripheral: CBPeripheral, didDiscoverServices error: Error?) {
        guard peer === peripheral, case .opening = transfer.phase else { return }
        if let error {
            discoveryFailure(error)
            return
        }
        guard let service = peripheral.services?.first(where: { $0.uuid == otaService }) else { fail("missing OTA service") }
        lastActivity = now
        peripheral.discoverCharacteristics([otaValue], for: service)
    }

    func peripheral(_ peripheral: CBPeripheral, didDiscoverCharacteristicsFor service: CBService, error: Error?) {
        guard peer === peripheral, case .opening(let first) = transfer.phase else { return }
        if let error {
            discoveryFailure(error)
            return
        }
        guard let value = service.characteristics?.first(where: {
            $0.uuid == otaValue && $0.properties.contains(.write)
        }) else { fail("missing OTA write characteristic") }
        channel = value
        let withResponse = peripheral.maximumWriteValueLength(for: .withResponse)
        let withoutResponse = peripheral.maximumWriteValueLength(for: .withoutResponse)
        chunk = payloadSize(withResponse: withResponse, withoutResponse: withoutResponse, cap: options.cap)
        guard chunk > 0, withResponse >= 13 else { fail("ATT MTU is too small") }
        log("WRITE_LIMIT withResponse=\(withResponse) withoutResponse=\(withoutResponse) data=\(chunk)")
        switch first {
        case .begin: send(.begin, Data([1]) + manifest)
        case .resume(let offset): sendResume(offset)
        case .replayFinish: send(.replayFinish, Data([3]))
        case .data, .finish: fail("unexpected first request \(first)")
        }
    }

    private func discoveryFailure(_ error: Error) {
        let reason = "OTA discovery \(error)"
        guard isLinkFailure(error) else { fail(reason) }
        disconnectToRecover(reason)
    }

    private func sendResume(_ offset: Int) {
        send(.resume(offset), Data([4]) + manifest + le(UInt32(offset)))
    }

    private func send(_ next: Request, _ value: Data) {
        guard let peer, let channel else { fail("no OTA connection") }
        transfer.phase = .awaiting(next)
        lastActivity = now
        peer.writeValue(value, for: channel, type: .withResponse)
    }

    func peripheral(_ peripheral: CBPeripheral, didWriteValueFor value: CBCharacteristic, error: Error?) {
        guard peer === peripheral, channel === value, let pending = transfer.pendingWrite else { return }
        if let error {
            let reason = "write \(pending) \(error)"
            switch writeFailure(error, for: pending, acknowledged: transfer.acknowledged) {
            case .reconnect: disconnectToRecover(reason)
            case .resume(let offset):
                log("FINISH_REPLAY_REJECTED resumeOffset=\(offset)")
                sendResume(offset)
            case .fail: fail(reason)
            }
            return
        }
        lastActivity = now
        switch pending {
        case .begin: break
        case .resume(let offset):
            log("RESUME_ACK offset=\(offset)")
        case .data(let end):
            if end / sectorSize > transfer.acknowledged / sectorSize { log("ACK_PROGRESS \(end)/\(options.image.count)") }
        case .finish, .replayFinish:
            let end = now
            log(String(format: "FINISH_OK seconds=%.3f", end - (finishStart ?? end)))
            exit(0)
        }

        transfer.acknowledge(pending)
        let acknowledged = transfer.acknowledged
        if acknowledged == options.image.count {
            uploadFinished()
        } else if transfer.reconnects == 0, let after = options.disconnectAfter, acknowledged >= after {
            log("REQUEST_DISCONNECT acknowledged=\(acknowledged)")
            disconnectToRecover("planned disconnect", planned: true)
        } else {
            sendData()
        }
    }

    private func sendData() {
        let start = now
        if firstData == nil { firstData = start }
        if segmentStart == nil { segmentStart = start }
        let acknowledged = transfer.acknowledged
        let end = min(options.image.count, acknowledged + chunk)
        writes += 1
        largestDataWrite = max(largestDataWrite, end - acknowledged)
        send(.data(end), Data([2]) + le(UInt32(acknowledged)) + options.image[acknowledged..<end])
    }

    private func uploadFinished() {
        let end = now
        if let start = segmentStart { activeUploadTime += end - start }
        segmentStart = nil
        log(String(format: "UPLOAD_COMPLETE bytes=%d writes=%d maxData=%d resumes=%d activeSeconds=%.3f wallSeconds=%.3f",
                   transfer.acknowledged, writes, largestDataWrite, transfer.reconnects, activeUploadTime, end - (firstData ?? end)))
        if options.holdAfterUpload == 0 || finishStart != nil {
            finishUpload()
        } else {
            transfer.phase = .holding(until: now + TimeInterval(options.holdAfterUpload))
        }
    }

    private func finishUpload() {
        if options.uploadOnly { exit(0) }
        if finishStart == nil { finishStart = now }
        send(.finish, Data([3]))
    }
}

#if BLE_OTA_TESTS
precondition(payloadSize(withResponse: 512, withoutResponse: 20, cap: 239) == 15)
precondition(payloadSize(withResponse: 512, withoutResponse: 244, cap: 239) == 239)
precondition(payloadSize(withResponse: 100, withoutResponse: 244, cap: 239) == 95)
precondition(payloadSize(withResponse: 512, withoutResponse: 244, cap: 15) == 15)
precondition(payloadSize(withResponse: 5, withoutResponse: 5, cap: 239) == 0)
precondition(resumeOffset(4_541) == 4_096)
precondition(resumeOffset(4_095) == 0)
precondition(crc32(Data("123456789".utf8)) == 0xcbf43926)

private let board = DeviceID(hex: "00112233445566FE")!
let boardAdvertisement = Data([0xff, 0xff, 0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0xfe])
private let otherBoard = DeviceID(hex: "00112233445566ff")!
precondition(board.hex == "00112233445566fe")
precondition(discoveryLabel(name: "FR26-MAIN", manufacturerData: nil) == "name=FR26-MAIN")
precondition(discoveryLabel(name: "FR29-XN01", manufacturerData: boardAdvertisement) == "name=FR29-XN01 deviceID=00112233445566fe")
precondition(discoveryLabel(name: "FR29-RTOS", manufacturerData: nil) == nil)
precondition(discoveryLabel(name: "unrelated", manufacturerData: boardAdvertisement) == nil)
precondition(DeviceID(manufacturerData: boardAdvertisement) == board)
precondition(DeviceID(manufacturerData: boardAdvertisement + Data([1])) == nil)
precondition(DeviceID(manufacturerData: Data([0x00]) + boardAdvertisement.dropFirst()) == nil)
precondition(DeviceID(manufacturerData: Data(repeating: 0xff, count: 10)) == nil)
precondition(DeviceID(manufacturerData: Data([0xff, 0xff]) + Data(repeating: 0, count: 8)) == nil)
precondition(DeviceID(hex: "00112233445566") == nil)
precondition(DeviceID(hex: "+123456789abcdef") == nil)
precondition(DeviceID(hex: "0000000000000000") == nil)
precondition(DeviceID(hex: "FFFFFFFFFFFFFFFF") == nil)

let selectedPeer = UUID()
let differentPeer = UUID()
private var selection = TargetSelection(deviceID: board, name: "FR29-XN01")
precondition(!selection.accept(deviceID: otherBoard, name: "FR29-XN01", peripheral: differentPeer))
precondition(!selection.accept(deviceID: nil, name: "FR29-XN01", peripheral: differentPeer))
precondition(!selection.accept(deviceID: board, name: "FR29-RTOS", peripheral: selectedPeer))
precondition(selection.accept(deviceID: board, name: "FR29-XN01", peripheral: selectedPeer))
precondition(!selection.accept(deviceID: board, name: "FR29-XN01", peripheral: differentPeer))
precondition(!selection.accept(deviceID: otherBoard, name: "FR29-XN01", peripheral: selectedPeer))
precondition(selection.accept(deviceID: board, name: "FR29-XN01", peripheral: selectedPeer))

private var session = TransferState()
precondition(session.reconnect() == nil)
session.phase = .awaiting(.begin)
precondition(session.reconnect() == nil)
session.acknowledge(.data(4_541))
session.phase = .awaiting(.data(4_780))
precondition(session.nextRecovery == .resume(4_096))
session.phase = .disconnecting(.resume(4_096), planned: true)
precondition(session.pendingWrite == nil)
precondition(session.reconnect() == .resume(4_096))
precondition(session.phase == .opening(.resume(4_096)))
session.acknowledge(.resume(4_096))
precondition(session.acknowledged == 4_096)

let rejected = NSError(domain: CBATTErrorDomain, code: 0x13)
let deadline = NSError(domain: CBATTErrorDomain, code: CBATTError.Code.insufficientResources.rawValue)
let unauthorized = NSError(domain: CBATTErrorDomain, code: CBATTError.Code.insufficientAuthorization.rawValue)
let disconnected = NSError(domain: CBErrorDomain, code: CBError.Code.peripheralDisconnected.rawValue)
precondition(writeFailure(rejected, for: .finish, acknowledged: 7_168) == .fail)
precondition(writeFailure(rejected, for: .replayFinish, acknowledged: 7_168) == .resume(4_096))
precondition(writeFailure(unauthorized, for: .replayFinish, acknowledged: 7_168) == .fail)
precondition(writeFailure(disconnected, for: .finish, acknowledged: 7_168) == .reconnect)
precondition(writeFailure(disconnected, for: .replayFinish, acknowledged: 7_168) == .reconnect)
precondition(writeFailure(disconnected, for: .data(4_541), acknowledged: 4_300) == .reconnect)
precondition(writeFailure(NSError(domain: CBErrorDomain, code: 0x13), for: .replayFinish, acknowledged: 7_168) == .fail)
precondition(writeFailure(deadline, for: .data(4_541), acknowledged: 4_300) == .reconnect)
precondition(writeFailure(deadline, for: .finish, acknowledged: 7_168) == .reconnect)
precondition(writeFailure(deadline, for: .replayFinish, acknowledged: 7_168) == .reconnect)
precondition(writeFailure(deadline, for: .begin, acknowledged: 0) == .fail)
precondition(writeFailure(deadline, for: .resume(4_096), acknowledged: 4_300) == .fail)
precondition(writeFailure(NSError(domain: CBErrorDomain, code: 0x11), for: .replayFinish, acknowledged: 7_168) == .fail)

session = TransferState()
session.acknowledge(.data(7_168))
session.phase = .holding(until: 100)
precondition(session.nextRecovery == .resume(4_096))
session.phase = .awaiting(.finish)
precondition(session.nextRecovery == .replayFinish)
session.phase = .disconnecting(.replayFinish, planned: false)
precondition(session.pendingWrite == nil) // A late FINISH callback is ignored during timeout recovery.
precondition(session.reconnect() == .replayFinish)
precondition(session.phase == .opening(.replayFinish))
precondition(session.reconnect() == .replayFinish) // failed reconnect before sending FINISH
session.phase = .awaiting(.replayFinish)
precondition(session.reconnect() == .replayFinish)
session.phase = .awaiting(.replayFinish)
precondition(session.reconnect() == nil)
precondition(session.acknowledged == 7_168)
print("BLE OTA client tests passed")
#else
private let args = Array(CommandLine.arguments.dropFirst())
if args == ["--list"] {
    BoardDiscovery().run()
    exit(0)
}
guard let options = Options(args) else {
    log("Usage: ble_ota --list")
    log("       ble_ota <advertised-name> <raw-image> --device-id <16 hex characters> [--max-data 1...239] [--disconnect-after bytes] [--hold-after-upload seconds] [--upload-only]")
    exit(2)
}
private let transfer = Transfer(options)
transfer.start()
let timer = Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { _ in transfer.checkTimeout() }
RunLoop.main.run()
#endif
