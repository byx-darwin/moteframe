// Mac central for the RUST-LINK, FR8029D and FR8029DP bench probes.
import Foundation
import CoreBluetooth

func emit(_ value: [String: Any]) {
    if let data = try? JSONSerialization.data(withJSONObject: value, options: [.sortedKeys]),
       let line = String(data: data, encoding: .utf8) {
        print(line)
        fflush(stdout)
    }
}

func hex(_ data: Data) -> String {
    data.map { String(format: "%02x", $0) }.joined()
}

struct WriteExchange {
    let request: Data
    let expectedReply: Data
    private(set) var writeAcknowledged = false
    private(set) var replyVerified = false

    var isVerified: Bool { writeAcknowledged && replyVerified }

    mutating func acknowledge() {
        writeAcknowledged = true
    }

    mutating func observe(_ bytes: Data) -> Bool {
        let matches = bytes == expectedReply
        if matches { replyVerified = true }
        return matches
    }
}

struct DpEchoRun {
    enum Notification {
        case matched, unexpected, duplicate
    }

    let runID: UInt64
    let writesPerRound: Int
    private var exchange: WriteExchange?
    private(set) var verified = 0
    private(set) var firstInRound = 1
    private(set) var sequence = 0
    private var counted = false
    private var writeStarted: UInt64 = 0
    private var firstWriteAt: UInt64?
    private var lastVerifiedAt: UInt64?
    private var maxExchangeUs: UInt64 = 0
    private var maxWriteGapNs: UInt64 = 0

    init(runID: UInt64, writesPerRound: Int) {
        self.runID = runID
        self.writesPerRound = writesPerRound
    }

    var isVerified: Bool { exchange?.isVerified == true }
    var roundComplete: Bool { verified - firstInRound + 1 == writesPerRound }

    func logFields(startedAt: UInt64, timestamp: UInt64) -> [String: Any] {
        [
            "run_id": String(format: "%016llx", runID),
            "elapsed_us": (timestamp - startedAt) / 1_000,
            "mac_uptime_ns": timestamp,
        ]
    }

    func roundLogFields(startedAt: UInt64) -> [String: Any]? {
        guard roundComplete, let first = firstWriteAt, let last = lastVerifiedAt else { return nil }
        return [
            "first_sequence": firstInRound,
            "last_sequence": sequence,
            "verified_writes": writesPerRound,
            "max_exchange_us": maxExchangeUs,
            "max_write_gap_ns": maxWriteGapNs,
            "echo_window_mac_uptime_ns": [first, last],
            "echo_window_elapsed_us": [(first - startedAt) / 1_000, (last - startedAt) / 1_000],
        ]
    }

    func packet(sequence: Int) -> Data {
        let number = UInt32(sequence)
        var bytes = Data("DPEC".utf8)
        withUnsafeBytes(of: runID.littleEndian) { bytes.append(contentsOf: $0) }
        withUnsafeBytes(of: number.littleEndian) { bytes.append(contentsOf: $0) }
        withUnsafeBytes(of: (~number).littleEndian) { bytes.append(contentsOf: $0) }
        return bytes
    }

    mutating func begin(at timestamp: UInt64) -> Data {
        if firstWriteAt != nil {
            maxWriteGapNs = max(maxWriteGapNs, timestamp - writeStarted)
        }
        writeStarted = timestamp
        if firstWriteAt == nil { firstWriteAt = timestamp }
        sequence = verified + 1
        let bytes = packet(sequence: sequence)
        exchange = WriteExchange(request: bytes, expectedReply: bytes)
        counted = false
        return bytes
    }

    mutating func acknowledge() {
        exchange?.acknowledge()
    }

    mutating func observe(_ bytes: Data) -> Notification {
        guard bytes == exchange?.expectedReply else { return .unexpected }
        guard exchange?.replyVerified == false else { return .duplicate }
        _ = exchange?.observe(bytes)
        return .matched
    }

    mutating func finishWrite(at timestamp: UInt64) -> Bool {
        guard isVerified && !counted else { return false }
        counted = true
        verified += 1
        lastVerifiedAt = timestamp
        maxExchangeUs = max(maxExchangeUs, (timestamp - writeStarted) / 1_000)
        return true
    }

