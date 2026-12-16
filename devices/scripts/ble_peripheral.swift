import Foundation
import CoreBluetooth

private func echoFrame(_ sequence: UInt8) -> Data {
    Data((0..<27).map { sequence &+ UInt8($0) })
}

struct Options {
    let timeout: Int
    let rounds: Int?

    init?(_ args: [String]) {
        guard args.count == 2 || args.count == 4,
              args[0] == "--timeout", let timeout = Int(args[1]), (1...900).contains(timeout) else {
            return nil
        }
        self.timeout = timeout
        if args.count == 4 {
            guard args[2] == "--rounds", let rounds = Int(args[3]), (1...255).contains(rounds) else {
                return nil
            }
            self.rounds = rounds
        } else {
            rounds = nil
        }
    }
}

struct ReconnectCheck {
    private enum Stage {
        case read
        case subscription
        case echoWrite
        case echoNotify(UInt8)
        case splitWrite(UInt8)
        case splitFirst(UInt8)
        case splitLast(UInt8)
        case unsubscribe(UInt8)
    }

    let rounds: Int
    private var stage = Stage.read
    private var device: UUID?
    private var previous: UInt8?
    private(set) var completed = 0
    private(set) var failure: String?
    var passed: Bool { completed == rounds && failure == nil }
    var finished: Bool { passed || failure != nil }

    init(rounds: Int) {
        self.rounds = rounds
    }

    mutating func read(_ peer: UUID, offset: Int, response: Data) -> Bool {
        guard !finished else { return false }
        guard case .read = stage, device == nil || device == peer else {
            failure = "unexpected_reader_or_stage"
            return false
        }
        guard offset == 0, response == Data("FR29READ".utf8) else {
            failure = "incorrect_read_response"
            return false
        }
        device = peer
        stage = .subscription
        return true
    }

    mutating func subscribe(_ peer: UUID, maxValueBytes: Int) -> Bool {
        guard !finished else { return false }
        guard case .subscription = stage, device == peer else {
            failure = "unexpected_subscriber"
            return false
        }
        guard maxValueBytes >= 20 else {
            failure = "notification_value_too_short"
            return false
        }
        stage = .echoWrite
        return true
    }

    mutating func write(_ value: Data) -> Bool {
        guard !finished else { return false }
        switch stage {
        case .echoWrite:
            if let sequence = value.first, value == echoFrame(sequence).prefix(20),
               previous.map({ sequence == ($0 &+ 1) }) ?? true {
                stage = .echoNotify(sequence)
                return true
            }
        case .splitWrite(let sequence):
            if value == Data([0xa1, sequence]) {
                stage = .splitFirst(sequence)
                return true
            }
        default: break
        }
        failure = "unexpected_write_or_sequence"
        return false
    }

    mutating func submitted(_ value: Data) {
        guard !finished else { return }
        let expected: Data
        let next: Stage
        switch stage {
        case .echoNotify(let sequence):
            expected = echoFrame(sequence).prefix(20)
            next = .splitWrite(sequence)
        case .splitFirst(let sequence):
            expected = echoFrame(sequence).prefix(20)
            next = .splitLast(sequence)
        case .splitLast(let sequence):
            expected = echoFrame(sequence).suffix(7)
            next = .unsubscribe(sequence)
        default:
            failure = "unexpected_notification"
            return
        }
        guard value == expected else {
            failure = "incorrect_notification_payload"
            return
        }
        stage = next
    }

    mutating func unsubscribe(_ peer: UUID) -> UInt8? {
        guard !finished, device == peer else { return nil }
        guard case .unsubscribe(let sequence) = stage else {
            failure = "subscription_closed_before_notifications"
            return nil
        }
        completed += 1
        previous = sequence
        stage = .read
        return sequence
    }

    mutating func interrupt() {
        if !finished { failure = "bluetooth_state_changed" }
    }
}

struct EchoSession {
    private var subscriber: UUID?
    private var pending: [Data] = []

    mutating func subscribe(_ peer: UUID) {
        if subscriber == nil { subscriber = peer }
    }

    mutating func unsubscribe(_ peer: UUID) {
        guard subscriber == peer else { return }
        self = Self()
    }

    mutating func accept(_ value: Data, from peer: UUID) -> Bool {
        guard subscriber == peer else { return false }
        let replies: [Data]
        if value.count == 20 {
            replies = [value]
        } else if value.count == 2, let command = value.first, let sequence = value.last,
                  command == 0xa1 || command == 0xa2 {
            let frame = echoFrame(sequence)
            replies = command == 0xa1 ? [Data(frame.prefix(20)), Data(frame.dropFirst(20))]
                                    : [Data(frame.prefix(20))]
        } else {
            return false
        }

        guard replies.count <= 4 - pending.count else { return false }
        pending.append(contentsOf: replies)
        return true
    }

