import CoreBluetooth
import CryptoKit
import Darwin
import Foundation

private let otaService = CBUUID(string: "2f8029e0-7ff7-48b0-a64e-d6ebc735b251")
private let otaValue = CBUUID(string: "2f8029e1-7ff7-48b0-a64e-d6ebc735b251")
private let dpTargetValue = CBUUID(string: "2f8029e2-7ff7-48b0-a64e-d6ebc735b251")
private let dpName = "FR29DP-O"
private let dpHardwareClass = "MoteFR8029DP-EV1".utf8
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

private struct ProofUpload {
    enum Pass: UInt8 { case offer = 5, replay = 6 }
    let envelope: Data
    private(set) var pass = Pass.offer
    private(set) var offset = 0
    private(set) var interruptions = 0

    init?(envelope: Data, image: Data) {
        guard envelope.count == 136, envelope.prefix(4) == Data("MFU1".utf8),
              let length = UInt32(exactly: image.count),
              envelope[32..<40] == le(length) + le(crc32(image)),
              envelope[40..<72] == Data(SHA256.hash(data: image)) else { return nil }
        self.envelope = envelope
    }

    var offerSent: Bool { pass == .offer && offset == envelope.count }

    mutating func nextFragment() -> Data? {
        guard offset < envelope.count else { return nil }
        let end = min(offset + 18, envelope.count)
        let frame = Data([pass.rawValue, UInt8(offset)]) + envelope[offset..<end]
        offset = end
        return frame
    }

    // An expected offer disconnect is separate from transfer recovery.
    mutating func disconnected() -> Bool {
        if offerSent {
            pass = .replay
        } else {
            interruptions += 1
        }
        resetConnection()
        return interruptions <= 3
    }

    #if BLE_OTA_FAULTS
    mutating func startReplay() { pass = .replay; offset = 0 }
    #endif
    mutating func resetConnection() { offset = 0 }
}

private struct DpTargetInfo: Equatable {
    let layout: UInt16
    let runtime: UInt8
    let role: UInt8
    let runningSlot: UInt8
    let sequence: UInt32

    init?(_ data: Data) {
        let bytes = Array(data)
        guard bytes.count == 10, bytes[0] == 1,
              (1...2).contains(bytes[3]), (1...2).contains(bytes[4]),
              (1...2).contains(bytes[5]) else { return nil }
        layout = UInt16(bytes[1]) | UInt16(bytes[2]) << 8
        runtime = bytes[3]
        role = bytes[4]
        runningSlot = bytes[5]
        sequence = Self.readSequence(bytes[6...9])
        guard layout != 0, sequence != 0 else { return nil }
    }

    init?(manifest: Data) {
        let body = Array(manifest)
        guard body.count == 72, body.prefix(4).elementsEqual("MFU1".utf8),
              body[4..<20].elementsEqual(dpHardwareClass),
              body[25..<28].allSatisfy({ $0 == 0 }) else { return nil }
        // The manifest's target slot becomes the running slot after confirmation.
        self.init(Data([1]) + Data(body[20..<25]) + Data(body[28..<32]))
    }

    private static func readSequence(_ bytes: ArraySlice<UInt8>) -> UInt32 {
        bytes.enumerated().reduce(0) { $0 | (UInt32($1.element) << ($1.offset * 8)) }
    }

    private var targetSlot: UInt8 { runningSlot == 1 ? 2 : 1 }

    var label: String {
        let from = runningSlot == 1 ? "A" : "B"
        let to = targetSlot == 1 ? "A" : "B"
        let execution = runtime == 1 ? "bare" : "freertos"
        let profile = role == 1 ? "peripheral" : "dual"
        return "layout=\(layout) runtime=\(execution) role=\(profile) runningSlot=\(from) targetSlot=\(to) release=\(sequence)"
    }

    // The staged role may change. Runtime and partition layout must match the
    // confirmed slot; board-side signature verification remains authoritative.
    func rejection(for proof: ProofUpload) -> String? {
        let body = Array(proof.envelope.prefix(72))
        guard body[4..<20].elementsEqual(dpHardwareClass) else { return "hardware class" }
        guard UInt16(body[20]) | UInt16(body[21]) << 8 == layout else { return "layout" }
        guard body[22] == runtime else { return "runtime" }
        guard (1...2).contains(body[23]), body[25..<28].allSatisfy({ $0 == 0 }) else { return "manifest fields" }
        guard body[24] == targetSlot else { return "inactive slot" }
        guard Self.readSequence(body[28...31]) > sequence else { return "release sequence" }
        return nil
    }
}