    mutating func nextRound() {
        exchange = nil
        firstInRound = verified + 1
        sequence = 0
        firstWriteAt = nil
        lastVerifiedAt = nil
        maxExchangeUs = 0
        maxWriteGapNs = 0
    }
}

enum AdvertisementMatch: String {
    case localName = "local_name"
    case manufacturerData = "manufacturer_data"
}

enum ProbeProfile: String {
    case rustLink = "RUST-LINK"
    case bare = "FR29-GAT2"
    case bareFlash = "FR29-XN01"
    case freeRTOS = "FR29-RTOS"
    case dp = "FR29DP-P"
    case dpOta = "FR29DP-O"

    private static let bareMarker = Data([0xff, 0xff] + Array("MFR29A1".utf8))
    private static let freeRTOSMarker = Data([0xff, 0xff] + Array("MFR29R1".utf8))

    var isDp: Bool { self == .dp || self == .dpOta }
    var rounds: Int { self == .rustLink ? 1 : (isDp ? 10 : 2) }
    var advertisedServiceID: CBUUID? {
        switch self {
        case .dp: return serviceID
        case .dpOta: return CBUUID(string: "2f8029e0-7ff7-48b0-a64e-d6ebc735b251")
        default: return nil
        }
    }

    func matchAdvertisement(localName: String?, manufacturerData: Data?,
                            advertisedServices: [CBUUID] = []) -> AdvertisementMatch? {
        if let advertised = advertisedServiceID {
            return localName == rawValue && advertisedServices.contains(advertised) ? .localName : nil
        }
        if self != .rustLink,
           manufacturerData == Self.bareMarker || manufacturerData == Self.freeRTOSMarker {
            switch self {
            case .bare where manufacturerData == Self.bareMarker,
                 .freeRTOS where manufacturerData == Self.freeRTOSMarker:
                return .manufacturerData
            default:
                return nil
            }
        }
        return localName == rawValue ? .localName : nil
    }

    var serviceID: CBUUID {
        CBUUID(string: self == .rustLink ? "7B76CDA0-7B53-4E09-A85C-0135939A0001"
                                         : "2f8029d0-7ff7-48b0-a64e-d6ebc735b251")
    }

    var characteristicID: CBUUID {
        CBUUID(string: self == .rustLink ? "7B76CDA0-7B53-4E09-A85C-0135939A0002"
                                         : "2f8029d1-7ff7-48b0-a64e-d6ebc735b251")
    }

    func exchange(round: Int) -> WriteExchange {
        if self == .rustLink {
            return WriteExchange(
                request: Data([0x52, 0x55, 0x53, 0x54, 1, 0x23, 0x45, 0x67]),
                expectedReply: Data([0xa5, 0x5a, 0x10, 0x20, 0x30, 0x40, 0x50, 0x60])
            )
        }
        let request = Data((round == 1 ? "FR29NT75-0123456789A" : "FR29RC02-abcdefghijZ").utf8)
        return WriteExchange(request: request, expectedReply: request)
    }
}

struct ProbeOptions {
    static let usage = """
        Usage: ble_connect.swift [RUST-LINK|FR29-GAT2|FR29-XN01|FR29-RTOS|FR29DP-P|FR29DP-O] [--timeout SECONDS]
        FR8029DP options: [--rounds 1...100] [--writes-per-round 1...1000] [--interval-ms 0...5000]
        FR8029DP timeout: 1...3600 seconds. Other profiles: 1...300 seconds.
        """
    let probe: ProbeProfile
    let timeout: Int
    let rounds: Int
    let writesPerRound: Int
    let intervalMs: Int