    mutating func drain(_ send: (UUID, Data) -> Bool) {
        guard let subscriber else { return }
        while let first = pending.first, send(subscriber, first) {
            pending.removeFirst()
        }
    }
}

#if BLE_PERIPHERAL_TESTS
let first = UUID()
let second = UUID()
let value = Data(0..<20)
var session = EchoSession()
var sent: [Data] = []

func drain(accepting: Bool = true) {
    session.drain { peer, packet in
        precondition(peer == first || peer == second)
        guard accepting else { return false }
        sent.append(packet)
        return true
    }
}

precondition(!session.accept(value, from: first))
session.subscribe(first)
precondition(!session.accept(value, from: second))
precondition(!session.accept(Data([0xa1]), from: first))
precondition(session.accept(value, from: first), "subscribed peer must receive a 20-byte echo")
drain(accepting: false)
precondition(sent.isEmpty)
drain()
precondition(sent == [value])

precondition(session.accept(Data([0xa1, 0x20]), from: first))
drain()
precondition(Array(sent.suffix(2).map(\.count)) == [20, 7])
precondition(sent.suffix(2).reduce(Data(), +) == Data(0x20...0x3a))

precondition(session.accept(Data([0xa2, 0x40]), from: first))
drain()
precondition(sent.last == Data(0x40...0x53))
let countAfterPartial = sent.count
drain()
precondition(sent.count == countAfterPartial)

for _ in 0..<4 { precondition(session.accept(value, from: first)) }
precondition(!session.accept(value, from: first))
session.unsubscribe(second)
precondition(!session.accept(value, from: first))
session.unsubscribe(first)
session.subscribe(second)
precondition(session.accept(Data([0xa1, 0x60]), from: second))
drain()
precondition(sent.count == countAfterPartial + 2)
precondition(sent.suffix(2).reduce(Data(), +) == Data(0x60...0x7a))
print("BLE peripheral echo, backpressure, split notifications and subscription isolation passed")

let legacyOptions = Options(["--timeout", "30"])
precondition(legacyOptions?.timeout == 30 && legacyOptions?.rounds == nil)
precondition(Options(["--timeout", "180", "--rounds", "10"])?.rounds == 10)
precondition(Options(["--timeout", "180", "--rounds", "0"]) == nil)
precondition(Options(["--timeout", "180", "--rounds", "256"]) == nil)
precondition(Options(["--timeout", "180", "--rounds"]) == nil)

func completeRound(_ check: inout ReconnectCheck, peer: UUID, sequence: UInt8) {
    let frame = Data((0..<27).map { sequence &+ UInt8($0) })
    let echo = Data(frame.prefix(20))
    precondition(check.read(peer, offset: 0, response: Data("FR29READ".utf8)))
    precondition(check.subscribe(peer, maxValueBytes: 20))
    precondition(check.write(echo))
    check.submitted(echo)
    precondition(check.write(Data([0xa1, sequence])))
    check.submitted(echo)
    check.submitted(Data(frame.suffix(7)))
    precondition(check.unsubscribe(peer) == sequence)
}

var missingRead = ReconnectCheck(rounds: 1)
precondition(!missingRead.subscribe(first, maxValueBytes: 20), "subscription without a read")
precondition(missingRead.failure != nil && !missingRead.passed)

let readFixture = Data("FR29READ".utf8)
for badValue in ["FR29REAE", "FR29REA", "FR29READ!"] {
    var wrongRead = ReconnectCheck(rounds: 1)
    precondition(!wrongRead.read(first, offset: 0, response: Data(badValue.utf8)))
    precondition(!wrongRead.subscribe(first, maxValueBytes: 20) && !wrongRead.passed)
}
var offsetRead = ReconnectCheck(rounds: 1)
precondition(!offsetRead.read(first, offset: 1, response: readFixture))
var otherReader = ReconnectCheck(rounds: 1)
precondition(otherReader.read(first, offset: 0, response: readFixture))
precondition(!otherReader.subscribe(second, maxValueBytes: 20))
var staleRead = ReconnectCheck(rounds: 2)
completeRound(&staleRead, peer: first, sequence: 1)
precondition(!staleRead.subscribe(first, maxValueBytes: 20))
precondition(staleRead.completed == 1 && !staleRead.passed)

var qualified = ReconnectCheck(rounds: 10)
for round in 0..<10 {
    completeRound(&qualified, peer: first, sequence: UInt8(250) &+ UInt8(round))
    precondition(qualified.completed == round + 1)
    precondition(qualified.passed == (round == 9))
}