#if BLE_OTA_FAULTS
// Signed rejection probes never FINISH. Pinned tests use a separate explicit mode.
private struct ProbeStep {
    enum Result { case ack, drain, deny, stop }
    let value: Data
    let result: Result
}

private enum PinnedTrial: String {
    case oversized, wrongSlot, early, flip, partial, stale, full

    // The caller supplied the original A payload. Keep the approved CRC and
    // length when corrupting DATA. Only full uses the normal recovery machine.
    func steps(image: Data, manifest: Data, chunk: Int) -> [ProbeStep] {
        let begin = Data([1]) + manifest
        switch self {
        case .full: return []
        case .stale: return [.init(value: Data([4]) + manifest + le(4096), result: .deny)]
        case .oversized:
            return [.init(value: Data([1]) + le(221185) + manifest.suffix(4), result: .deny)]
        default: break
        }
        var bytes = image
        if self == .wrongSlot { bytes.replaceSubrange(4..<8, with: le(0x10042141)) }
        if self == .flip { bytes[4100] ^= 1 }
        let size = self == .flip ? image.count : (self == .wrongSlot ? 256 : 4500)
        var frames = [ProbeStep(value: begin, result: .ack)]
        for offset in stride(from: 0, to: size, by: chunk) {
            let end = min(offset + chunk, size)
            let value = Data([2]) + le(UInt32(offset)) + bytes[offset..<end]
            let last: ProbeStep.Result = self == .wrongSlot ? .deny : (self == .partial ? .stop : .ack)
            frames.append(.init(value: value, result: end == size ? last : .ack))
        }
        if self == .early || self == .flip { frames.append(.init(value: Data([3]), result: .deny)) }
        return frames
    }
}

private enum Probe: String {
    case badSignature, rejectProof, checkpoint, skipReplay, changedReplay, unaligned, resume

    func steps(_ proof: ProofUpload, image: Data, chunk: Int) -> [ProbeStep] {
        var steps = [ProbeStep]()
        func append(_ value: Data, _ result: ProbeStep.Result = .ack) {
            steps.append(ProbeStep(value: value, result: result))
        }
        func data(from start: Int, to end: Int) {
            for offset in stride(from: start, to: end, by: chunk) {
                let limit = min(offset + chunk, end)
                append(Data([2]) + le(UInt32(offset)) + image[offset..<limit], limit == end ? .stop : .ack)
            }
        }
        let manifest = proof.envelope[32..<40]
        let resume = Data([4]) + manifest
        if self == .skipReplay {
            append(resume + le(UInt32(sectorSize)), .deny)
            return steps
        }

        var signed = proof
        let offer = self == .checkpoint || self == .badSignature || self == .rejectProof
        if offer {
            while var frame = signed.nextFragment() {
                if signed.offerSent && self == .badSignature { frame[frame.count - 1] ^= 1 }
                append(frame, signed.offerSent ? .drain : .ack)
            }
        }
        signed.startReplay()
        let denyReplay = self == .badSignature || self == .rejectProof || self == .changedReplay
        while var frame = signed.nextFragment() {
            let last = signed.offset == signed.envelope.count
            if last && (self == .badSignature || self == .changedReplay) { frame[frame.count - 1] ^= 1 }
            append(frame, last && denyReplay ? .deny : .ack)
        }
        switch self {
        case .checkpoint:
            append(Data([1]) + manifest)
            data(from: 0, to: 4500)
        case .unaligned:
            append(resume + le(UInt32(sectorSize + 1)), .deny)
        case .resume:
            append(resume + le(UInt32(sectorSize)))
            data(from: sectorSize, to: sectorSize + 256)
        default: break
        }
        return steps
    }
}

private func isDenial(_ error: Error?) -> Bool {
    guard let error = error as NSError? else { return false }
    return error.domain == CBATTErrorDomain && error.code == 0x13
}
#endif

private struct Options {
    enum Mode {
        case upload
        case inspectTarget
        case verifyInstalled(DpTargetInfo)
    }