    static func parse(_ arguments: [String]) -> Self? {
        let ranges = ["--timeout": 1...3600, "--rounds": 1...100,
                      "--writes-per-round": 1...1000, "--interval-ms": 0...5000]
        var values: [String: Int] = [:]
        var profile: ProbeProfile?
        var index = 0
        while index < arguments.count {
            let argument = arguments[index]
            index += 1
            if let allowed = ranges[argument] {
                guard values[argument] == nil, index < arguments.count,
                      let value = Int(arguments[index]), allowed.contains(value) else { return nil }
                values[argument] = value
                index += 1
            } else {
                guard profile == nil, let probe = ProbeProfile(rawValue: argument) else { return nil }
                profile = probe
            }
        }
        let probe = profile ?? .rustLink
        let timeout = values["--timeout"] ?? 60
        guard probe.isDp || (timeout <= 300 && values.keys.allSatisfy({ $0 == "--timeout" }))
        else { return nil }
        return Self(probe: probe, timeout: timeout,
                    rounds: values["--rounds"] ?? probe.rounds,
                    writesPerRound: values["--writes-per-round"] ?? 1,
                    intervalMs: values["--interval-ms"] ?? 100)
    }
}

final class LinkCentral: NSObject, CBCentralManagerDelegate, CBPeripheralDelegate {
    private enum Phase: String {
        case bluetooth, scan, connect
        case serviceDiscovery = "service_discovery"
        case characteristicDiscovery = "characteristic_discovery"
        case subscription
        case writeResponse = "write_response"
        case notification, verified, disconnect, finished
        case betweenWrites = "between_writes"

        var awaitingExchange: Bool { self == .writeResponse || self == .notification }
    }

    private let probe: ProbeProfile
    private let serviceID: CBUUID
    private let characteristicID: CBUUID
    private let options: ProbeOptions
    private let started = DispatchTime.now().uptimeNanoseconds
    private var central: CBCentralManager!
    private var target: CBPeripheral?
    private var identity: UUID?
    private var phase: Phase = .bluetooth
    private var round = 1
    private var completedRounds = 0
    private var exchange: WriteExchange
    private var dpRun: DpEchoRun?
    private var connected = false
    private var discovered = false
    private var advertisementReports = 0
    private var matchingAdvertisements = 0

    init(options: ProbeOptions) {
        self.options = options
        probe = options.probe
        serviceID = probe.serviceID
        characteristicID = probe.characteristicID
        exchange = probe.exchange(round: 1)
        if probe.isDp {
            dpRun = DpEchoRun(runID: UInt64.random(in: .min ... .max),
                              writesPerRound: options.writesPerRound)
        }
        super.init()
        central = CBCentralManager(delegate: self, queue: .main,
            options: [CBCentralManagerOptionShowPowerAlertKey: false])
        DispatchQueue.main.asyncAfter(deadline: .now() + .seconds(options.timeout)) { [self] in
            fail("timeout")
        }
    }

    private func report(_ event: String, _ fields: [String: Any] = [:]) {
        var value = fields
        value["event"] = event
        value["name"] = probe.rawValue
        value["round"] = round
        if let dpRun {
            value.merge(dpRun.logFields(startedAt: started, timestamp: DispatchTime.now().uptimeNanoseconds)) {
                _, current in current
            }
        }
        emit(value)
    }

    private func scan() {
        phase = .scan
        report("scan_started")
        central.scanForPeripherals(
            withServices: probe.advertisedServiceID.map { [$0] },
            options: [CBCentralManagerScanOptionAllowDuplicatesKey: true]
        )
    }

    private func finish(_ status: Int32, reason: String) {
        guard phase != .finished else { return }
        var fields: [String: Any] = ["phase": phase.rawValue, "reason": reason,
                            "connected": connected, "services_discovered": discovered,
                            "write_acknowledged": exchange.writeAcknowledged,
                            "reply_verified": exchange.replyVerified,
                            "completed_rounds": completedRounds,
                            "advertisement_reports": advertisementReports,
                            "matching_advertisements": matchingAdvertisements]
        if let dpRun {
            fields.removeValue(forKey: "write_acknowledged")
            fields.removeValue(forKey: "reply_verified")
            fields["verified_writes"] = dpRun.verified
            fields["expected_writes"] = options.rounds * options.writesPerRound
            fields["expected_rounds"] = options.rounds
            fields["interval_ms"] = options.intervalMs
        }
        report("complete", fields)
        phase = .finished
        if central.state == .poweredOn {
            central.stopScan()
            if let target { central.cancelPeripheralConnection(target) }
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.2) { exit(status) }
    }