var incomplete = ReconnectCheck(rounds: 1)
precondition(incomplete.read(first, offset: 0, response: readFixture))
precondition(incomplete.subscribe(first, maxValueBytes: 20) && incomplete.write(value))
incomplete.submitted(value)
precondition(incomplete.write(Data([0xa1, 0])))
incomplete.submitted(value)
precondition(incomplete.unsubscribe(first) == nil)
precondition(incomplete.failure != nil && !incomplete.passed)

var unsubmitted = ReconnectCheck(rounds: 1)
precondition(unsubmitted.read(first, offset: 0, response: readFixture))
precondition(unsubmitted.subscribe(first, maxValueBytes: 20) && unsubmitted.write(value))
precondition(!unsubmitted.write(Data([0xa1, 0])))
precondition(!unsubmitted.passed)

var duplicate = ReconnectCheck(rounds: 2)
completeRound(&duplicate, peer: first, sequence: 0)
precondition(duplicate.read(first, offset: 0, response: readFixture))
precondition(duplicate.subscribe(first, maxValueBytes: 20))
precondition(!duplicate.write(value) && !duplicate.passed)

var unexpected = ReconnectCheck(rounds: 2)
completeRound(&unexpected, peer: first, sequence: 0)
precondition(!unexpected.read(second, offset: 0, response: readFixture) && !unexpected.passed)

var shortValue = ReconnectCheck(rounds: 1)
precondition(shortValue.read(first, offset: 0, response: readFixture))
precondition(!shortValue.subscribe(first, maxValueBytes: 19) && shortValue.failure != nil)

var broken = ReconnectCheck(rounds: 1)
precondition(broken.read(first, offset: 0, response: readFixture))
precondition(broken.subscribe(first, maxValueBytes: 20) && broken.write(value))
broken.submitted(Data(1...20))
precondition(broken.failure != nil && broken.completed == 0)

var reset = ReconnectCheck(rounds: 2)
completeRound(&reset, peer: first, sequence: 0)
reset.interrupt()
precondition(reset.failure != nil && !reset.subscribe(first, maxValueBytes: 20) && !reset.passed)
print("Central qualification requires full, sequential reconnect rounds from the same peer")
#else

// A synthetic, single-subscriber GATT peer for the FR802x Central probe.
// No relay or external device control. All replies are derived from the test write.
final class EchoPeripheral: NSObject, CBPeripheralManagerDelegate {
    static let serviceID = CBUUID(string: "2F8029D2-7FF7-48B0-A64E-D6EBC735B251")
    static let characteristicID = CBUUID(string: "2F8029D3-7FF7-48B0-A64E-D6EBC735B251")
    private var manager: CBPeripheralManager!
    private var characteristic: CBMutableCharacteristic?
    private var subscriber: CBCentral?
    private var echo = EchoSession()
    private(set) var qualification: ReconnectCheck?
    private(set) var writeCount = 0
    private(set) var enqueuedCount = 0
    private(set) var ready = false

    init(rounds: Int?) {
        qualification = rounds.map { ReconnectCheck(rounds: $0) }
        super.init()
        manager = CBPeripheralManager(delegate: self, queue: .main)
    }

    private func report(_ message: String) {
        print(message)
        fflush(stdout)
    }

    func peripheralManagerDidUpdateState(_ peripheral: CBPeripheralManager) {
        if ready || subscriber != nil { qualification?.interrupt() }
        ready = false
        subscriber = nil
        echo = EchoSession()
        characteristic = nil
        guard peripheral.state == .poweredOn else {
            report("bluetooth_state=\(peripheral.state.rawValue)")
            return
        }
        peripheral.removeAllServices()
        let service = CBMutableService(type: Self.serviceID, primary: true)
        let value = CBMutableCharacteristic(
            type: Self.characteristicID, properties: [.read, .write, .notify], value: nil,
            permissions: [.readable, .writeable]
        )
        characteristic = value
        service.characteristics = [value]
        peripheral.add(service)
    }

    func peripheralManager(_ peripheral: CBPeripheralManager, didAdd service: CBService, error: Error?) {
        guard service.uuid == Self.serviceID else { return }
        guard error == nil else {
            report("service_failed")
            return
        }
        peripheral.startAdvertising([
            CBAdvertisementDataServiceUUIDsKey: [Self.serviceID],
            CBAdvertisementDataLocalNameKey: "MoteFrame Echo",
        ])
    }