    let name: String
    let image: Data
    let deviceID: DeviceID
    let mode: Mode
    var cap = maxDataInLongPacket
    var disconnectAfter: Int?
    var holdAfterUpload = 0
    var uploadOnly = false
    #if BLE_OTA_FAULTS
    var probe: Probe?
    var pinned: PinnedTrial?
    var transcript: Bool { probe != nil || (pinned != nil && pinned != .full) }
    #endif
    var signedProof: ProofUpload?

    var readsTargetOnly: Bool {
        if case .upload = mode { return false }
        return true
    }

    init?(_ args: [String]) {
        guard args.count >= 2, !args[0].isEmpty else { return nil }
        name = args[0]
        let bytes: Data
        let optionStart: Int
        switch args[1] {
        case "--inspect-target":
            guard name == dpName, args.count == 4, args[2] == "--device-id" else { return nil }
            mode = .inspectTarget
            bytes = Data()
            optionStart = 2
        case "--verify-installed":
            guard name == dpName, args.count == 5, args[3] == "--device-id",
                  let file = try? Data(contentsOf: URL(fileURLWithPath: args[2])),
                  let expected = DpTargetInfo(manifest: file) else { return nil }
            mode = .verifyInstalled(expected)
            bytes = Data()
            optionStart = 3
        default:
            guard let image = try? Data(contentsOf: URL(fileURLWithPath: args[1])),
                  !image.isEmpty, UInt32(exactly: image.count) != nil else { return nil }
            mode = .upload
            bytes = image
            optionStart = 2
        }
        image = bytes
        var requestedDevice: DeviceID?
        var rest = args.dropFirst(optionStart)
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
            #if BLE_OTA_FAULTS
            if flag == "--pinned-ba" || flag == "--pinned-ab" {
                guard pinned == nil, let trial = PinnedTrial(rawValue: arg) else { return nil }
                let toB = flag == "--pinned-ab"
                guard bytes.count == 221184, !toB || [.partial, .stale, .full].contains(trial) else { return nil }
                let entry = bytes[4..<8].reversed().reduce(UInt32(0)) { ($0 << 8) | UInt32($1) }
                let base: UInt32 = toB ? 0x10042000 : 0x10006000
                guard entry & 1 == 1, entry >= base + 320, entry < base + 221184 else { return nil }
                pinned = trial
                continue
            }
            if flag == "--probe" {
                guard probe == nil, let value = Probe(rawValue: arg) else { return nil }
                probe = value
                continue
            }
            #endif
            if flag == "--signed-proof" {
                guard signedProof == nil, let envelope = try? Data(contentsOf: URL(fileURLWithPath: arg)),
                      let proof = ProofUpload(envelope: envelope, image: image) else { return nil }
                signedProof = proof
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
        #if BLE_OTA_FAULTS
        if case .upload = mode {
            guard ["FR29-XN01", "FR29-RTOS"].contains(name), disconnectAfter == nil,
                  !uploadOnly, holdAfterUpload == 0 else { return nil }
            if let pinned {
                guard probe == nil, signedProof == nil else { return nil }
                if pinned == .full { disconnectAfter = 65536 }
            } else {
                guard probe != nil, signedProof != nil, image.count >= 4500 else { return nil }
            }
        }
        #endif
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
    guard let name, name == "FR29-XN01" || name == "FR29-RTOS" || name == dpName,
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
    private var targetQuery: CBCharacteristic?
    private var targetChecked = false
    private var transfer = TransferState()
    private var proof: ProofUpload?
    private var chunk = 0
    private var largestDataWrite = 0
    private var writes = 0
    private var segmentStart: TimeInterval?
    private var firstData: TimeInterval?
    private var activeUploadTime: TimeInterval = 0
    private var finishStart: TimeInterval?
    private var lastActivity = ProcessInfo.processInfo.systemUptime

    private var now: TimeInterval { ProcessInfo.processInfo.systemUptime }
    private var shouldReadTarget: Bool {
        options.readsTargetOnly || (options.name == dpName && proof != nil && !targetChecked)
    }

    init(_ options: Options) {
        self.options = options
        proof = options.signedProof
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
        #if BLE_OTA_FAULTS
        if options.transcript {
            if waitingForDrain {
                waitingForDrain = false
                log("PROBE_OFFER_DRAINED")
                rescan()
                return
            }
            guard steps.isEmpty, probeStopping else { fail("unexpected probe disconnect") }
            log("PROBE_DISCONNECTED")
            exit(0)
        }
        #endif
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
        #if BLE_OTA_FAULTS
        if options.transcript { fail(reason) }
        #endif
        if let start = segmentStart { activeUploadTime += now - start }
        segmentStart = nil
        if case .opening = transfer.phase, var signed = proof {
            let expected = signed.offerSent
            guard signed.disconnected() else { fail(reason) }
            proof = signed
            log(expected ? "RELEASE_OFFER_DRAINED" : "RELEASE_RECONNECT attempt=\(signed.interruptions)")
            rescan()
            return
        }
        proof?.resetConnection()
        let planned: Bool
        if case .disconnecting(_, let expected) = transfer.phase { planned = expected } else { planned = false }
        guard let next = transfer.reconnect() else { fail(reason) }
        if case .resume(let offset) = next {
            log("DISCONNECTED acknowledged=\(transfer.acknowledged) resumeOffset=\(offset) planned=\(planned)")
        } else {
            log("DISCONNECTED acknowledged=\(transfer.acknowledged) replay=FINISH attempt=\(transfer.reconnects)")
        }
        rescan()
    }

    private func rescan() {
        peer?.delegate = nil
        peer = nil
        channel = nil
        targetQuery = nil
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
        var values = options.readsTargetOnly ? [] : [otaValue]
        if shouldReadTarget { values.append(dpTargetValue) }
        peripheral.discoverCharacteristics(values, for: service)
    }

    func peripheral(_ peripheral: CBPeripheral, didDiscoverCharacteristicsFor service: CBService, error: Error?) {
        guard peer === peripheral, case .opening(let first) = transfer.phase else { return }
        if let error {
            discoveryFailure(error)
            return
        }
        if !options.readsTargetOnly {
            guard let value = service.characteristics?.first(where: {
                $0.uuid == otaValue && $0.properties.contains(.write)
            }) else { fail("missing OTA write characteristic") }
            channel = value
        }
        if shouldReadTarget {
            if let target = service.characteristics?.first(where: { $0.uuid == dpTargetValue }) {
                guard target.properties.contains(.read) else { fail("OTA target characteristic is unreadable") }
                targetQuery = target
                lastActivity = now
                peripheral.readValue(for: target)
                return
            }
            guard !options.readsTargetOnly else { fail("legacy firmware has no OTA target characteristic") }
            targetChecked = true
            log("OTA_TARGET unavailable on legacy firmware; board will validate package")
        }
        beginConnection(peripheral, first: first)
    }

    func peripheral(_ peripheral: CBPeripheral, didUpdateValueFor characteristic: CBCharacteristic, error: Error?) {
        guard peer === peripheral, targetQuery === characteristic,
              case .opening(let first) = transfer.phase else { return }
        if let error {
            if isLinkFailure(error) {
                if peripheral.state != .disconnected { central.cancelPeripheralConnection(peripheral) }
                return
            }
            fail("OTA target read \(error)")
        }
        guard let bytes = characteristic.value, let info = DpTargetInfo(bytes) else { fail("invalid OTA target status") }
        targetQuery = nil
        targetChecked = true
        log("OTA_TARGET \(info.label)")
        if options.readsTargetOnly {
            if case .verifyInstalled(let expected) = options.mode {
                guard info == expected else { fail("installed image mismatch expected \(expected.label)") }
                log("INSTALLED_OK deviceID=\(options.deviceID.hex) \(info.label)")
            }
            central.cancelPeripheralConnection(peripheral)
            exit(0)
        }
        if let proof, let reason = info.rejection(for: proof) { fail("package mismatch: \(reason)") }
        beginConnection(peripheral, first: first)
    }

    #if BLE_OTA_FAULTS
    private var steps = ArraySlice<ProbeStep>()
    private var waitingForDrain = false
    private var probeStopping = false

    private func sendStep() {
        guard let peer, let channel, let step = steps.first, step.value.count <= chunk + dataHeaderSize,
              !waitingForDrain else { fail("invalid probe step or smaller negotiated write limit") }
        lastActivity = now
        log("PROBE_TX op=\(step.value[0]) bytes=\(step.value.count) expect=\(step.result)")
        peer.writeValue(step.value, for: channel, type: .withResponse)
    }

    private func probeReply(_ error: Error?) {
        guard !waitingForDrain, let step = steps.popFirst() else { fail("unexpected callback") }
        if step.result == .deny {
            guard steps.isEmpty, let error else { fail("expected rejection, got success") }
            if isDenial(error) {
                log("PROBE_DENIED ATT=0x13")
                exit(0)
            }
            let ns = error as NSError
            log("PROBE_INCONCLUSIVE domain=\(ns.domain) code=\(ns.code)")
            exit(3)
        }
        if let error { fail("unexpected probe write error \(error)") }
        switch step.result {
        case .drain:
            waitingForDrain = true
            lastActivity = now
        case .ack: sendStep()
        case .stop:
            guard steps.isEmpty, let peer else { fail("unexpected probe stop") }
            probeStopping = true
            log("PROBE_DATA_ACK end=\(options.probe == .checkpoint || options.pinned == .partial ? 4500 : sectorSize + 256)")
            central.cancelPeripheralConnection(peer)
        case .deny: fail("unexpected probe result")
        }
    }
    #endif

    private func beginConnection(_ peripheral: CBPeripheral, first: Request) {
        let withResponse = peripheral.maximumWriteValueLength(for: .withResponse)
        let withoutResponse = peripheral.maximumWriteValueLength(for: .withoutResponse)
        chunk = payloadSize(withResponse: withResponse, withoutResponse: withoutResponse, cap: options.cap)
        guard chunk > 0, withResponse >= 13 else { fail("ATT MTU is too small") }
        log("WRITE_LIMIT withResponse=\(withResponse) withoutResponse=\(withoutResponse) data=\(chunk)")
        #if BLE_OTA_FAULTS
        if let trial = options.pinned, trial != .full {
            steps = trial.steps(image: options.image, manifest: manifest, chunk: chunk)[...]
            sendStep()
            return
        }
        if let probe = options.probe, let signed = proof {
            if steps.isEmpty { steps = probe.steps(signed, image: options.image, chunk: chunk)[...] }
            sendStep()
            return
        }
        #endif
        if sendProofFragment() { return }
        sendFirst(first)
    }

    private func sendProofFragment() -> Bool {
        guard let value = proof?.nextFragment(), let peer, let channel else { return false }
        lastActivity = now
        peer.writeValue(value, for: channel, type: .withResponse)
        return true
    }

    private func sendFirst(_ first: Request) {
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
        #if BLE_OTA_FAULTS
        if options.pinned == .full { log("BENCH_WRITE op=\(value[0])") }
        #endif
        transfer.phase = .awaiting(next)
        lastActivity = now
        peer.writeValue(value, for: channel, type: .withResponse)
    }

    func peripheral(_ peripheral: CBPeripheral, didWriteValueFor value: CBCharacteristic, error: Error?) {
        guard peer === peripheral, channel === value else { return }
        #if BLE_OTA_FAULTS
        if options.transcript { probeReply(error); return }
        #endif
        if case .opening(let first) = transfer.phase, let signed = proof {
            if let error {
                if isLinkFailure(error) {
                    if peripheral.state != .disconnected { central.cancelPeripheralConnection(peripheral) }
                    return
                }
                fail("release proof rejected: \(error)")
            }
            lastActivity = now
            if !sendProofFragment() && signed.pass == .replay { sendFirst(first) }
            return
        }
        guard let pending = transfer.pendingWrite else { return }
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
            #if BLE_OTA_FAULTS
            if options.pinned == .full, case .finish = pending {
                log("BENCH_IGNORE_FINISH_CALLBACK")
                disconnectToRecover("discard first successful FINISH callback", planned: true)
                return
            }
            #endif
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

private let fixtureImage = Data(0..<32)
private var fixtureProof = Data("MFU1".utf8) + Data(repeating: 0, count: 132)
fixtureProof.replaceSubrange(32..<40, with: le(32) + le(crc32(fixtureImage)))
fixtureProof.replaceSubrange(40..<72, with: Data(SHA256.hash(data: fixtureImage)))
precondition(ProofUpload(envelope: fixtureProof, image: Data(1..<33)) == nil)
private var signed = ProofUpload(envelope: fixtureProof, image: fixtureImage)!
precondition(signed.nextFragment()!.prefix(2) == Data([5, 0]))
precondition(signed.disconnected() && signed.pass == .offer && signed.offset == 0)
for offset in stride(from: 0, to: 136, by: 18) {
    precondition(signed.nextFragment()!.prefix(2) == Data([5, UInt8(offset)]))
}
precondition(signed.offerSent && signed.nextFragment() == nil)
precondition(signed.disconnected() && signed.pass == .replay && signed.offset == 0)
precondition(signed.nextFragment()!.prefix(2) == Data([6, 0]))
precondition(signed.disconnected() && signed.pass == .replay && signed.offset == 0)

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
precondition(Options(["FR29DP-O", "--inspect-target", "--device-id", board.hex]) != nil)
precondition(Options(["FR29-XN01", "--inspect-target", "--device-id", board.hex]) == nil)
precondition(Options(["FR29DP-O", "--inspect-target", "--device-id", board.hex, "--upload-only"]) == nil)

private let selectionImage = Data([3, 1, 4])
private func selectionProof(runtime: UInt8 = 1, role: UInt8 = 2, slot: UInt8 = 2,
                            layout: UInt8 = 2, sequence: UInt32 = 18,
                            hardware: String = "MoteFR8029DP-EV1") -> ProofUpload {
    let envelope = Data("MFU1".utf8) + Data(hardware.utf8)
        + Data([layout, 0, runtime, role, slot, 0, 0, 0])
        + le(sequence) + le(UInt32(selectionImage.count)) + le(crc32(selectionImage))
        + Data(SHA256.hash(data: selectionImage)) + Data(repeating: 0, count: 64)
    return ProofUpload(envelope: envelope, image: selectionImage)!
}

private let activeA = Data([1, 2, 0, 1, 1, 1]) + le(17)
private let activeB = Data([1, 2, 0, 2, 2, 2]) + le(17)
private let bareA = DpTargetInfo(activeA)!
private let freertosB = DpTargetInfo(activeB)!
do {
    let path = FileManager.default.temporaryDirectory.appendingPathComponent("dp-target-\(UUID()).manifest")
    defer { try? FileManager.default.removeItem(at: path) }
    let body = Data(selectionProof().envelope.prefix(72))
    try body.write(to: path)
    let args = [dpName, "--verify-installed", path.path, "--device-id", board.hex]
    precondition(Options(args) != nil, "the installed-image check must accept a DP candidate manifest")
    if let options = Options(args), case .verifyInstalled(let expected) = options.mode {
        precondition(options.readsTargetOnly && options.image.isEmpty && options.signedProof == nil)
        precondition(DpTargetInfo(Data([1, 2, 0, 1, 2, 2]) + le(18)) == expected)
        // Still on the previous release, or any field of the installed identity differs.
        precondition(bareA != expected)
        precondition(DpTargetInfo(Data([1, 2, 0, 1, 2, 2]) + le(17)) != expected)
        for index in 1...5 where index != 2 {
            var reported = Data([1, 2, 0, 1, 2, 2]) + le(18)
            reported[index] = reported[index] == 1 ? 2 : 1
            precondition(DpTargetInfo(reported) != nil && DpTargetInfo(reported) != expected)
        }
    } else {
        preconditionFailure("expected a read-only installed-image check")
    }
    precondition(Options(["FR29-XN01"] + args.dropFirst()) == nil)
    precondition(Options(args + ["--upload-only"]) == nil)
    precondition(Options(Array(args.dropLast())) == nil)
    let invalidFields: [(Int, UInt8)] = [(0, 0), (4, 0), (20, 0), (22, 3), (23, 3), (24, 3), (26, 1), (28, 0)]
    for (index, value) in invalidFields {
        var invalid = body
        invalid[index] = value
        try invalid.write(to: path)
        precondition(Options(args) == nil, "invalid manifest byte \(index)")
    }
    try (body + Data(repeating: 0, count: 64)).write(to: path)
    precondition(Options(args) == nil)
}
private let profileValues: [UInt8] = [1, 2]
for runtime in profileValues {
    for role in profileValues {
        for slot in profileValues {
            let proof = selectionProof(runtime: runtime, role: role, slot: slot)
            let expected = DpTargetInfo(manifest: Data(proof.envelope.prefix(72)))
            precondition(expected != nil)
            precondition(DpTargetInfo(Data([1, 2, 0, runtime, role, slot]) + le(18)) == expected)
        }
    }
}
precondition(bareA.label == "layout=2 runtime=bare role=peripheral runningSlot=A targetSlot=B release=17")
precondition(freertosB.label == "layout=2 runtime=freertos role=dual runningSlot=B targetSlot=A release=17")
precondition(bareA.rejection(for: selectionProof()) == nil)
precondition(bareA.rejection(for: selectionProof(role: 1)) == nil)
precondition(freertosB.rejection(for: selectionProof(runtime: 2, role: 1, slot: 1)) == nil)
precondition(freertosB.rejection(for: selectionProof(runtime: 2, role: 2, slot: 1)) == nil)
precondition(bareA.rejection(for: selectionProof(runtime: 2)) == "runtime")
precondition(bareA.rejection(for: selectionProof(slot: 1)) == "inactive slot")
precondition(bareA.rejection(for: selectionProof(layout: 1)) == "layout")
precondition(bareA.rejection(for: selectionProof(role: 3)) == "manifest fields")
precondition(bareA.rejection(for: selectionProof(sequence: 17)) == "release sequence")
precondition(bareA.rejection(for: selectionProof(sequence: 16)) == "release sequence")
precondition(bareA.rejection(for: selectionProof(hardware: "MoteFR8029D0-EV1")) == "hardware class")
precondition(DpTargetInfo(activeA.dropLast()) == nil)
precondition(DpTargetInfo(Data([2]) + activeA.dropFirst()) == nil)
precondition(DpTargetInfo(activeA.prefix(6) + le(0)) == nil)
precondition(discoveryLabel(name: "FR26-MAIN", manufacturerData: nil) == "name=FR26-MAIN")
precondition(discoveryLabel(name: "FR29-XN01", manufacturerData: boardAdvertisement) == "name=FR29-XN01 deviceID=00112233445566fe")
precondition(discoveryLabel(name: "FR29DP-O", manufacturerData: boardAdvertisement) == "name=FR29DP-O deviceID=00112233445566fe")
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
#if BLE_OTA_FAULTS
private let testImage = Data(repeating: 0x42, count: 5000)
private var testEnvelope = fixtureProof
testEnvelope.replaceSubrange(32..<40, with: le(5000) + le(crc32(testImage)))
testEnvelope.replaceSubrange(40..<72, with: Data(SHA256.hash(data: testImage)))
private let testProof = ProofUpload(envelope: testEnvelope, image: testImage)!
do {
    let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: false)
    defer { try? FileManager.default.removeItem(at: dir) }
    let bin = dir.appendingPathComponent("image")
    let proof = dir.appendingPathComponent("proof")
    try testImage.write(to: bin)
    try testEnvelope.write(to: proof)
    let args = ["FR29-XN01", bin.path, "--device-id", board.hex, "--signed-proof", proof.path]
    let flag = ["--probe", "skipReplay"]
    precondition(Options(args + flag)?.probe == .skipReplay)
    precondition(Options(args) == nil)
    precondition(Options(args + flag + flag) == nil)
    precondition(Options(args + flag + ["--disconnect-after", "4096"]) == nil)
    precondition(Options([dpName] + Array(args.dropFirst()) + flag) == nil)
    precondition(Options(Array(args.dropLast(2)) + flag) == nil)
    let pinned = Array(args.dropLast(2)) + ["--pinned-ba", "full"]
    precondition(Options(pinned) == nil)
    var slot = Data(repeating: 0, count: 221184)
    slot.replaceSubrange(4..<8, with: le(0x10006141))
    try slot.write(to: bin)
    precondition(Options(pinned)?.disconnectAfter == 65536)
    precondition(Options(pinned + flag) == nil)
    let reverse = Array(args.dropLast(2)) + ["--pinned-ab"]
    precondition(Options(reverse + ["partial"]) == nil)
    var bSlot = slot
    bSlot.replaceSubrange(4..<8, with: le(0x10042141))
    try bSlot.write(to: bin)
    precondition(Options(pinned) == nil)
    precondition(Options(reverse + ["partial"])?.pinned == .partial)
    precondition(Options(reverse + ["stale"])?.pinned == .stale)
    precondition(Options(reverse + ["full"])?.disconnectAfter == 65536)
    precondition(Options(reverse + ["wrongSlot"]) == nil)
    precondition(Options(reverse + ["partial", "--pinned-ba", "full"]) == nil)
    bSlot.replaceSubrange(4..<8, with: le(0x10078001))
    try bSlot.write(to: bin)
    precondition(Options(reverse + ["full"]) == nil)
    for limit in [15, 239] {
        func trace(_ trial: PinnedTrial) -> [ProbeStep] {
            trial.steps(image: slot, manifest: le(221184) + le(0), chunk: limit)
        }
        precondition(trace(.oversized)[0].value == Data([1]) + le(221185) + le(0))
        precondition(trace(.stale)[0].value == Data([4]) + le(221184) + le(0) + le(4096))
        precondition(trace(.wrongSlot)[1].value[9..<13] == le(0x10042141))
        precondition(trace(.wrongSlot).last?.result == .deny)
        precondition(trace(.partial).last?.result == .stop)
        precondition(trace(.early).last?.value == Data([3]))
        let flipped = trace(.flip)
        var sent = Data()
        for frame in flipped.dropFirst().dropLast() { sent.append(frame.value.dropFirst(5)) }
        sent[4100] ^= 1
        precondition(sent == slot && flipped.last?.result == .deny)
    }
}

for limit in [15, 239] {
    func frames(_ probe: Probe) -> [ProbeStep] {
        probe.steps(testProof, image: testImage, chunk: limit)
    }
    let good = frames(.checkpoint)
    let bad = frames(.badSignature)
    precondition(good[7].result == .drain && good[8].value.first == 6)
    precondition(good[16].value.first == 1 && good.last!.result == .stop)
    precondition(good.dropFirst(17).map { $0.value.count - 5 }.reduce(0,+) == 4500)
    precondition(bad.count == 16 && bad.last!.result == .deny)
    for i in 0..<16 {
        var expected = good[i].value
        if i == 7 || i == 15 { expected[expected.count - 1] ^= 1 }
        precondition(bad[i].value == expected)
    }
    precondition(frames(.rejectProof).map(\.value) == good.prefix(16).map(\.value))
    let changed = frames(.changedReplay)
    precondition(changed.count == 8 && changed.last!.value == bad.last!.value && changed.last!.result == .deny)
    let missing = frames(.skipReplay)
    precondition(missing.count == 1 && missing[0].value.first == 4 && missing[0].result == .deny)
    let valid = frames(.resume)
    precondition(valid[8].value == missing[0].value && valid[8].value.suffix(4) == le(4096))
    precondition(valid[9].value.prefix(5) == Data([2]) + le(4096) && valid.last!.result == .stop)
    precondition(valid.dropFirst(9).map { $0.value.count - 5 }.reduce(0,+) == 256)
    let unaligned = frames(.unaligned)
    precondition(unaligned.count == 9 && unaligned[8].result == .deny && unaligned[8].value.suffix(4) == le(4097))
}
precondition(isDenial(NSError(domain: CBATTErrorDomain, code: 0x13)))
precondition(!isDenial(NSError(domain: CBErrorDomain, code: 0)))
precondition(!isDenial(NSError(domain: "CBInternalErrorDomain", code: 13)))
precondition(!isDenial(NSError(domain: CBATTErrorDomain, code: 0x11)))
precondition(!isDenial(nil))
print("BLE OTA fault injection tests passed")
#else
print("BLE OTA client tests passed")
#endif
#else
private let args = Array(CommandLine.arguments.dropFirst())
if args == ["--list"] {
    BoardDiscovery().run()
    exit(0)
}
guard let options = Options(args) else {
    #if BLE_OTA_FAULTS
    log("       ble_ota_probe FR29-XN01|FR29-RTOS FULL_SLOT_B --device-id HEX --pinned-ab partial|stale|full")
    log("       ble_ota_probe FR29-XN01|FR29-RTOS FULL_SLOT_A --device-id HEX --pinned-ba oversized|wrongSlot|early|flip|partial|stale|full")
    log("Usage: ble_ota_probe FR29-XN01|FR29-RTOS IMAGE --device-id HEX --signed-proof FILE --probe badSignature|rejectProof|checkpoint|skipReplay|changedReplay|unaligned|resume")
    #else
    log("Usage: ble_ota --list")
    log("       ble_ota FR29DP-O --inspect-target --device-id <16 hex characters>")
    log("       ble_ota FR29DP-O --verify-installed <firmware.manifest> --device-id <16 hex characters>")
    log("       ble_ota <advertised-name> <raw-image> --device-id <16 hex characters> [--max-data 1...239] [--disconnect-after bytes] [--signed-proof FILE] [--hold-after-upload seconds] [--upload-only]")
    #endif
    exit(2)
}
private let transfer = Transfer(options)
transfer.start()
let timer = Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { _ in transfer.checkTimeout() }
RunLoop.main.run()
#endif