    private func fail(_ reason: String) {
        guard phase != .finished else { return }
        var fields: [String: Any] = ["phase": phase.rawValue, "reason": reason]
        if let dpRun { fields["sequence"] = dpRun.sequence }
        report("failed", fields)
        finish(4, reason: reason)
    }

    private func finishExchange(_ peripheral: CBPeripheral) {
        guard phase.awaitingExchange, exchange.isVerified else { return }
        completedRounds += 1
        let verification = probe == .rustLink ? "distinct_notification_verified" : "echo_notification_verified"
        report("bidirectional_verified", ["write_acknowledged": true, verification: true])

        if probe == .rustLink {
            finish(0, reason: "verified")
            return
        }
        disconnectAfterEcho(peripheral)
    }

    private func startDpWrite(_ peripheral: CBPeripheral, _ characteristic: CBCharacteristic) {
        guard let request = dpRun?.begin(at: DispatchTime.now().uptimeNanoseconds) else { return }
        phase = .writeResponse
        peripheral.writeValue(request, for: characteristic, type: .withResponse)
    }

    private func finishDpWrite(_ peripheral: CBPeripheral, _ characteristic: CBCharacteristic) {
        guard phase.awaitingExchange,
              dpRun?.finishWrite(at: DispatchTime.now().uptimeNanoseconds) == true else { return }
        if dpRun?.roundComplete == true {
            disconnectAfterEcho(peripheral)
        } else {
            phase = .betweenWrites
            DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(options.intervalMs)) { [self] in
                guard phase == .betweenWrites, isCurrent(peripheral, characteristic) else { return }
                startDpWrite(peripheral, characteristic)
            }
        }
    }

    private func disconnectAfterEcho(_ peripheral: CBPeripheral) {
        phase = .verified
        // Leave time for the board to observe the link ACK and for extra Notify callbacks.
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.25) { [self] in
            guard phase == .verified, peripheral === target else { return }
            phase = .disconnect
            report("disconnect_requested")
            central.cancelPeripheralConnection(peripheral)
        }
    }

    func centralManagerDidUpdateState(_ central: CBCentralManager) {
        emit(["event": "bluetooth_state", "value": central.state.rawValue])
        if central.state == .poweredOn && phase == .bluetooth {
            scan()
        } else if central.state == .unauthorized || central.state == .unsupported
                    || (phase != .bluetooth && central.state != .poweredOn) {
            fail("Bluetooth state \(central.state.rawValue)")
        }
    }

    func centralManager(_ central: CBCentralManager, didDiscover peripheral: CBPeripheral,
                        advertisementData: [String: Any], rssi RSSI: NSNumber) {
        guard phase == .scan else { return }
        advertisementReports += 1
        guard let match = probe.matchAdvertisement(
            localName: advertisementData[CBAdvertisementDataLocalNameKey] as? String,
            manufacturerData: advertisementData[CBAdvertisementDataManufacturerDataKey] as? Data,
            advertisedServices: advertisementData[CBAdvertisementDataServiceUUIDsKey] as? [CBUUID] ?? []
        ) else { return }
        matchingAdvertisements += 1
        guard advertisementData[CBAdvertisementDataIsConnectable] as? Bool == true,
              identity == nil || identity == peripheral.identifier else { return }

        identity = peripheral.identifier
        target = peripheral
        peripheral.delegate = self
        central.stopScan()
        phase = .connect
        report("connect_attempt", ["rssi": RSSI, "matched_by": match.rawValue])
        central.connect(peripheral)
    }

    func centralManager(_ central: CBCentralManager, didConnect peripheral: CBPeripheral) {
        guard peripheral === target, phase == .connect else { return }
        connected = true
        phase = .serviceDiscovery
        report("connected")
        peripheral.discoverServices(probe == .rustLink ? nil : [serviceID])
    }

    func centralManager(_ central: CBCentralManager, didFailToConnect peripheral: CBPeripheral,
                        error: Error?) {
        guard peripheral === target, phase == .connect else { return }
        let reason = error?.localizedDescription ?? "connection failed"
        report("connect_failed", ["error": reason])
        fail(reason)
    }

    func centralManager(_ central: CBCentralManager, didDisconnectPeripheral peripheral: CBPeripheral,
                        error: Error?) {
        guard peripheral === target else { return }
        report("disconnected", ["error": error?.localizedDescription ?? "none"])
        guard phase != .finished else { return }
        guard phase == .disconnect, error == nil else {
            fail(error?.localizedDescription ?? "unexpected disconnect")
            return
        }
        target = nil
        if let dpRun {
            guard let verification = dpRun.roundLogFields(startedAt: started) else {
                fail("DP round is missing verified echo timestamps")
                return
            }
            completedRounds += 1
            report("echo_round_verified", verification)
        }
        if completedRounds == options.rounds {
            report("reconnect_verified", ["completed_rounds": completedRounds])
            finish(0, reason: "verified")
        } else {
            round += 1
            exchange = probe.exchange(round: round)
            dpRun?.nextRound()
            scan()
        }
    }

    func peripheral(_ peripheral: CBPeripheral, didDiscoverServices error: Error?) {
        guard peripheral === target, phase == .serviceDiscovery else { return }
        let services = peripheral.services ?? []
        report("services", ["count": services.count, "error": error?.localizedDescription ?? "none"])
        guard error == nil, let service = services.first(where: { $0.uuid == serviceID }) else {
            fail(error?.localizedDescription ?? "expected service not found")
            return
        }
        discovered = true
        phase = .characteristicDiscovery
        peripheral.discoverCharacteristics([characteristicID], for: service)
    }

    func peripheral(_ peripheral: CBPeripheral, didDiscoverCharacteristicsFor service: CBService,
                    error: Error?) {
        guard peripheral === target, phase == .characteristicDiscovery, service.uuid == serviceID
        else { return }
        let characteristics = service.characteristics ?? []
        report("characteristics", ["count": characteristics.count,
                                   "error": error?.localizedDescription ?? "none"])
        guard error == nil,
              let characteristic = characteristics.first(where: { $0.uuid == characteristicID })
        else {
            fail(error?.localizedDescription ?? "expected characteristic not found")
            return
        }
        guard probe == .rustLink || characteristic.properties.contains([.write, .notify]) else {
            fail("expected characteristic does not support Write Request and Notify")
            return
        }
        phase = .subscription
        peripheral.setNotifyValue(true, for: characteristic)
    }

    private func isCurrent(_ peripheral: CBPeripheral, _ characteristic: CBCharacteristic) -> Bool {
        peripheral === target && characteristic.uuid == characteristicID
            && characteristic.service?.uuid == serviceID
    }

    func peripheral(_ peripheral: CBPeripheral, didUpdateNotificationStateFor characteristic: CBCharacteristic,
                    error: Error?) {
        guard phase == .subscription, isCurrent(peripheral, characteristic) else { return }
        report("subscription", ["enabled": characteristic.isNotifying,
                                "error": error?.localizedDescription ?? "none"])
        guard error == nil, characteristic.isNotifying else {
            fail(error?.localizedDescription ?? "Notify subscription was not enabled")
            return
        }
        if dpRun != nil {
            startDpWrite(peripheral, characteristic)
            return
        }
        phase = .writeResponse
        report("write_sent", ["hex": hex(exchange.request)])
        peripheral.writeValue(exchange.request, for: characteristic, type: .withResponse)
    }

    func peripheral(_ peripheral: CBPeripheral, didWriteValueFor characteristic: CBCharacteristic,
                    error: Error?) {
        guard phase == .writeResponse, isCurrent(peripheral, characteristic) else { return }
        if dpRun != nil {
            if let error { fail(error.localizedDescription); return }
            dpRun?.acknowledge()
            phase = .notification
            finishDpWrite(peripheral, characteristic)
            return
        }
        report("write_ack", ["success": error == nil, "error": error?.localizedDescription ?? "none"])
        if let error { fail(error.localizedDescription); return }
        exchange.acknowledge()
        phase = .notification
        finishExchange(peripheral)
    }

    func peripheral(_ peripheral: CBPeripheral, didUpdateValueFor characteristic: CBCharacteristic,
                    error: Error?) {
        guard isCurrent(peripheral, characteristic) else { return }
        if dpRun != nil {
            guard phase.awaitingExchange || phase == .betweenWrites || phase == .verified
                    || phase == .disconnect || phase == .subscription else { return }
            if let error { fail(error.localizedDescription); return }
            switch dpRun?.observe(characteristic.value ?? Data()) {
            case .matched:
                finishDpWrite(peripheral, characteristic)
            case .duplicate:
                fail("duplicate Notify for current sequence")
            case .unexpected, nil:
                fail("unexpected Notify payload or sequence")
            }
            return
        }
        guard phase.awaitingExchange else { return }
        if let error { fail(error.localizedDescription); return }
        let bytes = characteristic.value ?? Data()
        let matches = exchange.observe(bytes)
        report("notification", ["matches_expected": matches, "hex": hex(bytes), "error": "none"])
        finishExchange(peripheral)
    }
}