    func peripheralManager(_ peripheral: CBPeripheralManager, didReceiveRead request: CBATTRequest) {
        guard request.characteristic.uuid == Self.characteristicID else {
            peripheral.respond(to: request, withResult: .attributeNotFound)
            return
        }
        let fixture = Data("FR29READ".utf8)
        guard request.offset <= fixture.count else {
            peripheral.respond(to: request, withResult: .invalidOffset)
            return
        }
        let response = fixture.dropFirst(request.offset)
        guard qualification?.read(request.central.identifier, offset: request.offset, response: response) != false else {
            peripheral.respond(to: request, withResult: .unlikelyError)
            return
        }
        request.value = response
        peripheral.respond(to: request, withResult: .success)
        report("read_response_bytes=\(response.count) offset=\(request.offset)")
    }

    func peripheralManagerDidStartAdvertising(_ peripheral: CBPeripheralManager, error: Error?) {
        ready = error == nil
        report(ready ? "advertising_service=\(Self.serviceID.uuidString)" : "advertising_failed")
    }

    func peripheralManager(
        _ peripheral: CBPeripheralManager, central: CBCentral, didSubscribeTo value: CBCharacteristic
    ) {
        guard value.uuid == Self.characteristicID, subscriber == nil else { return }
        guard qualification?.subscribe(
            central.identifier, maxValueBytes: central.maximumUpdateValueLength
        ) != false else { return }
        subscriber = central
        echo.subscribe(central.identifier)
        report("subscribed")
    }

    func peripheralManager(
        _ peripheral: CBPeripheralManager, central: CBCentral, didUnsubscribeFrom value: CBCharacteristic
    ) {
        guard value.uuid == Self.characteristicID, subscriber?.identifier == central.identifier else { return }
        echo.unsubscribe(central.identifier)
        subscriber = nil
        report("unsubscribed")
        if let sequence = qualification?.unsubscribe(central.identifier),
           let completed = qualification?.completed {
            report("central_round_verified sequence=\(sequence) completed=\(completed)")
        }
    }

    func peripheralManager(_ peripheral: CBPeripheralManager, didReceiveWrite requests: [CBATTRequest]) {
        guard let request = requests.first else { return }
        guard requests.count == 1, request.characteristic.uuid == Self.characteristicID,
              request.central.identifier == subscriber?.identifier else {
            peripheral.respond(to: request, withResult: .writeNotPermitted)
            return
        }
        guard request.offset == 0 else {
            peripheral.respond(to: request, withResult: .invalidOffset)
            return
        }
        guard let value = request.value, value.count == 20 ||
            (value.count == 2 && (value.first == 0xa1 || value.first == 0xa2)) else {
            peripheral.respond(to: request, withResult: .invalidAttributeValueLength)
            return
        }
        guard qualification?.write(value) != false else {
            peripheral.respond(to: request, withResult: .unlikelyError)
            return
        }
        guard echo.accept(value, from: request.central.identifier) else {
            peripheral.respond(to: request, withResult: .insufficientResources)
            return
        }
        writeCount += 1
        peripheral.respond(to: request, withResult: .success)
        report("write_response=success bytes=\(value.count) total=\(writeCount)")
        flushNotifications()
    }

    func peripheralManagerIsReady(toUpdateSubscribers peripheral: CBPeripheralManager) {
        flushNotifications()
    }

    private func flushNotifications() {
        guard let subscriber, let characteristic else { return }
        echo.drain { _, packet in
            guard manager.updateValue(packet, for: characteristic, onSubscribedCentrals: [subscriber]) else {
                return false
            }
            enqueuedCount += 1
            qualification?.submitted(packet)
            report("notification_enqueued=\(packet.count) total=\(enqueuedCount)")
            return true
        }
    }

    func stop() {
        if manager.state == .poweredOn {
            manager.stopAdvertising()
            manager.removeAllServices()
        }
        echo = EchoSession()
        subscriber = nil
    }
}

guard let options = Options(Array(CommandLine.arguments.dropFirst())) else {
    fputs("Usage: ble_peripheral --timeout SECONDS (1-900) [--rounds 1-255]\n", stderr)
    exit(2)
}
let peripheral = EchoPeripheral(rounds: options.rounds)
let deadline = ProcessInfo.processInfo.systemUptime + TimeInterval(options.timeout)
while peripheral.qualification?.finished != true {
    let remaining = deadline - ProcessInfo.processInfo.systemUptime
    guard remaining > 0 else { break }
    RunLoop.main.run(until: Date(timeIntervalSinceNow: min(remaining, 0.2)))
}
let passed: Bool
if let check = peripheral.qualification {
    passed = check.passed
    print("central_rounds=\(check.completed)/\(check.rounds) result=\(passed ? "passed" : check.failure ?? "timeout")")
} else {
    passed = peripheral.ready && peripheral.writeCount > 0 && peripheral.enqueuedCount > 0
}
peripheral.stop()
print("writes=\(peripheral.writeCount) notifications_enqueued=\(peripheral.enqueuedCount)")
exit(passed ? 0 : 1)
#endif