#if BLE_CONNECT_TESTS
func testProbeAdvertisementMatching() {
    let bare = Data([0xff, 0xff, 0x4d, 0x46, 0x52, 0x32, 0x39, 0x41, 0x31])
    let freeRTOS = Data([0xff, 0xff, 0x4d, 0x46, 0x52, 0x32, 0x39, 0x52, 0x31])
    precondition(ProbeProfile.bare.matchAdvertisement(localName: nil, manufacturerData: bare) == .manufacturerData,
                 "a bare-metal report with the bench marker must match without a local name")
    precondition(ProbeProfile.freeRTOS.matchAdvertisement(localName: nil, manufacturerData: freeRTOS) == .manufacturerData)
    precondition(ProbeProfile.freeRTOS.matchAdvertisement(localName: nil, manufacturerData: bare) == nil)
    precondition(ProbeProfile.freeRTOS.matchAdvertisement(localName: "FR29-RTOS", manufacturerData: bare) == nil)
    precondition(ProbeProfile.bare.matchAdvertisement(localName: nil, manufacturerData: Data(bare.dropLast())) == nil)
    precondition(ProbeProfile.bare.matchAdvertisement(localName: "FR29-GAT2", manufacturerData: nil) == .localName)
    precondition(ProbeProfile.bareFlash.matchAdvertisement(localName: "FR29-XN01", manufacturerData: nil) == .localName)
    precondition(ProbeProfile.bareFlash.matchAdvertisement(localName: "FR29-GAT2", manufacturerData: nil) == nil)
    for marker in [bare, freeRTOS] {
        precondition(ProbeProfile.bareFlash.matchAdvertisement(localName: nil, manufacturerData: marker) == nil)
        precondition(ProbeProfile.bareFlash.matchAdvertisement(localName: "FR29-XN01", manufacturerData: marker) == nil)
    }
    precondition(ProbeProfile.rustLink.matchAdvertisement(localName: "RUST-LINK", manufacturerData: nil) == .localName)
    precondition(ProbeProfile.rustLink.matchAdvertisement(localName: nil, manufacturerData: bare) == nil)
}

func testProbeExchanges() {
    precondition(ProbeOptions.parse(["FR29-XN01"])?.probe == .bareFlash)
    precondition(ProbeOptions.parse([])?.probe == .rustLink)
    precondition(ProbeOptions.parse(["FR29-GAT2", "--timeout", "12"])?.timeout == 12)
    precondition(ProbeOptions.parse(["802x_Ble_Periphreal"]) == nil)
    precondition(ProbeOptions.parse(["--timeout", "0"]) == nil)

    var legacy = ProbeProfile.rustLink.exchange(round: 1)
    precondition(legacy.request == Data([0x52, 0x55, 0x53, 0x54, 1, 0x23, 0x45, 0x67]))
    legacy.acknowledge()
    precondition(!legacy.observe(legacy.request) && !legacy.isVerified)
    precondition(legacy.observe(Data([0xa5, 0x5a, 0x10, 0x20, 0x30, 0x40, 0x50, 0x60])))
    precondition(legacy.isVerified)

    for probe in [ProbeProfile.bare, .bareFlash, .freeRTOS] {
        var first = probe.exchange(round: 1)
        var second = probe.exchange(round: 2)
        precondition(probe.rounds == 2 && first.request.count == 20 && second.request.count == 20)
        precondition(first.request != second.request)
        precondition(first.observe(first.request) && !first.isVerified)
        first.acknowledge()
        precondition(first.isVerified)
        second.acknowledge()
        precondition(!second.observe(first.request) && !second.isVerified)
        precondition(second.observe(second.request) && second.isVerified)
    }
}

func testDpEchoAcceptance() {
    let diag = CBUUID(string: "2f8029d0-7ff7-48b0-a64e-d6ebc735b251")
    let ota = CBUUID(string: "2f8029e0-7ff7-48b0-a64e-d6ebc735b251")
    precondition(ProbeProfile.dp.matchAdvertisement(localName: "FR29DP-P", manufacturerData: nil,
                                                      advertisedServices: [diag]) == .localName)
    precondition(ProbeProfile.dpOta.matchAdvertisement(localName: "FR29DP-O", manufacturerData: nil,
                                                         advertisedServices: [ota]) == .localName)
    precondition(ProbeProfile.dp.matchAdvertisement(localName: "FR29DP-P", manufacturerData: nil,
                                                      advertisedServices: [ota]) == nil)
    precondition(ProbeProfile.dp.matchAdvertisement(localName: "FR29DP-P", manufacturerData: nil) == nil)
    precondition(ProbeProfile.dpOta.matchAdvertisement(localName: "FR29DP-P", manufacturerData: nil,
                                                         advertisedServices: [ota]) == nil)
    precondition(ProbeProfile.dpOta.serviceID == diag)

    let options = ProbeOptions.parse(["FR29DP-O", "--rounds", "10", "--writes-per-round", "12",
                                      "--interval-ms", "100", "--timeout", "180"])
    precondition(options?.rounds == 10 && options?.writesPerRound == 12 && options?.intervalMs == 100)
    precondition(ProbeOptions.parse(["FR29DP-P", "--rounds", "1", "--interval-ms", "0"])?.rounds == 1)
    precondition(ProbeOptions.parse(["FR29DP-P", "--rounds", "0"]) == nil)
    precondition(ProbeOptions.parse(["FR29DP-P", "--rounds", "1", "--rounds", "2"]) == nil)
    precondition(ProbeOptions.parse(["FR29DP-P", "--writes-per-round", "1001"]) == nil)
    precondition(ProbeOptions.parse(["FR29DP-P", "--interval-ms", "5001"]) == nil)
    precondition(ProbeOptions.parse(["FR29DP-O", "--timeout", "900"])?.timeout == 900)
    precondition(ProbeOptions.parse(["FR29DP-O", "--timeout", "3601"]) == nil)
    precondition(ProbeOptions.parse(["RUST-LINK", "--timeout", "301"]) == nil)
    precondition(ProbeOptions.parse(["RUST-LINK", "--writes-per-round", "2"]) == nil)

    var run = DpEchoRun(runID: 0x8070605040302010, writesPerRound: 2)
    let clockStart: UInt64 = 9_007_199_254_740_992
    let clockNow = clockStart + 2_501
    let clockFields = run.logFields(startedAt: clockStart, timestamp: clockNow)
    let clockJson = try! JSONSerialization.data(withJSONObject: clockFields)
    let decodedClock = try! JSONSerialization.jsonObject(with: clockJson) as? [String: Any]
    precondition(decodedClock?["run_id"] as? String == "8070605040302010")
    precondition(decodedClock?["mac_uptime_ns"] as? UInt64 == clockNow)
    precondition(decodedClock?["elapsed_us"] as? UInt64 == 2)
    let first = run.begin(at: clockNow)
    precondition(first == Data([0x44, 0x50, 0x45, 0x43, 0x10, 0x20, 0x30, 0x40,
                                0x50, 0x60, 0x70, 0x80, 1, 0, 0, 0, 0xfe, 0xff, 0xff, 0xff]))
    precondition(run.observe(first) == .matched && !run.isVerified)
    precondition(run.observe(first) == .duplicate && !run.isVerified)
    run.acknowledge()
    precondition(run.isVerified && run.finishWrite(at: clockNow + 2_000) && run.verified == 1)
    precondition(run.roundLogFields(startedAt: clockStart) == nil)
    precondition(!run.finishWrite(at: clockNow + 3_000))
    precondition(run.observe(first) == .duplicate)
    let second = run.begin(at: clockNow + 10_000)
    run.acknowledge()
    precondition(run.observe(first) == .unexpected && !run.isVerified)
    let previousRun = DpEchoRun(runID: 0x80, writesPerRound: 2)
    precondition(run.observe(previousRun.packet(sequence: 2)) == .unexpected && !run.isVerified)
    precondition(run.observe(second) == .matched && run.finishWrite(at: clockNow + 14_000))
    let firstRound = run.roundLogFields(startedAt: clockStart)
    precondition(firstRound?["echo_window_mac_uptime_ns"] as? [UInt64] == [clockNow, clockNow + 14_000])
    precondition(firstRound?["echo_window_elapsed_us"] as? [UInt64] == [2, 16])
    precondition(firstRound?["max_exchange_us"] as? UInt64 == 4)
    precondition(firstRound?["max_write_gap_ns"] as? UInt64 == 10_000)
    precondition(run.roundComplete && run.verified == 2)
    run.nextRound()
    precondition(!run.roundComplete)
    precondition(run.roundLogFields(startedAt: clockStart) == nil)
    let third = run.begin(at: clockNow + 20_000)
    precondition(third != first && third != second && run.sequence == 3)
    precondition(run.observe(second) == .unexpected)
    precondition(!run.finishWrite(at: clockNow + 21_000))
    run.acknowledge()
    precondition(run.observe(third) == .matched && run.finishWrite(at: clockNow + 21_000))
    let fourth = run.begin(at: clockNow + 22_001)
    run.acknowledge()
    precondition(run.observe(fourth) == .matched && run.finishWrite(at: clockNow + 22_300))
    precondition(run.roundLogFields(startedAt: clockStart)?["max_write_gap_ns"] as? UInt64 == 2_001)

    var acceptance = DpEchoRun(runID: 42, writesPerRound: 12)
    var packets: Set<Data> = []
    for round in 1...10 {
        for number in 1...12 {
            let timestamp = UInt64((round * 12 + number) * 1_000)
            let packet = acceptance.begin(at: timestamp)
            precondition(packet.count == 20 && packets.insert(packet).inserted)
            acceptance.acknowledge()
            precondition(acceptance.observe(packet) == .matched && acceptance.finishWrite(at: timestamp + 500))
        }
        precondition(acceptance.roundComplete && acceptance.verified == round * 12)
        let start = UInt64((round * 12 + 1) * 1_000)
        let end = UInt64((round * 12 + 12) * 1_000 + 500)
        precondition(acceptance.roundLogFields(startedAt: 0)?["echo_window_mac_uptime_ns"] as? [UInt64] == [start, end])
        acceptance.nextRound()
    }
}
testProbeAdvertisementMatching()
testProbeExchanges()
testDpEchoAcceptance()
print("BLE probe advertisement, exchange, FR8029DP sequence and clock checks passed")
#else
let arguments = Array(CommandLine.arguments.dropFirst())
if arguments == ["--help"] {
    print(ProbeOptions.usage)
    exit(0)
}
guard let options = ProbeOptions.parse(arguments) else {
    fputs(ProbeOptions.usage + "\n", stderr)
    exit(2)
}
let permission = CBManager.authorization
emit(["event": "authorization", "value": permission.rawValue])
guard permission == .allowedAlways else {
    emit(["event": "blocked", "reason": "Bluetooth authorization is required"])
    exit(3)
}
let client = LinkCentral(options: options)
RunLoop.main.run()
#endif
